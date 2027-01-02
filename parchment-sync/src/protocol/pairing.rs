//! Foreground pairing. Each visit to LAN sync advertises a fresh identity.
//! Both decisions, the preview and the eventual grant stay on one TLS stream.
//! The stream pins the selected advertisement, but discovery itself is
//! unauthenticated. Only pair on a trusted LAN.
use super::*;
use crate::{
    discovery::{Advertisement, Nearby, Visitor},
    membership::{Enrollment, Member},
};
use parchment_core::storage::Store;

pub const TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Expected endings are distinct from errors in an existing sync session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Cancelled,
    Expired,
}
impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "Request declined or cancelled.",
            Self::Expired => "Request expired. Start sharing again.",
        })
    }
}
impl std::error::Error for Ended {}

/// A bounded, disposable listener with no workspace data or credentials.
pub struct Browser {
    local: Nearby,
    enrollment: Enrollment,
    queue: mpsc::Receiver<Knock>,
    pending: Option<Knock>,
    beacon: Advertisement,
    relay: Relay,
}

#[derive(Serialize, Deserialize)]
struct Greeting {
    version: u8,
    from: Id,
    to: Id,
    signature: Vec<u8>,
}

struct Knock {
    greeting: Greeting,
    link: Link,
}

struct Link {
    channel: Channel,
    until: Instant,
}

impl Link {
    // All user decisions share one deadline, which can outlast a normal sync frame.
    fn response<T: serde::de::DeserializeOwned>(&mut self, max: usize) -> Result<T> {
        let remaining = self.until.saturating_duration_since(Instant::now());
        let bytes = self.channel.recv_with_timeout(max, remaining);
        ensure!(Instant::now() < self.until, Ended::Expired);
        Ok(serde_json::from_slice(&Zeroizing::new(
            bytes.context(Ended::Cancelled)?,
        ))?)
    }

    fn check(&self) -> Result<()> {
        ensure!(Instant::now() < self.until, Ended::Expired);
        self.connected()
    }
    fn connected(&self) -> Result<()> {
        ensure!(!self.channel.disconnected(), Ended::Cancelled);
        Ok(())
    }
    fn track(&self, stop: &Stop) -> Result<Arc<TcpStream>> {
        self.check()?;
        stop.track(self.channel.socket()?)
    }
}

fn proof(channel: &Channel, from: &Nearby, to: &Nearby) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&(
        "Parchment/invite/v1",
        channel.binding()?,
        from.id,
        &from.visitor,
        &from.cert,
        to.id,
        &to.visitor,
        &to.cert,
    ))?)
}

fn verify(channel: &Channel, from: &Nearby, to: &Nearby, signature: &[u8]) -> Result<()> {
    let key = B64
        .decode(&from.visitor.auth)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Invalid discovery identity"))?;
    membership::verify(&key, &proof(channel, from, to)?, signature)
}

impl Browser {
    pub fn open(
        addr: SocketAddr,
        name: String,
        current: Option<&Profile>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        let enrollment = Enrollment::new(addr, name)?;
        let member = &enrollment.member;
        let id = member.id;
        let (tx, queue) = mpsc::sync_channel(1);
        let relay = Relay::start(
            crate::endpoint(addr),
            &enrollment.identity,
            None,
            move |mut channel, guard| {
                let greeting: Greeting = serde_json::from_slice(&channel.recv(1024)?)?;
                ensure!(
                    greeting.version == VERSION && greeting.to == id && greeting.from != id,
                    "Invalid invitation"
                );
                let link = Link {
                    channel,
                    until: Instant::now() + TIMEOUT,
                };
                // From here the decision owns the connection. Closing discovery
                // must not interrupt this one accepted stream.
                drop(guard);
                if tx.try_send(Knock { greeting, link }).is_ok() {
                    wake();
                }
                Ok(())
            },
        )?;
        let local = Nearby {
            addr: relay.addr,
            id,
            cert: member.cert.clone(),
            visitor: Visitor {
                name: member.name.clone(),
                auth: B64.encode(member.auth),
                linked: current.map(Profile::id),
            },
        };
        let beacon = Advertisement::visit(&local)?;
        Ok(Self {
            local,
            enrollment,
            pending: None,
            queue,
            beacon,
            relay,
        })
    }

    // Consuming the browser drops its listener, beacon and unanswered requests.
    fn into_enrollment(self) -> Enrollment {
        self.enrollment
    }

    pub fn active(&self) -> bool {
        self.relay.active() && self.beacon.active()
    }
    pub fn local(&self) -> &Nearby {
        &self.local
    }

    pub fn invite(&self, peer: &Nearby) -> Result<Connect> {
        ensure!(peer.id != self.local.id, "Choose another device.");
        Ok(Connect {
            local: self.local.clone(),
            auth: self.enrollment.auth.clone(),
            peer: peer.clone(),
            until: Instant::now() + TIMEOUT,
        })
    }

