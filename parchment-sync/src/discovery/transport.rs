//! Link-local discovery. Replies use the same multicast port as the query. The
//! challenge associates a reply with a scan. TLS still pins the host.
use anyhow::{Context, Result, ensure};
use if_addrs::{IfAddr, Interface};
use ring::rand::{SecureRandom, SystemRandom};
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
use std::{
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket},
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows as platform;

const GROUP4: Ipv4Addr = Ipv4Addr::new(239, 255, 180, 49);
const GROUP6: Ipv6Addr = Ipv6Addr::new(0xff12, 0, 0, 0, 0, 0, 0x7061, 0x7263);
const QUERY: &[u8] = b"Parchment?1";
const REPLY: &[u8] = b"Parchment!1";
const HEADER: usize = QUERY.len() + 16;
const LIMIT: usize = HEADER + 1160;

/// Find the active IPv4 default route without contacting any other machine.
#[cfg(any(target_os = "linux", test))]
fn default_interface(routes: &str) -> Option<&str> {
    routes
        .lines()
        .filter_map(|row| {
            let mut fields = row.split_ascii_whitespace();
            let name = fields.next()?;
            let destination = fields.next()?;
            let flags = u16::from_str_radix(fields.nth(1)?, 16).ok()?;
            let metric = fields.nth(2)?.parse::<u32>().ok()?;
            let mask = fields.next()?;
            (destination == "00000000" && mask == "00000000" && flags & 1 != 0)
                .then_some((metric, name))
        })
        .min()
        .map(|(_, name)| name)
}

fn eligible(interface: &Interface) -> bool {
    // A carrier interface can also have a private address. Never advertise
    // the phone or probe for a notebook on the cellular network.
    #[cfg(target_os = "android")]
    if !["wlan", "eth", "ap", "swlan"]
        .iter()
        .any(|p| interface.name.starts_with(p))
    {
        return false;
    }
    let ip = interface.ip();
    interface.is_oper_up()
        && !interface.is_p2p()
        && !interface.is_loopback()
        && crate::allowed(ip)
        && (ip.is_ipv4()
            || matches!(ip, IpAddr::V6(v) if v.is_unique_local() && interface.index.is_some()))
        && ![
            "docker",
            "veth",
            "virbr",
            "br-",
            "podman",
            "tailscale",
            "tun",
            "tap",
            "wg",
            "zt",
            "vpn",
            "p2p-",
        ]
        .iter()
        .any(|prefix| interface.name.starts_with(prefix))
}

fn prefer(
    interfaces: &[Interface],
    default: Option<&str>,
    saved: Option<IpAddr>,
) -> Option<IpAddr> {
    interfaces
        .iter()
        .filter(|iface| eligible(iface))
        .min_by_key(|iface| {
            let ip = iface.ip();
            (
                #[cfg(target_os = "android")]
                !iface.name.starts_with("wlan"),
                saved != Some(ip),
                iface.is_link_local(),
                ip.is_ipv6(),
                default != Some(iface.name.as_str()),
                !["en", "eth", "wl"]
                    .iter()
                    .any(|prefix| iface.name.starts_with(prefix)),
                ip,
            )
        })
        .map(Interface::ip)
}

