//! One TCP listener per LAN address. The public certificate digest selects a
//! recipient before TLS. It grants no access: the endpoint still performs the
//! pinned handshake and all application authentication.
//!
//! Other local processes leave a connection waiting at the same listener.
//! When selected, that connection carries the original peer address followed
//! by opaque TLS bytes. No private keys or arbitrary forwarding destinations
//! are exchanged. Losing the owner ends the waiting registration so normal
//! listener maintenance can take over the port.
use super::*;
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};

type Key = [u8; 32];
type Incoming = (TcpStream, SocketAddr);
type Local = mpsc::SyncSender<Incoming>;
const CALL: u8 = 1;
const REGISTER: u8 = 2;
const ACK: &[u8; 5] = b"PAR1+";
const TICK: Duration = Duration::from_millis(35);
const HEADER_SIZE: usize = 37;
const TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn select(mut socket: &TcpStream, cert: &[u8]) -> io::Result<()> {
    socket.set_write_timeout(Some(TIMEOUT))?;
    socket.write_all(&header(CALL, Sha256::digest(cert).into()))
}

fn header(kind: u8, key: Key) -> [u8; HEADER_SIZE] {
    let mut bytes = [0; HEADER_SIZE];
    bytes[..4].copy_from_slice(b"PAR1");
    bytes[4] = kind;
    bytes[5..].copy_from_slice(&key);
    bytes
}

struct Hub {
    routes: Arc<Mutex<BTreeMap<Key, Local>>>,
    worker: thread::JoinHandle<()>,
}

static HUBS: Mutex<BTreeMap<SocketAddr, Hub>> = Mutex::new(BTreeMap::new());

pub(super) struct Route {
    addr: SocketAddr,
    key: Key,
    receiver: Receiver,
}

enum Receiver {
    Local(mpsc::Receiver<Incoming>),
    Forwarded(TcpStream),
}

impl Route {
    pub(super) fn open(addr: SocketAddr, cert: &[u8]) -> Result<Self> {
        let key = Sha256::digest(cert).into();
        let mut hubs = HUBS.lock().unwrap();
        if let std::collections::btree_map::Entry::Vacant(entry) = hubs.entry(addr) {
            let listener = match TcpListener::bind(addr) {
                Ok(listener) => listener,
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    drop(hubs);
                    let socket = register(addr, key)
                        .with_context(|| format!("TCP port {} is already in use", addr.port()))?;
                    return Ok(Self {
                        addr,
                        key,
                        receiver: Receiver::Forwarded(socket),
                    });
                }
                Err(e) => return Err(e).context("Could not start LAN sharing"),
            };
            listener.set_nonblocking(true)?;
            let routes = Arc::new(Mutex::new(BTreeMap::new()));
            let local = routes.clone();
            let worker = thread::Builder::new()
                .name("lan-router".into())
                .spawn(move || run(listener, local))?;
            entry.insert(Hub { routes, worker });
        }
        let hub = &hubs[&addr];
        let (tx, rx) = mpsc::sync_channel(4);
        let mut routes = hub.routes.lock().unwrap();
        ensure!(
            !routes.contains_key(&key),
            "Already listening for this workspace"
        );
        routes.insert(key, tx);
        Ok(Self {
            addr,
            key,
            receiver: Receiver::Local(rx),
        })
    }

    pub(super) fn poll(&mut self) -> Result<Option<Incoming>> {
        match &mut self.receiver {
            Receiver::Local(rx) => Ok(rx.try_recv().ok()),
            Receiver::Forwarded(socket) => {
                match socket.peek(&mut [0]) {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                    Ok(0) => bail!("Local listener stopped"),
                    other => other?,
                };
                socket.set_nonblocking(false)?;
                let mut bytes = [0; 64];
                socket.read_exact(&mut bytes)?;
                let peer: SocketAddr = std::str::from_utf8(&bytes)?
                    .trim_end_matches('\0')
                    .parse()?;
                ensure!(allowed(peer.ip()), "Invalid peer");
                let stream = std::mem::replace(socket, register(self.addr, self.key)?);
                Ok(Some((stream, peer)))
            }
        }
    }
}
impl Drop for Route {
    fn drop(&mut self) {
        if let Receiver::Local(_) = self.receiver {
            let mut hubs = HUBS.lock().unwrap();
            let hub = &hubs[&self.addr];
            let mut routes = hub.routes.lock().unwrap();
            routes.remove(&self.key);
            if routes.is_empty() {
                drop(routes);
                let hub = hubs.remove(&self.addr).unwrap();
                drop(hub.routes);
                hub.worker.thread().unpark();
                let _ = hub.worker.join();
            }
        }
    }
}

fn register(addr: SocketAddr, key: Key) -> Result<TcpStream> {
    let mut socket = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    socket.set_write_timeout(Some(TIMEOUT))?;
    socket.write_all(&header(REGISTER, key))?;
    let mut ack = [0; ACK.len()];
    socket.read_exact(&mut ack)?;
    ensure!(&ack == ACK, "Invalid local listener");
    socket.set_nonblocking(true)?;
    Ok(socket)
}

struct PendingSocket {
    socket: TcpStream,
    peer: SocketAddr,
    start: Instant,
    bytes: [u8; HEADER_SIZE],
    read: usize,
}