    /// A request can arrive before our first scan has completed. Only surface
    /// it once we have independently seen the caller on this network.
    pub fn incoming(&mut self, devices: &[Nearby]) -> Option<Invitation> {
        let knock = self.pending.take().or_else(|| self.queue.try_recv().ok())?;
        let greeting = &knock.greeting;
        let ch = &knock.link.channel;
        knock.link.check().ok()?;
        let Some(peer) = devices.iter().find(|d| d.id == greeting.from) else {
            if knock.link.until.saturating_duration_since(Instant::now())
                > TIMEOUT - Duration::from_secs(8)
            {
                self.pending = Some(knock);
            }
            return None;
        };
        if peer.addr.ip() != ch.peer().ip() {
            return None;
        }
        verify(ch, peer, &self.local, &greeting.signature).ok()?;
        Some(Invitation {
            link: knock.link,
            peer: peer.clone(),
            target: self.local.id,
        })
    }
}

/// The inviting device. Selecting a row sends only a signed greeting.
pub struct Connect {
    local: Nearby,
    auth: Token,
    peer: Nearby,
    until: Instant,
}

impl Connect {
    pub fn send(self, stop: &Stop) -> Result<Accepted> {
        let (mut channel, _guard) =
            transport::connect_tracked(self.peer.addr, &B64.decode(&self.peer.cert)?, |s| {
                stop.track(s)
            })?;
        let signature = self.auth.sign(&proof(&channel, &self.local, &self.peer)?)?;
        send(
            &mut channel,
            &Greeting {
                version: VERSION,
                from: self.local.id,
                to: self.peer.id,
                signature,
            },
        )?;
        let mut link = Link {
            channel,
            until: self.until,
        };
        let approval: Approval = link.response(1024)?;
        verify(&link.channel, &self.peer, &self.local, &approval.signature)?;
        link.check()?;
        Ok(Accepted {
            link,
            peer: self.peer,
            local: self.local,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Approval {
    signature: Vec<u8>,
}

pub struct Invitation {
    link: Link,
    peer: Nearby,
    target: Id,
}

impl Invitation {
    pub fn name(&self) -> &str {
        self.peer.name()
    }
    pub fn until(&self) -> Instant {
        self.link.until
    }
    pub fn live(&self) -> bool {
        self.link.check().is_ok()
    }

    pub fn accept(mut self, browser: Browser, stop: &Stop) -> Result<Review> {
        ensure!(browser.local.id == self.target, "This request has changed.");
        let _guard = self.link.track(stop)?;
        let signature = browser.enrollment.auth.sign(&proof(
            &self.link.channel,
            &browser.local,
            &self.peer,
        )?)?;
        let enrollment = browser.into_enrollment();
        send(&mut self.link.channel, &Approval { signature })?;
        let preview: Preview = self.link.response(HEADER)?;
        self.link.check()?;
        preview.validate(&self.peer)?;
        Ok(Review {
            link: self.link,
            enrollment,
            preview,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Preview {
    info: WorkspaceInfo,
    host: Id,
    cert: String,
}

impl Preview {
    fn validate(&self, caller: &Nearby) -> Result<()> {
        let info = &self.info;
        ensure!(
            !self.host.is_nil()
                && caller.linked().is_none_or(|known| known == self.host)
                && !B64.decode(&self.cert)?.is_empty()
                && !info.id.is_nil()
                && !info.merged_sources.contains(&info.id)
                && !info.merged_sources.contains(&Id::nil())
                && info.device == caller.name()
                && info.name.trim() == info.name
                && (1..=80).contains(&info.name.chars().count())
                && !info.name.chars().any(char::is_control),
            "Invalid workspace description"
        );
        Ok(())
    }
}

pub struct Accepted {
    link: Link,
    peer: Nearby,
    local: Nearby,
}

impl Accepted {
    pub fn live(&self) -> bool {
        self.link.check().is_ok()
    }

    /// Explicit confirmation on the device sharing its workspace.
    pub fn confirm(
        mut self,
        stop: &Stop,
        profile: &Profile,
        doc: &Workspace,
        protected: bool,
    ) -> Result<Registration> {
        let _guard = self.link.track(stop)?;
        ensure!(profile.ready(), "This device was removed.");
        let preview = Preview {
            info: WorkspaceInfo::new(profile, doc, profile.id())?,
            host: profile.id(),
            cert: B64.encode(&profile.route.identity.cert),
        };
        preview.validate(&self.local)?;
        send(&mut self.link.channel, &preview)?;
        let request: Selection = self.link.response(HEADER)?;
        self.link.check()?;
        let member = &request.member;
        ensure!(
            member.id == self.peer.id
                && member.name == self.peer.name()
                && member.cert == self.peer.cert
                && B64.encode(member.auth) == self.peer.visitor.auth
                && member.addr.ip() == self.peer.addr.ip(),
            "The selected device changed. Start sharing again."
        );
        Ok(Registration {
            link: self.link,
            request,
            preview,
            protected,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Selection {
    member: Member,
    merge: Option<(Id, BTreeSet<Id>)>,
}

pub struct Registration {
    link: Link,
    request: Selection,
    preview: Preview,
    protected: bool,
}

#[derive(Serialize, Deserialize)]
struct Grant {
    secret: Token,
    summary: Summary,
}

pub struct Transfer {
    recipient: Id,
    link: Link,
    grant: Grant,
    data: Vec<u8>,
}

pub struct Prepared(Staged<Transfer>);

impl Registration {
    /// Materialize the first transfer off the UI thread. Merely preparing a
    /// transfer cannot grant access or write a journal to the original file.
    pub fn prepare(self, snapshot: Snapshot) -> Result<Prepared> {
        // The recipient already submitted the final choice within the deadline.
        // Encoding a large history does not consume the user's decision time.
        self.link.connected()?;
        let profile = snapshot.profile();
        let doc = snapshot.doc();
        ensure!(
            profile.ready()
                && self.preview.host == profile.id()
                && self.preview.cert == B64.encode(&profile.route.identity.cert)
                && self.preview.info == WorkspaceInfo::new(profile, doc, profile.id())?,
            "The workspace changed. Review the invitation again."
        );
        if let Some((source, prior)) = &self.request.merge {
            doc.check_merge_identity(*source, prior)?;
        }
        let recipient = self.request.member.id;
        let secret = profile.secret.clone();
        let stage = snapshot
            .stage_round(Some(self.request.member))?
            .try_map(|round| {
                ensure!(
                    round.protected == self.protected,
                    "The workspace protection changed. Start sharing again."
                );
                Ok(Transfer {
                    recipient,
                    link: self.link,
                    grant: Grant {
                        secret,
                        summary: Summary::new(&round),
                    },
                    data: round.vault.since(&Vector::new())?,
                })
            })?;
        Ok(Prepared(stage))
    }
}

impl Prepared {
    /// Only the editor can consume this approval. The grant does not leave
    /// this process until the matching signed membership is durable.
    pub fn commit(
        self,
        profile: &mut Profile,
        store: &mut Store,
        last: Option<Id>,
    ) -> Result<Transfer> {
        self.0
            .try_map(|transfer| {
                transfer.link.connected()?;
                Ok(transfer)
            })?
            .commit(profile, store, last)
    }
}

impl Transfer {
    pub fn recipient(&self) -> Id {
        self.recipient
    }
    pub fn send(mut self, stop: &Stop) -> Result<()> {
        let _guard = stop.track(self.link.channel.socket()?)?;
        send(&mut self.link.channel, &self.grant)?;
        drop(self.grant);
        send_changes(&mut self.link.channel, &self.data)?;
        drop(self.data);
        ensure!(
            self.link.channel.recv(SAVED.len())? == SAVED,
            "Missing linked copy confirmation"
        );
        Ok(())
    }
}

const SAVED: &[u8] = b"saved";

/// Acknowledge only after the receiving editor has created the local file.
/// Closing the connection earlier must not look like a successful transfer.
pub struct Receipt(Channel);

impl Receipt {
    pub fn saved(mut self) -> Result<()> {
        self.0.send(SAVED)
    }
}

pub struct Review {
    link: Link,
    enrollment: Enrollment,
    preview: Preview,
}

impl Review {
    pub fn live(&self) -> bool {
        self.link.check().is_ok()
    }
    pub fn info(&self) -> &WorkspaceInfo {
        &self.preview.info
    }

    pub fn join(
        mut self,
        stop: &Stop,
        merge: Option<(Id, BTreeSet<Id>)>,
    ) -> Result<(Joined, Receipt)> {
        let _guard = self.link.track(stop)?;
        let ch = &mut self.link.channel;
        let remote_ip = ch.peer().ip();
        send(
            ch,
            &Selection {
                member: self.enrollment.member.clone(),
                merge,
            },
        )?;
        let Grant { secret, summary } =
            header(ch).context("The other device could not finish pairing.")?;
        ensure!(
            summary.from == self.preview.host
                && summary.roster.member(summary.from)?.cert == self.preview.cert
                && summary.roster.active(summary.from)
                && summary.addr.port() == PORT,
            "Unexpected pairing identity"
        );
        let mut profile = self.enrollment.finish(summary.roster, secret)?;
        profile.route.endpoints.insert(
            summary.from,
            SocketAddr::new(remote_ip, summary.addr.port()),
        );
        let bytes = recv_changes(ch)?;
        let mut vault = Vault::batch(&bytes, &profile.route)?;
        ensure!(
            !bytes.is_empty() && vault.vector() == summary.known,
            "Incomplete initial sync"
        );
        let journal = vault.load(&profile, None)?;
        let Materialized::Clean(workspace) = journal.materialize()? else {
            bail!("Resolve concurrent edits before pairing")
        };
        ensure!(
            WorkspaceInfo::new(&profile, &workspace, summary.from)? == self.preview.info,
            "The received workspace differs from the one you reviewed."
        );
        vault.accept(&profile, &journal, &workspace)?;
        Ok((
            Joined {
                profile,
                workspace,
                base: vault.journal()?,
            },
            Receipt(self.link.channel),
        ))
    }
}

#[cfg(test)]
mod tests;