pub(super) fn preferred_ip(saved: Option<IpAddr>) -> Option<IpAddr> {
    let interfaces = if_addrs::get_if_addrs().ok()?;
    #[cfg(target_os = "linux")]
    let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    #[cfg(target_os = "linux")]
    let default = default_interface(&routes);
    #[cfg(target_os = "android")]
    let default = None;
    #[cfg(windows)]
    let default = platform::default_interface(&interfaces);
    prefer(&interfaces, default, saved)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Network {
    ip: IpAddr,
    index: u32,
    mask: IpAddr,
}

impl Network {
    const LOOPBACK: Self = Self {
        ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
        index: 0,
        mask: IpAddr::V4(Ipv4Addr::new(255, 0, 0, 0)),
    };

    fn lan() -> impl Iterator<Item = Self> {
        if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(eligible)
            .map(Self::from_interface)
    }

    fn from_interface(iface: Interface) -> Self {
        Self {
            ip: iface.ip(),
            index: iface.index.unwrap_or_default(),
            // On Windows if-addrs can take the first matching adapter
            // prefix (the host /32 or /128). Its prefixlen comes directly
            // from the unicast address's OnLinkPrefixLength instead.
            // Treat missing or invalid prefix lengths as host-only.
            mask: match iface.addr {
                IfAddr::V4(a) => {
                    let mask = match a.prefixlen {
                        1..=32 => u32::MAX << (32 - a.prefixlen),
                        _ => u32::MAX,
                    };
                    Ipv4Addr::from(mask).into()
                }
                IfAddr::V6(a) => {
                    let mask = match a.prefixlen {
                        1..=128 => u128::MAX << (128 - a.prefixlen),
                        _ => u128::MAX,
                    };
                    Ipv6Addr::from(mask).into()
                }
            },
        }
    }

    fn accepts(self, ip: IpAddr) -> bool {
        if !crate::allowed(ip) || ip.is_loopback() != self.ip.is_loopback() {
            return false;
        }
        match (self.ip, self.mask, ip) {
            (IpAddr::V4(local), IpAddr::V4(mask), IpAddr::V4(other)) => {
                (u32::from(local) ^ u32::from(other)) & u32::from(mask) == 0
            }
            (IpAddr::V6(local), IpAddr::V6(mask), IpAddr::V6(other)) => {
                (u128::from(local) ^ u128::from(other)) & u128::from(mask) == 0
            }
            _ => false,
        }
    }

    fn group(self, port: u16) -> SocketAddr {
        match self.ip {
            IpAddr::V4(_) => SocketAddr::new(GROUP4.into(), port),
            IpAddr::V6(_) => SocketAddrV6::new(GROUP6, port, 0, self.index).into(),
        }
    }

    fn receiver(self, port: u16) -> Result<UdpSocket> {
        let socket = platform::receiver(self.group(port))
            .with_context(|| format!("Cannot open UDP discovery port {port}"))?;
        match self.ip {
            IpAddr::V4(ip) => socket.join_multicast_v4(&GROUP4, &ip),
            IpAddr::V6(_) => socket.join_multicast_v6(&GROUP6, self.index),
        }
        .with_context(|| format!("Cannot join multicast on {} (UDP {port})", self.ip))?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    }

    fn query(self, query: &[u8]) -> Result<UdpSocket> {
        // Subscribe before sending so even immediate replies are queued.
        let incoming = self.receiver(crate::PORT)?;
        let group = self.group(crate::PORT);
        self.sender()
            .context("Cannot open the UDP discovery sender")?
            .send_to(query, group)
            .with_context(|| format!("Cannot send discovery query to {group}"))?;
        Ok(incoming)
    }

    fn sender(self) -> io::Result<UdpSocket> {
        // Bind the actual host IP so the receiver cannot be directed to an
        // unrelated address by an IP embedded in untrusted response data.
        let socket = platform::reusable(SocketAddr::new(self.ip, crate::PORT))?;
        platform::sender(&socket, self.ip, self.index)?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    }
}

pub(super) struct Beacon {
    network: Network,
    wake: Option<platform::Wake>,
    worker: Option<thread::JoinHandle<()>>,
}

fn validate(payload: &[u8]) -> Result<()> {
    ensure!(
        (1..=LIMIT - HEADER).contains(&payload.len()),
        "Invalid discovery message size"
    );
    Ok(())
}

impl Beacon {
    pub(super) fn start(addr: SocketAddr, payload: Vec<u8>) -> Result<Self> {
        validate(&payload)?;
        let network = if addr.ip().is_loopback() && addr.is_ipv4() {
            Network {
                ip: addr.ip(),
                ..Network::LOOPBACK
            }
        } else {
            ensure!(!cfg!(test), "Discovery tests are limited to loopback");
            Network::lan()
                .find(|n| n.ip == addr.ip())
                .context("Local network unavailable")?
        };
        Self::listen(network, payload)
    }

    fn listen(network: Network, payload: Vec<u8>) -> Result<Self> {
        let incoming = network.receiver(crate::PORT)?;
        let group = network.group(crate::PORT);
        let outgoing = network
            .sender()
            .context("Cannot open the UDP discovery sender")?;
        let (wake, stop) =
            platform::wake_pair().context("Cannot open the local discovery wake channel")?;
        let worker = thread::Builder::new()
            .name("lan-discovery".into())
            .spawn(move || {
                let mut buffer = [0u8; LIMIT + 1];
                let mut start = Instant::now();
                let mut sent = 0;
                // Sleep until a query arrives or the owner closes its socket.
                let mut events = [platform::watch(&stop), platform::watch(&incoming)];
                loop {
                    match platform::wait(&mut events, None) {
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                        Ok(_) if platform::ready(&events[0]) => break,
                        Ok(_) => {}
                    }
                    match incoming.recv_from(&mut buffer) {
                        Ok((LIMIT, from))
                            if network.accepts(from.ip())
                                && from.port() == crate::PORT
                                && buffer.starts_with(QUERY)
                                && buffer[HEADER..LIMIT].iter().all(|b| *b == 0) => {}
                        Ok(_) => continue,
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::WouldBlock
                                    | ErrorKind::TimedOut
                                    | ErrorKind::Interrupted
                            ) =>
                        {
                            continue;
                        }
                        #[cfg(windows)]
                        Err(e)
                            if e.raw_os_error()
                                == Some(windows_sys::Win32::Networking::WinSock::WSAEMSGSIZE) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    };
                    if start.elapsed() >= Duration::from_secs(1) {
                        sent = 0;
                        start = Instant::now();
                    }
                    if sent >= 16 {
                        continue;
                    }
                    sent += 1;
                    // Echo this scan's random challenge. Padding queries ensures
                    // that even the largest answer fits in one request's bytes.
                    buffer[..REPLY.len()].copy_from_slice(REPLY);
                    let len = HEADER + payload.len();
                    buffer[HEADER..len].copy_from_slice(&payload);
                    let _ = outgoing.send_to(&buffer[..len], group);
                }
            })?;
        Ok(Self {
            network,
            wake: Some(wake),
            worker: Some(worker),
        })
    }

    pub(super) fn active(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
            && (self.network.ip.is_loopback()
                || Network::lan().any(|network| network == self.network))
    }
}

