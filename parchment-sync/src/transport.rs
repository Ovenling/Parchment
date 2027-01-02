//! Blocking TLS for the sync workers. Pairing provides the pinned server
//! certificate. The sync protocol authenticates the client on this channel.
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};
use rustls::{
    ClientConfig, ClientConnection, Connection, RootCertStore, ServerConfig, ServerConnection,
    Stream,
    crypto::ring,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
    version::TLS13,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

// Only used for TLS name verification. We connect directly to a numeric address.
const SERVER_NAME: &str = "parchment.invalid";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const FRAME_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_FRAME: usize = super::MAX_PACKET;

pub fn allowed(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Identity {
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.cert == other.cert && bool::from(self.key.ct_eq(&other.key))
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

pub(crate) type Server = Arc<ServerConfig>;

// Use the ring provider already shipped by the Linux build. It supports
// classical TLS 1.3 exchanges, which rustls now flags at the provider entry.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(ring::default_provider())
}

impl Identity {
    pub(crate) fn generate() -> Result<Self> {
        let rcgen::CertifiedKey { cert, mut key_pair } =
            rcgen::generate_simple_self_signed(vec![SERVER_NAME.to_owned()])?;
        let key = key_pair.serialize_der();
        key_pair.zeroize();
        Ok(Self {
            cert: cert.der().to_vec(),
            key,
        })
    }

    pub(crate) fn server(&self) -> Result<Server> {
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(self.cert.clone())],
                PrivatePkcs8KeyDer::from(self.key.clone()).into(),
            )?;
        config.send_tls13_tickets = 0;
        Ok(Arc::new(config))
    }
}

#[cfg(test)]
fn connect(addr: SocketAddr, cert: &[u8]) -> Result<Channel> {
    Ok(connect_tracked(addr, cert, |_| Ok(()))?.0)
}

pub(super) fn connect_tracked<T>(
    addr: SocketAddr,
    cert: &[u8],
    track: impl FnOnce(TcpStream) -> Result<T>,
) -> Result<(Channel, T)> {
    ensure!(allowed(addr.ip()), "Sync requires a local network address");
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(cert))
        .context("Invalid pairing certificate")?;
    let mut config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.resumption = rustls::client::Resumption::disabled();
    let tls = ClientConnection::new(Arc::new(config), ServerName::try_from(SERVER_NAME)?)?;
    let socket = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .context("Could not connect to the peer")?;
    let guard = track(socket.try_clone()?)?;
    crate::protocol::router::select(&socket, cert)?;
    let channel = Channel::open(socket, Connection::Client(tls), addr)?;
    // A trust anchor also accepts certificates signed by its key. Require the
    // exact leaf from the verified discovery response before sending any application data.
    let peer = channel
        .tls
        .peer_certificates()
        .and_then(|chain| chain.first());
    ensure!(
        peer.is_some_and(|leaf| leaf.as_ref() == cert),
        "Peer certificate changed"
    );
    Ok((channel, guard))
}

pub(crate) fn accept(stream: TcpStream, config: Server, peer: SocketAddr) -> Result<Channel> {
    ensure!(allowed(peer.ip()), "Sync requires a local network address");
    Channel::open(
        stream,
        Connection::Server(ServerConnection::new(config)?),
        peer,
    )
}

pub(crate) struct Channel {
    socket: TcpStream,
    tls: Connection,
    awaiting_hello: bool,
    peer: SocketAddr,
}

trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}

impl Channel {
    /// Bind the device proof to this exact pinned TLS session.
    pub(super) fn binding(&self) -> Result<[u8; 32]> {
        Ok(self
            .tls
            .export_keying_material([0; 32], b"EXPORTER-Parchment-peer-v3", None)?)
    }

    fn open(socket: TcpStream, mut tls: Connection, peer: SocketAddr) -> Result<Self> {
        socket.set_nonblocking(false)?;
        socket.set_nodelay(true)?;
        let mut wire = Wire::new(&socket, HANDSHAKE_TIMEOUT, 256 * 1024);
        while tls.is_handshaking() {
            tls.complete_io(&mut wire)
                .context("Sync TLS handshake failed")?;
        }
        let awaiting_hello = matches!(tls, Connection::Server(_));
        Ok(Self {
            socket,
            tls,
            awaiting_hello,
            peer,
        })
    }

    pub(super) fn peer(&self) -> SocketAddr {
        self.peer
    }

    /// A worker can be interrupted by shutting down this duplicate handle.
    pub(super) fn socket(&self) -> Result<TcpStream> {
        Ok(self.socket.try_clone()?)
    }

