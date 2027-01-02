use super::*;
use activity::{Exchange, Presence};
pub mod pairing;
pub(crate) mod router;

use std::{
    collections::VecDeque,
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Mutex, Weak, mpsc},
    thread,
};
use transport::Channel;

use crate::{
    exchange::{Applied, Parcel, Report, Round},
    journal::{Materialized, Vector},
};
const HEADER: usize = 4 * 1024 * 1024;
// Route is serialized and compared against the pairing on disk to fence
// stale daemon grants. Remember successful moves only in this process and
// only for the same workspace, pinned certificate and configured address.
struct VerifiedEndpoint {
    workspace: Id,
    cert: Vec<u8>,
    configured: SocketAddr,
    actual: SocketAddr,
}
static VERIFIED: Mutex<VecDeque<VerifiedEndpoint>> = Mutex::new(VecDeque::new());

fn send<T: Serialize>(ch: &mut Channel, data: &T) -> Result<()> {
    ch.send(&Zeroizing::new(serde_json::to_vec(data)?))
}
fn header<T: serde::de::DeserializeOwned>(ch: &mut Channel) -> Result<T> {
    Ok(serde_json::from_slice(&Zeroizing::new(ch.recv(HEADER)?))?)
}

// Cancelling a job or locking a workspace shuts down active sockets, even
// when a worker is blocked waiting for a peer. Keep no live connection idle.
#[derive(Clone)]
pub struct Stop(Arc<Mutex<Option<Vec<Weak<TcpStream>>>>>);
impl Default for Stop {
    fn default() -> Self {
        Self::new()
    }
}
impl Stop {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Some(Vec::new()))))
    }
    pub(crate) fn active(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
    pub fn cancel(&self) {
        if let Some(sockets) = self.0.lock().unwrap().take() {
            for socket in sockets.into_iter().filter_map(|s| s.upgrade()) {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
    fn track(&self, socket: TcpStream) -> Result<Arc<TcpStream>> {
        let mut guard = self.0.lock().unwrap();
        let sockets = guard.as_mut().context("Sync cancelled")?;
        sockets.retain(|s| s.strong_count() > 0);
        ensure!(sockets.len() < 4, "Too many sync connections");
        let socket = Arc::new(socket);
        sockets.push(Arc::downgrade(&socket));
        Ok(socket)
    }

    fn connect(
        &self,
        workspace: Id,
        configured: SocketAddr,
        cert: &[u8],
    ) -> Result<(Channel, Arc<TcpStream>, SocketAddr)> {
        self.connect_with(
            workspace,
            crate::endpoint(configured),
            cert,
            crate::discovery::rediscover,
        )
    }

    fn connect_with(
        &self,
        workspace: Id,
        configured: SocketAddr,
        cert: &[u8],
        rediscover: impl FnOnce(Id, &[u8], SocketAddr) -> Result<SocketAddr>,
    ) -> Result<(Channel, Arc<TcpStream>, SocketAddr)> {
        let connect = |addr| {
            ensure!(self.active(), "Sync cancelled");
            let (channel, socket) = transport::connect_tracked(addr, cert, |s| self.track(s))?;
            Ok::<_, anyhow::Error>((channel, socket, addr))
        };
        let matches = |entry: &VerifiedEndpoint| {
            entry.workspace == workspace && entry.cert == cert && entry.configured == configured
        };
        let cached = VERIFIED
            .lock()
            .unwrap()
            .iter()
            .find(|e| matches(e))
            .map(|e| e.actual);
        // No cache lock across network I/O. A relocated host may also have
        // moved back to its original address since the previous connection.
        if let Some(addr) = cached {
            if let Ok(connection) = connect(addr) {
                return Ok(connection);
            }
            VERIFIED
                .lock()
                .unwrap()
                .retain(|e| !matches(e) || e.actual != addr);
        }
        let error = match connect(configured) {
            Ok(connection) => return Ok(connection),
            Err(error) => error,
        };
        ensure!(self.active(), "Sync cancelled");
        // Never retry an operation after sending application data. A single
        // discovery result is only a hint and must pass the same TLS pin.
        let Ok(actual) = rediscover(workspace, cert, configured) else {
            return Err(error);
        };
        if actual == configured
            || Some(actual) == cached
            || actual.port() != PORT
            || (configured.ip().to_canonical().is_loopback()
                && !actual.ip().to_canonical().is_loopback())
        {
            return Err(error);
        }
        let connection = connect(actual)?;
        let mut entries = VERIFIED.lock().unwrap();
        entries.retain(|entry| !matches(entry));
        entries.push_front(VerifiedEndpoint {
            workspace,
            cert: cert.to_vec(),
            configured,
            actual,
        });
        entries.truncate(64);
        Ok(connection)
    }
}

// Both modes use the same bounded, pinned TLS transport. Dropping the server
// cancels the sockets and drains in-flight commits before a handoff.
pub(crate) struct Relay {
    addr: SocketAddr,
    stop: Stop,
    worker: Option<thread::JoinHandle<()>>,
    advertisement: Option<crate::discovery::Advertisement>,
}

impl Relay {
    #[cfg(any(target_os = "linux", target_os = "android", windows))]
    pub fn active(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    fn start(
        addr: SocketAddr,
        identity: &transport::Identity,
        advertise: Option<Id>,
        handler: impl Fn(Channel, Arc<TcpStream>) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Self> {
        let addr = if advertise.is_some() {
            crate::discovery::device_address(Some(addr))?
        } else {
            crate::endpoint(addr)
        };
        ensure!(
            allowed(addr.ip()),
            "Connect to a local network to share this workspace"
        );
        let server = identity.server()?;
        let mut route = router::Route::open(addr, &identity.cert)?;
        let stop = Stop::new();
        let guard = stop.clone();
        let handler = Arc::new(handler);
        let worker = thread::Builder::new()
            .name("parchment-lan".into())
            .spawn(move || {
                let mut clients: Vec<thread::JoinHandle<()>> = Vec::new();
                while guard.active() {
                    match route.poll() {
                        Ok(Some((stream, peer))) => {
                            let Some(socket) =
                                stream.try_clone().ok().and_then(|s| guard.track(s).ok())
                            else {
                                continue;
                            };
                            let (server, handler) = (server.clone(), handler.clone());
                            clients.retain(|c| !c.is_finished());
                            clients.push(thread::spawn(move || {
                                // Untrusted probes never become application errors.
                                if let Ok(channel) = transport::accept(stream, server, peer) {
                                    let _ = handler(channel, socket);
                                }
                            }));
                        }
                        Ok(None) => thread::park_timeout(Duration::from_millis(25)),
                        Err(_) => break,
                    }
                }
                drop(route);
                for client in clients {
                    let _ = client.join();
                }
            })?;
        Ok(Self {
            addr,
            stop,
            worker: Some(worker),
            advertisement: advertise.and_then(|id| {
                crate::discovery::Advertisement::start(addr, id, &identity.cert).ok()
            }),
        })
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.cancel();
        drop(self.advertisement.take());
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Hello {
    version: u8,
    target: Id,
    proof: Proof,
}

#[derive(Serialize, Deserialize)]
struct Summary {
    from: Id,
    addr: SocketAddr,
    roster: Roster,
    known: Vector,
}

impl Summary {
    fn new(round: &Round) -> Self {
        Self {
            from: round.route.me,
            addr: crate::endpoint(round.addr),
            roster: round.route.roster.clone(),
            known: round.vault.vector(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Proof {
    summary: Summary,
    signature: Vec<u8>,
}

impl Proof {
    fn payload(binding: [u8; 32], target: Id, summary: &Summary) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            "Parchment/transport/v3",
            binding,
            target,
            summary,
        ))?)
    }
    fn verify(&self, target: Id, binding: [u8; 32]) -> Result<()> {
        let sender = self.summary.roster.member(self.summary.from)?;
        membership::verify(
            &sender.auth,
            &Self::payload(binding, target, &self.summary)?,
            &self.signature,
        )
    }
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Refused,
    Removed(Box<Roster>),
    Ready(Box<Summary>),
    Saved,
}

// Send only the delta, paged independently of workspace or record size.
const PAGE_SIZE: usize = 1024 * 1024;
fn send_changes(ch: &mut Channel, bytes: &[u8]) -> Result<()> {
    ch.send(&(bytes.len() as u64).to_le_bytes())?;
    for chunk in bytes.chunks(PAGE_SIZE) {
        ch.send(chunk)?;
    }
    Ok(())
}
fn recv_changes(ch: &mut Channel) -> Result<Vec<u8>> {
    let header: [u8; 8] = ch.recv(8)?.as_slice().try_into()?;
    let total = usize::try_from(u64::from_le_bytes(header))?;
    ensure!(total <= vault::HISTORY_LIMIT, "Oversized peer transfer");
    let mut bytes = Vec::new();
    while bytes.len() < total {
        let expected = (total - bytes.len()).min(PAGE_SIZE);
        ch.recv_chunk(&mut bytes, expected)?;
    }
    Ok(bytes)
}

fn reply(ch: &mut Channel) -> Result<Reply> {
    match header(ch)? {
        Reply::Refused => bail!("Device refused sync. Check the workspace and device access."),
        value => Ok(value),
    }
}

pub(super) enum Request {
    Start(Box<Hello>),
    Commit(Box<Parcel>),
}
pub(super) struct Response {
    reply: Reply,
    data: Option<Vec<u8>>,
    delivered: Weak<Workspace>,
}

impl Response {
    fn simple(reply: Reply) -> Self {
        Self {
            reply,
            data: None,
            delivered: Weak::new(),
        }
    }
}

/// A TLS client pins this device's certificate. It also has to prove control
/// of its own device key before receiving any history, even when first met
/// via a grant signed by an offline third device.
fn serve(
    ch: &mut Channel,
    target: Id,
    presence: Option<(&Mutex<Presence>, &dyn Fn())>,
    dispatch: impl Fn(Request) -> Result<Response>,
) -> Result<()> {
    let hello: Hello = header(ch)?;
    ensure!(
        hello.target == target && hello.version == VERSION,
        "Wrong device or protocol"
    );
    hello.proof.verify(target, ch.binding()?)?;
    let summary = &hello.proof.summary;
    let peer = summary.from;
    let roster = summary.roster.clone();
    let addr = summary.addr;
    let mut response = dispatch(Request::Start(Box::new(hello)))
        .unwrap_or_else(|_| Response::simple(Reply::Refused));
    send(ch, &response.reply)?;
    let Some(bytes) = response.data.take() else {
        return Ok(());
    };
    let mut exchange = presence.map(|(state, wake)| Exchange::begin(state, wake, peer));
    send_changes(ch, &bytes)?;
    let data = recv_changes(ch)?;
    let parcel = Parcel {
        peer,
        addr,
        roster,
        data: data.into(),
    };
    response = dispatch(Request::Commit(Box::new(parcel)))
        .unwrap_or_else(|_| Response::simple(Reply::Refused));
    send(ch, &response.reply)?;
    ensure!(matches!(response.reply, Reply::Saved), "Change rejected");
    if let Some(e) = exchange.as_mut() {
        e.delivered = Some(response.delivered)
    }
    Ok(())
}

impl Hello {
    fn authorize(&self, route: &Route) -> Result<(&Summary, Roster)> {
        ensure!(
            route.active() && self.target == route.me,
            "Device was removed"
        );
        let summary = &self.proof.summary;
        let merged = route.roster.merge(&summary.roster)?;
        ensure!(
            merged.member(summary.from)? == summary.roster.member(summary.from)?,
            "Unexpected peer"
        );
        ensure!(merged.active(route.me), "Device removed");
        Ok((summary, merged))
    }
}

impl Round {
    fn respond(&self, summary: &Summary, merged: Roster) -> Result<Response> {
        let sender = summary.from;
        if !merged.active(sender) {
            return Ok(Response::simple(Reply::Removed(Box::new(
                merged.removal_for(&summary.roster, sender)?,
            ))));
        }
        let data = self.vault.since(&summary.known)?;
        Ok(Response {
            reply: Reply::Ready(Box::new(Summary::new(self))),
            data: Some(data),
            delivered: Weak::new(),
        })
    }

    fn visit(
        &self,
        stop: &Stop,
        peer: Id,
        authorize: &impl Fn() -> Result<()>,
    ) -> Result<Option<Parcel>> {
        let member = self.route.roster.member(peer)?;
        let cert = B64.decode(&member.cert)?;
        let Ok((mut ch, _guard, addr)) = stop.connect(peer, self.route.address(peer)?, &cert)
        else {
            return Ok(None);
        };
        authorize()?;
        let summary = Summary::new(self);
        let signature = self
            .route
            .auth
            .sign(&Proof::payload(ch.binding()?, peer, &summary)?)?;
        send(
            &mut ch,
            &Hello {
                version: VERSION,
                target: peer,
                proof: Proof { summary, signature },
            },
        )?;
        let remote = match reply(&mut ch)? {
            Reply::Ready(summary) => *summary,
            Reply::Removed(evidence) => {
                let roster = self.route.roster.merge(&evidence)?;
                ensure!(!roster.active(self.route.me), "Unsigned device removal");
                return Ok(Some(Parcel {
                    peer,
                    addr,
                    roster,
                    data: Vec::new().into(),
                }));
            }
            _ => bail!("Invalid peer reply"),
        };
        ensure!(remote.from == peer, "Wrong peer identity");
        let roster = self.route.roster.merge(&remote.roster)?;
        ensure!(
            roster.active(peer) && roster.active(self.route.me),
            "Device removed"
        );
        let data = recv_changes(&mut ch)?;
        let outgoing = self.vault.since(&remote.known)?;
        authorize()?;
        send_changes(&mut ch, &outgoing)?;
        ensure!(
            matches!(reply(&mut ch)?, Reply::Saved),
            "Missing peer confirmation"
        );
        Ok(Some(Parcel {
            peer,
            addr,
            roster,
            data: data.into(),
        }))
    }
    pub fn exchange(self, stop: &Stop) -> Result<Report> {
        self.exchange_checked(stop, || Ok(()))
    }
    pub(super) fn exchange_checked(
        mut self,
        stop: &Stop,
        authorize: impl Fn() -> Result<()>,
    ) -> Result<Report> {
        let mut report = Report::default();
        let mut failed = None;
        let peers = self.route.roster.ids().collect::<Vec<_>>();
        for peer in peers {
            ensure!(stop.active(), "Sync cancelled");
            if peer == self.route.me || !self.route.roster.active(peer) || !self.route.active() {
                continue;
            }
            match self.visit(stop, peer, &authorize) {
                Ok(Some(mut parcel)) => {
                    // Make incoming changes available to subsequent devices
                    // in this pass. Commit again against live state on return.
                    // visit has already merged the peer roster. Retain only
                    // the checked entries for both forwarding and live replay.
                    parcel.data.verify(&parcel.roster, &self.route.verifier)?;
                    self.receive(&parcel)?;
                    report.parcels.push(parcel);
                }
                Ok(None) => (),
                Err(e) => failed = Some(e),
            }
        }
        if let Some(err) = failed
            && report.parcels.is_empty()
        {
            return Err(err);
        }
        Ok(report)
    }
}

pub struct Pending {
    request: Arc<Request>,
    expires: Instant,
    respond: mpsc::Sender<Response>,
}

/// An authenticated exchange without the editor's reply channel. Cloning it
/// to retry on a newer revision shares even a large transfer.
#[derive(Clone)]
pub struct Incoming(Arc<Request>);

pub struct Answer {
    request: Weak<Request>,
    response: Response,
    applied: Applied,
}

impl Answer {
    /// A timed-out request may have lost its reply channel during a retry.
    pub fn into_applied(self) -> Applied {
        self.applied
    }
}

impl Pending {
    pub fn expired(&self) -> bool {
        Instant::now() >= self.expires
    }

    pub fn incoming(&self) -> Incoming {
        Incoming(self.request.clone())
    }

    /// Only a committed answer can be delivered. Never forward a reply to
    /// another connection, even if several peers are syncing concurrently.
    pub fn deliver(self, answer: Answer) -> Applied {
        if !self.expired() && answer.request.ptr_eq(&Arc::downgrade(&self.request)) {
            let _ = self.respond.send(answer.response);
        }
        answer.applied
    }
}

impl Snapshot {
    pub fn answer(self, incoming: &Incoming) -> Result<Staged<Answer>> {
        let saved = Arc::downgrade(self.doc());
        let answer = |applied: Applied, mut response: Response| {
            response.delivered = applied
                .workspace
                .as_ref()
                .map(Arc::downgrade)
                .unwrap_or(saved);
            Answer {
                request: Arc::downgrade(&incoming.0),
                response,
                applied,
            }
        };
        match &*incoming.0 {
            Request::Start(hello) => {
                // Reject unknown grants before opening the journal or preparing
                // any local changes. The transport already checked the proof.
                let Ok((summary, roster)) = hello.authorize(&self.profile().route) else {
                    return Ok(self
                        .unchanged(answer(Applied::default(), Response::simple(Reply::Refused))));
                };
                self.prepare()?.try_map(|round| {
                    let response = round.respond(summary, roster)?;
                    Ok(answer(Applied::default(), response))
                })
            }
            Request::Commit(parcel) => self
                .apply_parcels(std::slice::from_ref(parcel.as_ref()))?
                .try_map(|applied| Ok(answer(applied, Response::simple(Reply::Saved)))),
        }
    }
}

pub struct Listener {
    // Drop the queue before joining workers waiting for editor responses.
    queue: mpsc::Receiver<Pending>,
    relay: Relay,
    presence: Arc<Mutex<Presence>>,
}

impl Listener {
    pub fn start(profile: &mut Profile, wake: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        ensure!(!profile.revoked(), "This device was removed");
        let (tx, queue) = mpsc::channel();
        let presence = Arc::new(Mutex::new(Presence::default()));
        let tracking = presence.clone();
        let me = profile.id();
        let relay = Relay::start(
            profile.addr,
            &profile.route.identity,
            None,
            move |mut ch, _guard| {
                serve(&mut ch, me, Some((&tracking, &wake)), |request| {
                    let (respond, rx) = mpsc::channel();
                    tx.send(Pending {
                        request: Arc::new(request),
                        expires: Instant::now() + Duration::from_secs(25),
                        respond,
                    })
                    .map_err(|_| anyhow::anyhow!("Peer closed"))?;
                    wake();
                    Ok(rx.recv_timeout(Duration::from_secs(25))?)
                })
            },
        )?;
        profile.addr = relay.addr;
        Ok(Self {
            queue,
            relay,
            presence,
        })
    }
    pub fn next_pending(&self) -> Option<Pending> {
        self.queue.try_recv().ok()
    }
    pub fn active(&self) -> bool {
        self.relay.active()
    }
    pub fn activity(&self) -> Activity {
        self.presence.lock().unwrap().activity(Instant::now())
    }
    pub fn take_connections(&self) -> Vec<Id> {
        self.presence.lock().unwrap().take_connections()
    }
    pub fn up_to_date(&self, doc: &Arc<Workspace>) -> bool {
        self.presence
            .lock()
            .unwrap()
            .up_to_date(Instant::now(), doc)
    }
}

impl Relay {
    pub(super) fn background(
        round: &Round,
        dispatch: impl Fn(Request) -> Result<Response> + Send + Sync + 'static,
    ) -> Result<Self> {
        let me = round.route.me;
        Self::start(
            round.addr,
            &round.route.identity,
            Some(me),
            move |mut ch, _guard| serve(&mut ch, me, None, &dispatch),
        )
    }
    #[cfg(any(target_os = "linux", windows))]
    pub(super) fn serving(&self, addr: SocketAddr) -> bool {
        self.active()
            && self.addr.ip() == addr.ip()
            && self.advertisement.as_ref().is_none_or(|ad| ad.active())
    }
    pub(super) fn address(&self) -> SocketAddr {
        self.addr
    }
}
pub(super) fn background_serve(
    request: Request,
    mut round: Round,
    commit: impl FnOnce(Round) -> Result<()>,
) -> Result<Response> {
    match request {
        Request::Start(hello) => {
            let (summary, roster) = hello.authorize(&round.route)?;
            round.respond(summary, roster)
        }
        Request::Commit(parcel) => {
            if round.receive(&parcel)? || (!round.protected && round.vault.pending()) {
                commit(round)?;
            }
            Ok(Response::simple(Reply::Saved))
        }
    }
}