impl Drop for Beacon {
    fn drop(&mut self) {
        drop(self.wake.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn scan(timeout: Duration, on_response: impl FnMut(SocketAddr, &[u8])) -> Result<()> {
    if cfg!(test) {
        return scan_loopback(timeout, on_response);
    }
    collect(
        Network::lan().take(16).chain([Network::LOOPBACK]),
        timeout,
        on_response,
    )
}

pub(super) fn scan_on(
    ip: IpAddr,
    timeout: Duration,
    receive: impl FnMut(SocketAddr, &[u8]),
) -> Result<()> {
    if ip.is_loopback() {
        return scan_loopback(timeout, receive);
    }
    ensure!(!cfg!(test), "Discovery tests are limited to loopback");
    collect(Network::lan().filter(|n| n.ip == ip), timeout, receive)
}

pub(super) fn scan_loopback(
    timeout: Duration,
    on_response: impl FnMut(SocketAddr, &[u8]),
) -> Result<()> {
    collect([Network::LOOPBACK], timeout, on_response)
}

fn collect(
    networks: impl IntoIterator<Item = Network>,
    timeout: Duration,
    mut on_response: impl FnMut(SocketAddr, &[u8]),
) -> Result<()> {
    let now = Instant::now();
    let mut query = [0u8; LIMIT];
    query[..QUERY.len()].copy_from_slice(QUERY);
    SystemRandom::new()
        .fill(&mut query[QUERY.len()..HEADER])
        .map_err(|_| anyhow::anyhow!("Cannot start LAN discovery"))?;
    let mut sockets = Vec::new();
    let mut failure = None;
    for network in networks {
        match network.query(&query) {
            Ok(socket) => sockets.push((network, socket)),
            Err(error) => failure = Some(error),
        }
    }
    if sockets.is_empty() {
        return Err(
            failure.unwrap_or_else(|| anyhow::anyhow!("No network available for discovery"))
        );
    }
    let mut buffer = [0u8; LIMIT + 1];
    let mut events: Vec<_> = sockets
        .iter()
        .map(|(_, socket)| platform::watch(socket))
        .collect();
    let mut remaining = 128;
    while let Some(wait) = timeout.checked_sub(now.elapsed()) {
        match platform::wait(&mut events, Some(wait)) {
            Ok(0) => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e).context("Cannot wait for UDP discovery replies"),
            Ok(_) => {}
        }
        for ((network, socket), event) in sockets.iter().zip(&events) {
            if !platform::ready(event) {
                continue;
            }
            if let Ok((len, addr)) = socket.recv_from(&mut buffer)
                && len > HEADER
                && len <= LIMIT
                && addr.port() == crate::PORT
                && network.accepts(addr.ip())
                && buffer.starts_with(REPLY)
                && buffer[REPLY.len()..HEADER] == query[QUERY.len()..HEADER]
            {
                on_response(addr, &buffer[HEADER..len]);
                remaining -= 1;
                if remaining == 0 {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use if_addrs::{IfOperStatus, Ifv4Addr, Ifv6Addr};

    fn candidate(name: &str, ip: &str) -> Interface {
        Interface {
            name: name.into(),
            #[cfg(windows)]
            adapter_name: name.into(),
            index: Some(2),
            addr: match ip.parse::<IpAddr>().unwrap() {
                IpAddr::V4(ip) => IfAddr::V4(Ifv4Addr {
                    ip,
                    netmask: Ipv4Addr::new(255, 255, 255, 0),
                    prefixlen: 24,
                    broadcast: None,
                }),
                IpAddr::V6(ip) => IfAddr::V6(Ifv6Addr {
                    ip,
                    netmask: Ipv6Addr::from(u128::MAX << 64),
                    prefixlen: 64,
                    broadcast: None,
                }),
            },
            oper_status: IfOperStatus::Up,
            is_p2p: false,
        }
    }

    #[test]
    fn prefers_private_default_route_and_preserves_a_working_address() {
        let routes = "Iface Destination Gateway Flags RefCnt Use Metric Mask
eth0 00000000 00000000 0003 0 0 200 00000000
wlan0 00000000 00000000 0003 0 0 100 00000000
docker0 00000000 00000000 0000 0 0 0 00000000";
        let default = default_interface(routes);
        assert_eq!(default, Some("wlan0"));
        let mut choices = [
            candidate("lo", "127.0.0.1"),
            candidate("docker0", "172.17.0.1"),
            candidate("eth1", "10.0.0.1"),
            candidate("wlan1", "10.0.0.2"),
            candidate("eth2", "203.0.113.1"),
            candidate("wlan0", "fe80::3"),
            candidate("wlan0", "fd01::1"),
            candidate("eth0", "10.42.0.2"),
            candidate("wlan0", "192.168.12.5"),
        ];
        choices[2].oper_status = IfOperStatus::Down;
        choices[3].is_p2p = true;
        assert_eq!(prefer(&choices, default, None), Some(choices[8].ip()));
        assert_eq!(
            prefer(&choices, default, Some(choices[7].ip())),
            Some(choices[7].ip())
        );
        assert_eq!(
            prefer(&choices[..7], default, Some(choices[7].ip())),
            Some(choices[6].ip())
        );
        assert_eq!(prefer(&choices[..6], default, None), None);
    }

    #[test]
    fn windows_host_mask_does_not_hide_other_devices_on_the_link() {
        let mut wifi = candidate("Wi-Fi", "192.168.1.50");
        let IfAddr::V4(addr) = &mut wifi.addr else {
            unreachable!()
        };
        addr.netmask = Ipv4Addr::BROADCAST;
        addr.prefixlen = 23;
        let network = Network::from_interface(wifi);
        assert!(network.accepts("192.168.0.57".parse().unwrap()));
        assert!(!network.accepts("192.168.2.57".parse().unwrap()));

        let mut wifi = candidate("Wi-Fi", "fd01::1");
        let IfAddr::V6(addr) = &mut wifi.addr else {
            unreachable!()
        };
        addr.netmask = Ipv6Addr::from(u128::MAX);
        let network = Network::from_interface(wifi);
        assert!(network.accepts("fd01::2".parse().unwrap()));
        assert!(!network.accepts("fd01:0:0:1::2".parse().unwrap()));
    }

    #[test]
    fn confines_discovery_to_the_bound_subnet() {
        let network = Network {
            ip: "192.168.1.50".parse().unwrap(),
            mask: "255.255.255.0".parse().unwrap(),
            index: 1,
        };
        assert!(network.accepts("192.168.1.57".parse().unwrap()));
        for other in ["192.168.2.57", "127.0.0.1", "203.0.113.7", "fd01::1"] {
            assert!(!network.accepts(other.parse().unwrap()));
        }
        assert!(!Network::LOOPBACK.accepts(network.ip));
        assert!(validate(&[]).is_err());
        assert!(validate(&[1; 1161]).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn beacon_answers_a_query_from_a_different_address_on_the_link() -> Result<()> {
        let mut interface = candidate("lo", "127.0.0.1");
        let IfAddr::V4(addr) = &mut interface.addr else {
            unreachable!()
        };
        addr.netmask = Ipv4Addr::BROADCAST;
        let network = Network::from_interface(interface);
        let token = b"loopback-peer";
        let _beacon = Beacon::listen(network, token.to_vec())?;
        let receiver = network.receiver(crate::PORT)?;
        let sender = platform::reusable(SocketAddr::new("127.0.0.2".parse()?, crate::PORT))?;
        platform::sender(&sender, network.ip, network.index)?;
        let mut query = [0; LIMIT];
        query[..QUERY.len()].copy_from_slice(QUERY);
        query[QUERY.len()..HEADER].fill(42);
        sender.send_to(&query, network.group(crate::PORT))?;
        let mut expected = query[..HEADER].to_vec();
        expected[..REPLY.len()].copy_from_slice(REPLY);
        expected.extend_from_slice(token);
        let mut buffer = [0; LIMIT + 1];
        let start = Instant::now();
        let mut events = [platform::watch(&receiver)];
        while let Some(wait) = Duration::from_secs(1).checked_sub(start.elapsed()) {
            if platform::wait(&mut events, Some(wait))? == 0 {
                break;
            }
            let (len, from) = receiver.recv_from(&mut buffer)?;
            if from.ip() == network.ip && buffer[..len] == expected {
                return Ok(());
            }
        }
        anyhow::bail!("No discovery reply to the second loopback address")
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn discovery_reports_an_unavailable_udp_port() -> Result<()> {
        let network = Network::LOOPBACK;
        // A non-reusable multicast bind prevents a second bind on Linux.
        let occupied = UdpSocket::bind(network.group(0))?;
        let port = occupied.local_addr()?.port();
        let error = network.receiver(port).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("UDP discovery port {port}"))
        );
        Ok(())
    }

    #[test]
    fn concurrent_beacons_receive_loopback_only_scans_and_stop_on_drop() -> Result<()> {
        let addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), crate::PORT);
        let token = |id| format!("transport-test:{}:{id}", std::process::id()).into_bytes();
        let first = Beacon::start(addr, token(1))?;
        let second = Beacon::start(addr, token(2))?;
        assert!(first.active() && second.active());
        // Other scans' replies share the same port and must be ignored.
        let mut stale = Vec::from(REPLY);
        stale.extend_from_slice(&[0; 16]);
        stale.extend_from_slice(&token(4));
        let sender = Network::LOOPBACK.sender()?;
        let mut seen = Vec::new();
        scan_loopback(Duration::from_millis(300), |src, payload| {
            assert!(src.ip().is_loopback());
            if seen.is_empty() {
                sender
                    .send_to(&stale, Network::LOOPBACK.group(crate::PORT))
                    .unwrap();
            }
            seen.push(payload.to_vec());
        })?;
        assert!(seen.contains(&token(1)) && seen.contains(&token(2)));
        assert!(!seen.contains(&token(4)));
        drop(first);
        assert!(second.active());

        seen.clear();
        scan_loopback(Duration::from_millis(300), |_, payload| {
            seen.push(payload.to_vec())
        })?;
        assert!(seen.contains(&token(2)));
        assert!(!seen.contains(&token(1)));
        Ok(())
    }
}