    /// Only queried between messages, while the local user has the turn.
    pub(super) fn disconnected(&self) -> bool {
        if self.socket.set_nonblocking(true).is_err() {
            return true;
        }
        let closed = match self.socket.peek(&mut [0; 1]) {
            Ok(n) => n == 0,
            Err(e) => !matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ),
        };
        self.socket.set_nonblocking(false).is_err() || closed
    }

    pub(crate) fn send(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(bytes.len() <= MAX_FRAME, "Sync frame is too large");
        self.frame(FRAME_TIMEOUT, bytes.len(), |stream| {
            stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
            stream.write_all(bytes)?;
            stream.flush()?;
            Ok(())
        })
    }

    pub(crate) fn recv(&mut self, max: usize) -> Result<Vec<u8>> {
        self.recv_with_timeout(max, FRAME_TIMEOUT)
    }

    pub(crate) fn recv_with_timeout(&mut self, max: usize, timeout: Duration) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.recv_into(&mut data, max, timeout)?;
        Ok(data)
    }

    pub(crate) fn recv_chunk(&mut self, data: &mut Vec<u8>, expected: usize) -> Result<()> {
        let start = data.len();
        self.recv_into(data, expected, FRAME_TIMEOUT)?;
        ensure!(data.len() - start == expected, "Truncated peer transfer");
        Ok(())
    }

    fn recv_into(&mut self, data: &mut Vec<u8>, max: usize, timeout: Duration) -> Result<()> {
        let max = max.min(MAX_FRAME);
        let timeout = if self.awaiting_hello {
            HANDSHAKE_TIMEOUT
        } else {
            timeout
        };
        self.frame(timeout, max, |stream| {
            let mut header = [0; 4];
            stream.read_exact(&mut header)?;
            let len = u32::from_be_bytes(header) as usize;
            ensure!(len <= max, "Sync frame is too large");
            // A peer sending only a length prefix must not be able to force
            // allocation of an entire snapshot.
            let mut remaining = len;
            while remaining > 0 {
                let offset = data.len();
                let chunk = remaining.min(64 * 1024);
                remaining -= chunk;
                data.try_reserve(chunk)?;
                data.resize(offset + chunk, 0);
                stream.read_exact(&mut data[offset..])?;
            }
            Ok(())
        })?;
        self.awaiting_hello = false;
        Ok(())
    }

    fn frame<T>(
        &mut self,
        timeout: Duration,
        size: usize,
        transfer: impl FnOnce(&mut dyn Duplex) -> Result<T>,
    ) -> Result<T> {
        // Allow for TLS overhead and read-ahead, but cap traffic even if the
        // peer only sends control records and no application data.
        let mut wire = Wire::new(&self.socket, timeout, size + size / 8 + 64 * 1024);
        let result = match &mut self.tls {
            Connection::Client(c) => transfer(&mut Stream::new(c, &mut wire)),
            Connection::Server(c) => transfer(&mut Stream::new(c, &mut wire)),
        };
        if result.is_err() {
            // After a partial or rejected frame the boundary is no longer known.
            let _ = self.socket.shutdown(Shutdown::Both);
        }
        result
    }
}

// Recompute the remaining timeout for every underlying socket operation.
// A succession of small reads must not restart the deadline.
struct Wire<'a> {
    socket: &'a TcpStream,
    until: Instant,
    remaining: usize,
}

impl<'a> Wire<'a> {
    fn new(socket: &'a TcpStream, timeout: Duration, bytes: usize) -> Self {
        Self {
            socket,
            until: Instant::now() + timeout,
            remaining: bytes,
        }
    }

    fn timeout(&self) -> io::Result<Duration> {
        if self.remaining == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Sync traffic limit exceeded",
            ));
        }
        let time = self.until.saturating_duration_since(Instant::now());
        if time.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(time)
    }
}

impl Read for Wire<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.timeout()?))?;
        let max = buf.len().min(self.remaining);
        let n = self.socket.read(&mut buf[..max])?;
        self.remaining -= n;
        Ok(n)
    }
}

