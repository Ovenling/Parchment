use super::*;
use socket2::{Domain, SockRef, Socket, Type};
use std::os::windows::io::AsRawSocket;
use windows_sys::Win32::Networking::WinSock::{POLLIN, WSAGetLastError, WSAPOLLFD, WSAPoll};

pub(super) fn default_interface(interfaces: &[Interface]) -> Option<&str> {
    use windows_sys::Win32::NetworkManagement::IpHelper::GetBestInterface;
    // A routing-table lookup for a documentation address sends no packets.
    let mut index = 0;
    let destination = u32::from_ne_bytes([192, 0, 2, 1]);
    // SAFETY: index is a writable, aligned DWORD for this synchronous call.
    if unsafe { GetBestInterface(destination, &mut index) } != 0 {
        return None;
    }
    interfaces
        .iter()
        .find(|i| i.index == Some(index))
        .map(|i| i.name.as_str())
}

pub(super) fn receiver(group: SocketAddr) -> io::Result<UdpSocket> {
    // Winsock binds a local address, not the multicast destination. All
    // subscribers must opt in to reuse before joining the same group.
    let any = if group.is_ipv4() {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
        IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    };
    reusable(SocketAddr::new(any, group.port()))
}

pub(super) fn reusable(addr: SocketAddr) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, None)?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    Ok(socket.into())
}

pub(super) fn sender(socket: &UdpSocket, ip: IpAddr, index: u32) -> io::Result<()> {
    let options = SockRef::from(socket);
    match ip {
        IpAddr::V4(ip) => {
            options.set_multicast_if_v4(&ip)?;
            socket.set_multicast_ttl_v4(1)?;
        }
        IpAddr::V6(_) => {
            options.set_multicast_if_v6(index)?;
            options.set_multicast_hops_v6(1)?;
        }
    }
    Ok(())
}

// WSAPoll only accepts sockets. A connected loopback pair gives the owner a
// private cancellation signal without waking idle listeners on a timer.
pub(super) struct Wake(UdpSocket);
impl Drop for Wake {
    fn drop(&mut self) {
        let _ = self.0.send(&[1]);
    }
}
pub(super) fn wake_pair() -> io::Result<(Wake, UdpSocket)> {
    let wake = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let stop = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    wake.connect(stop.local_addr()?)?;
    stop.connect(wake.local_addr()?)?;
    Ok((Wake(wake), stop))
}

pub(super) fn watch(socket: &UdpSocket) -> WSAPOLLFD {
    WSAPOLLFD {
        fd: socket.as_raw_socket() as _,
        events: POLLIN,
        revents: 0,
    }
}

pub(super) fn ready(event: &WSAPOLLFD) -> bool {
    event.revents != 0
}

pub(super) fn wait(events: &mut [WSAPOLLFD], timeout: Option<Duration>) -> io::Result<usize> {
    let millis = timeout.map_or(-1, |t| t.as_millis().clamp(1, i32::MAX as u128) as i32);
    // SAFETY: all descriptors belong to live sockets, and the writable
    // array stays in place until the synchronous call returns.
    let count = unsafe { WSAPoll(events.as_mut_ptr(), events.len() as u32, millis) };
    if count < 0 {
        // SAFETY: Retrieves the error for the preceding call on this thread.
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    Ok(count as usize)
}