impl PendingSocket {
    // Never let a partial header hold up other workspaces or shutdown.
    fn ready(&mut self) -> io::Result<bool> {
        if self.read < HEADER_SIZE {
            match self.socket.read(&mut self.bytes[self.read..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.read += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(self.read == HEADER_SIZE)
    }
}

#[derive(Default)]
struct Forwarding {
    waiting: BTreeMap<Key, TcpStream>,
    bridges: Vec<thread::JoinHandle<()>>,
}

impl Forwarding {
    fn register(&mut self, key: Key, mut stream: TcpStream) {
        self.waiting.retain(|_, socket| {
            matches!(socket.peek(&mut [0]), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
        });
        if self.waiting.len() < 128
            && let std::collections::btree_map::Entry::Vacant(entry) = self.waiting.entry(key)
            && stream.write_all(ACK).is_ok()
        {
            entry.insert(stream);
        }
    }

    fn forward(&mut self, socket: TcpStream, peer: SocketAddr, mut endpoint: TcpStream) {
        let mut address = [0; 64];
        let text = peer.to_string();
        address[..text.len()].copy_from_slice(text.as_bytes());
        if endpoint.write_all(&address).is_ok()
            && let Ok(worker) = thread::Builder::new()
                .name("lan-forward".into())
                .spawn(move || {
                    let _ = bridge(socket, endpoint);
                })
        {
            self.bridges.push(worker);
        }
    }
}

fn run(listener: TcpListener, routes: Arc<Mutex<BTreeMap<Key, Local>>>) {
    let mut remote = Forwarding::default();
    let mut pending = Vec::new();
    while Arc::strong_count(&routes) > 1 {
        for _ in pending.len()..32 {
            let Ok((socket, peer)) = listener.accept() else {
                break;
            };
            if allowed(peer.ip()) && socket.set_nonblocking(true).is_ok() {
                pending.push(PendingSocket {
                    socket,
                    peer,
                    start: Instant::now(),
                    bytes: [0; HEADER_SIZE],
                    read: 0,
                });
            }
        }
        let mut index = 0;
        while index < pending.len() {
            let item = &mut pending[index];
            if item.start.elapsed() > TIMEOUT {
                pending.swap_remove(index);
                continue;
            }
            match item.ready() {
                Ok(false) => {
                    index += 1;
                    continue;
                }
                Ok(true) if &item.bytes[..4] == b"PAR1" => {}
                _ => {
                    pending.swap_remove(index);
                    continue;
                }
            }
            let key: Key = item.bytes[5..].try_into().unwrap();
            let local = routes.lock().unwrap().get(&key).cloned();
            let kind = item.bytes[4];
            // Concurrent callers can arrive between consumption of a waiting
            // connection and its replacement. Give that process one short retry.
            if kind == CALL
                && local.is_none()
                && !remote.waiting.contains_key(&key)
                && item.start.elapsed() < Duration::from_millis(250)
            {
                index += 1;
                continue;
            }
            let PendingSocket { socket, peer, .. } = pending.swap_remove(index);
            match kind {
                REGISTER
                    if local.is_none()
                        && socket.local_addr().is_ok_and(|a| a.ip() == peer.ip()) =>
                {
                    remote.register(key, socket);
                }
                CALL => {
                    if let Some(tx) = local {
                        let _ = tx.try_send((socket, peer));
                    } else if remote.bridges.len() < 32
                        && let Some(endpoint) = remote.waiting.remove(&key)
                    {
                        remote.forward(socket, peer, endpoint);
                    }
                }
                _ => {}
            }
        }
        remote.bridges.retain(|w| !w.is_finished());
        thread::park_timeout(TICK);
    }
}

fn bridge(a: TcpStream, b: TcpStream) -> io::Result<()> {
    for end in [&a, &b] {
        end.set_nonblocking(false)?;
        end.set_nodelay(true)?;
        end.set_write_timeout(Some(Duration::from_secs(100)))?;
    }
    let pump = |mut from: &TcpStream, mut to: &TcpStream| {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Both);
        let _ = from.shutdown(Shutdown::Both);
    };
    thread::scope(|s| {
        s.spawn(|| pump(&a, &b));
        pump(&b, &a);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn separate_process_shares_the_listener_and_preserves_the_tls_peer() -> Result<()> {
        // The child has an independent route registry, like parchmentd.
        const CHILD: &str = "PARCHMENT_ROUTER_TEST";
        let addr = SocketAddr::from(([127, 0, 0, 1], PORT));
        if std::env::var_os(CHILD).is_some() {
            let identity = transport::Identity::generate()?;
            let mut route = Route::open(addr, &identity.cert)?;
            assert!(matches!(route.receiver, Receiver::Forwarded(_)));
            let server = identity.server()?;
            for _ in 0..2 {
                let cert = identity.cert.clone();
                let client = thread::spawn(move || -> Result<()> {
                    let (mut channel, _) = transport::connect_tracked(addr, &cert, |_| Ok(()))?;
                    channel.send(b"request")?;
                    assert_eq!(channel.recv(64)?, b"response");
                    Ok(())
                });
                let deadline = Instant::now() + Duration::from_secs(5);
                let (socket, peer) = loop {
                    if let Some(pair) = route.poll()? {
                        break pair;
                    }
                    ensure!(Instant::now() < deadline, "No forwarded connection");
                    thread::sleep(TICK);
                };
                let mut channel = transport::accept(socket, server.clone(), peer)?;
                assert_eq!(channel.peer(), peer);
                assert_eq!(channel.recv(64)?, b"request");
                channel.send(b"response")?;
                client.join().unwrap()?;
            }
            return Ok(());
        }
        let _owner = Route::open(addr, &transport::Identity::generate()?.cert)?;
        let status = Command::new(std::env::current_exe()?)
            .env(CHILD, "1")
            .arg("separate_process_shares_the_listener_and_preserves_the_tls_peer")
            .status()?;
        ensure!(status.success(), "Child process failed");
        Ok(())
    }

    #[test]
    fn unrelated_listener_cannot_trigger_a_fallback_port() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let worker = thread::spawn(move || drop(listener.accept()));
        let result = Route::open(addr, b"occupied");
        worker.join().unwrap();
        assert!(result.is_err());
        Ok(())
    }
}