impl Write for Wire<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.timeout()?))?;
        let n = self.socket.write(&buf[..buf.len().min(self.remaining)])?;
        self.remaining -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{Ipv4Addr, TcpListener},
        thread,
    };

    fn listen(id: &Identity) -> Result<(SocketAddr, thread::JoinHandle<Result<Channel>>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let config = id.server()?;
        Ok((
            addr,
            thread::spawn(move || {
                let (mut socket, peer) = listener.accept()?;
                socket.read_exact(&mut [0; 37])?;
                accept(socket, config, peer)
            }),
        ))
    }

    fn pair() -> Result<(Channel, Channel)> {
        let identity = Identity::generate()?;
        let (addr, host) = listen(&identity)?;
        let client = connect(addr, &identity.cert)?;
        Ok((client, host.join().unwrap()?))
    }

    #[test]
    fn chunks_append_across_read_boundaries_and_reject_wrong_sizes() -> Result<()> {
        let (mut client, mut host) = pair()?;
        const FIRST: usize = 1024 * 1024;
        const LAST: usize = 65537;
        let sender = thread::spawn(move || {
            client.send(&vec![1; FIRST])?;
            client.send(&vec![2; LAST])?;
            client.send(b"short")
        });
        let mut data = Vec::new();
        host.recv_chunk(&mut data, FIRST)?;
        host.recv_chunk(&mut data, LAST)?;
        assert_eq!(data.len(), FIRST + LAST);
        assert!(data[..FIRST].iter().all(|&n| n == 1));
        assert!(data[FIRST..].iter().all(|&n| n == 2));
        sender.join().unwrap()?;
        assert!(host.recv_chunk(&mut data, 6).is_err());
        Ok(())
    }

    #[test]
    fn loopback_tls13_preserves_frame_boundaries() -> Result<()> {
        let (mut client, mut host) = pair()?;
        for ch in [&client, &host] {
            assert_eq!(
                ch.tls.protocol_version(),
                Some(rustls::ProtocolVersion::TLSv1_3)
            );
        }
        assert!(host.awaiting_hello);
        client.send(b"hello")?;
        client.send(b"")?;
        assert_eq!(host.recv(5)?, b"hello");
        assert!(!host.awaiting_hello);
        assert!(host.recv(0)?.is_empty());

        const N: usize = 256 * 1024 + 11;
        let sender = thread::spawn(move || host.send(&vec![7; N]));
        assert_eq!(client.recv(N)?, vec![7; N]);
        sender.join().unwrap()?;
        Ok(())
    }

    #[test]
    fn rejects_other_hosts_and_reissued_certificates() -> Result<()> {
        let trusted = Identity::generate()?;
        let other = Identity::generate()?;
        let (addr, host) = listen(&other)?;
        assert!(connect(addr, &trusted.cert).is_err());
        assert!(host.join().unwrap().is_err());

        // WebPKI can validate a new certificate signed by the same key.
        // The separate DER pin must still reject that certificate.
        let mut params = rcgen::CertificateParams::new(vec![SERVER_NAME.to_owned()])?;
        params.serial_number = Some(42u64.into());
        let mut key = rcgen::KeyPair::try_from(trusted.key.as_slice())?;
        let replacement = Identity {
            cert: params.self_signed(&key)?.der().to_vec(),
            key: key.serialize_der(),
        };
        key.zeroize();
        let (addr, host) = listen(&replacement)?;
        let result = connect(addr, &trusted.cert);
        host.join().unwrap()?;
        assert!(matches!(result, Err(e) if e.to_string().contains("certificate changed")));
        Ok(())
    }

    #[test]
    fn rejects_oversized_headers_before_reading_the_payload() -> Result<()> {
        for (length, max) in [(9_u32, 8_usize), (u32::MAX, usize::MAX)] {
            let (mut client, mut host) = pair()?;
            client.frame(FRAME_TIMEOUT, 4, |stream| {
                stream.write_all(&length.to_be_bytes())?;
                stream.flush()?;
                Ok(())
            })?;
            assert!(
                host.recv(max)
                    .unwrap_err()
                    .to_string()
                    .contains("too large")
            );
        }
        Ok(())
    }

    #[test]
    fn socket_cancellation_and_wire_limits_stop_io() -> Result<()> {
        let (mut client, _host) = pair()?;
        let socket = client.socket()?;
        let mut expired = Wire::new(&socket, Duration::ZERO, 10);
        assert_eq!(
            expired.read(&mut [0]).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        let mut exhausted = Wire::new(&socket, FRAME_TIMEOUT, 0);
        assert_eq!(
            exhausted.write(&[1]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        socket.shutdown(Shutdown::Both)?;
        assert!(client.recv(1).is_err());
        Ok(())
    }

    #[test]
    fn only_local_unicast_addresses_are_allowed() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "169.254.1.2",
            "::1",
            "fc00::1",
            "fdff::1234",
            "fe80::1234",
            "::ffff:10.0.0.1",
        ] {
            assert!(allowed(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "0.0.0.0",
            "8.8.8.8",
            "172.15.255.255",
            "172.32.0.0",
            "100.64.0.1",
            "192.0.2.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::ffff:8.8.8.8",
            "2001:db8::1",
            "2606:4700:4700::1111",
            "ff02::1",
            "fec0::1",
        ] {
            assert!(!allowed(ip.parse().unwrap()), "{ip}");
        }
    }
}
