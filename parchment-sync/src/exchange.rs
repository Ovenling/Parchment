//! Sync workers have a point-in-time transport grant. When they return the
//! editor rechecks the current grants and adds any intervening local changes.
use super::*;
use journal::{Journal, Materialized};
use parchment_core::storage::{Revision, Store, ValidatedWorkspace};

#[derive(Clone)]
pub struct Round {
    pub(super) route: Route,
    pub(super) addr: SocketAddr,
    pub(super) protected: bool,
    pub(super) vault: Vault,
}
pub(super) struct Parcel {
    pub peer: Id,
    pub addr: SocketAddr,
    pub roster: Roster,
    pub data: vault::Batch,
}
#[derive(Default)]
pub struct Report {
    pub(super) parcels: Vec<Parcel>,
}
#[derive(Default)]
pub struct Applied {
    pub workspace: Option<Arc<Workspace>>,
    pub review: Option<Box<Review>>,
    pub contacts: Vec<Id>,
}

pub(crate) struct PendingMerge {
    journal: Journal,
    group: Id,
    vault: Vault,
}

impl Round {
    pub(super) fn receive(&mut self, parcel: &Parcel) -> Result<bool> {
        let roster = self.route.roster.merge(&parcel.roster)?;
        ensure!(
            roster.active(parcel.peer) && self.route.me != parcel.peer,
            "This device was removed"
        );
        let mut changed = self.route.roster != roster;
        self.route.roster = roster;
        ensure!(
            allowed(parcel.addr.ip()) && parcel.addr.port() == PORT,
            "Invalid peer address"
        );
        changed |= self.route.endpoints.insert(parcel.peer, parcel.addr) != Some(parcel.addr);
        if self.route.active() {
            changed |= parcel.data.extend(&mut self.vault, &self.route)?;
        }
        Ok(changed)
    }
}

/// A saved, unlocked editor revision for local computation only. The transport
/// receives a committed Round, never this snapshot or an uncommitted result.
pub struct Snapshot {
    origin: Origin,
    base: Baseline,
}

type ReadJournal = Box<dyn FnOnce() -> Result<LanJournal> + Send>;
enum Baseline {
    Stored(ReadJournal, Option<(i64, Id)>),
    Verified {
        vault: Vault,
        doc: ValidatedWorkspace,
    },
}

/// One checkpoint per unlocked editor. Never transferred to the background
/// relay, serialized, or shared between replicas.
#[derive(Default)]
pub struct Session {
    cached: Option<Checkpoint>,
}

struct Checkpoint {
    epoch: u64,
    profile: Profile,
    doc: ValidatedWorkspace,
    vault: Vault,
}

impl Session {
    fn current(&self, profile: &Profile, store: &Store) -> Option<&Checkpoint> {
        self.cached
            .as_ref()
            .filter(|cached| cached.epoch == store.lan_epoch() && &cached.profile == profile)
    }

    /// The handoff publishes encrypted operations only. Reuse verified
    /// entries while the editor still owns its foreground grant.
    pub(super) fn sealed(
        &self,
        profile: &Profile,
        store: &Store,
        doc: &Workspace,
    ) -> Result<Vault> {
        if let Some(previous) = self.current(profile, store) {
            let mut vault = previous.vault.clone();
            if std::ptr::eq(previous.doc.snapshot().as_ref(), doc) {
                return Ok(vault);
            }
            let checked = ValidatedWorkspace::check(Arc::new(doc.clone()), Some(&previous.doc))?;
            vault.capture_from(profile, Some(previous.doc.snapshot()), &checked)?;
            Ok(vault)
        } else {
            let mut vault = Vault::read_journal(&store.lan_base()?, &profile.route)?;
            vault.capture(profile, doc)?;
            Ok(vault)
        }
    }

    pub fn read(&self, profile: &Profile, store: &Store, doc: &Arc<Workspace>) -> Result<Snapshot> {
        Snapshot::open(profile, store, doc, Some(self))
    }

    pub fn commit<T>(
        &mut self,
        staged: Staged<T>,
        profile: &mut Profile,
        store: &mut Store,
        last: Option<Id>,
    ) -> Result<T> {
        staged.commit_with(profile, store, last, Some(self))
    }
}

struct Origin {
    path: std::path::PathBuf,
    revision: i64,
    epoch: u64,
    encrypted: bool,
    profile: Profile,
    doc: Arc<Workspace>,
    session: bool,
    checked: Option<ValidatedWorkspace>,
    stored: journal::Vector,
}

/// The output remains private until the editor has checked that the input
/// revision still owns this workspace, even when no database write is needed.
#[must_use]
pub struct Staged<T> {
    origin: Origin,
    write: Option<Arc<Write>>,
    checkpoint: Option<Vault>,
    value: T,
}

pub struct Committed {
    writer: Store,
    write: Arc<Write>,
}

/// Results of the three peer exchanges. This enum carries no callbacks.
/// Keep each payload sealed inside its stage until the writer succeeds.
pub enum Delivery {
    Prepared(Box<Round>),
    Merged(Applied),
    Reply(Box<Answer>),
}

impl From<Staged<Round>> for Staged<Delivery> {
    fn from(staged: Staged<Round>) -> Self {
        staged.map(|r| Delivery::Prepared(Box::new(r)))
    }
}

impl From<Staged<Applied>> for Staged<Delivery> {
    fn from(staged: Staged<Applied>) -> Self {
        staged.map(Delivery::Merged)
    }
}

impl From<Staged<Answer>> for Staged<Delivery> {
    fn from(staged: Staged<Answer>) -> Self {
        staged.map(|answer| Delivery::Reply(Box::new(answer)))
    }
}

struct Write {
    profile: Profile,
    settings: Zeroizing<Vec<u8>>,
    header: Vec<u8>,
    entries: Vec<u8>,
    workspace: Option<ValidatedWorkspace>,
    receipt: Option<Id>,
}

impl Write {
    fn new(
        profile: Profile,
        vault: &Vault,
        stored: &journal::Vector,
        workspace: Option<ValidatedWorkspace>,
        revision: i64,
    ) -> Result<Self> {
        Ok(Self {
            receipt: vault.checkpoint(&profile, revision + 1)?,
            settings: profile.bytes()?,
            profile,
            header: vault.header()?,
            entries: vault.since(stored)?,
            workspace,
        })
    }

    fn save(&self, store: &mut Store, doc: &Arc<Workspace>, last: Option<Id>) -> Result<()> {
        let current = self
            .workspace
            .as_ref()
            .map_or(doc, ValidatedWorkspace::snapshot);
        let last = last.filter(|id| current.pages.contains_key(id));
        store.append_peer_checkpoint(
            doc,
            self.workspace
                .as_ref()
                .map_or(Revision::Pending(doc), Revision::Checked),
            last,
            (&self.header, &self.entries),
            &self.settings,
            self.receipt,
        )?;
        Ok(())
    }
}

impl<T> Staged<T> {
    pub fn change(&self) -> Option<&Arc<Workspace>> {
        self.write
            .as_ref()?
            .workspace
            .as_ref()
            .map(ValidatedWorkspace::snapshot)
    }

    pub fn writes(&self) -> bool {
        self.write.is_some()
    }

    /// The worker receives immutable writes and no network callbacks.
    /// The foreground keeps the exact stage for publication or retry.
    pub fn persist(
        &self,
        profile: &Profile,
        store: &Store,
        last: Option<Id>,
    ) -> Result<impl FnOnce() -> Result<Committed> + Send + use<T>> {
        self.check(profile, store)?;
        let open = store.lan_writer();
        let doc = self.origin.doc.clone();
        let write = self.write.clone().context("No pending changes")?;
        Ok(move || {
            let mut writer = open()?;
            writer.check_lan_revision()?;
            write.save(&mut writer, &doc, last)?;
            Ok(Committed { writer, write })
        })
    }

    pub fn publish(
        self,
        profile: &mut Profile,
        store: &mut Store,
        session: &mut Session,
        done: Committed,
    ) -> Result<T> {
        self.check(profile, store)?;
        ensure!(
            self.write
                .as_ref()
                .is_some_and(|w| Arc::ptr_eq(w, &done.write)),
            "Unexpected sync receipt"
        );
        store.accept_lan_write(&done.writer)?;
        self.finish(profile, store, Some(session))
    }

    /// If this differs from the editor's saved revision, stage the work again.
    pub fn revision(&self) -> i64 {
        self.origin.revision
    }

    fn map<U>(self, f: impl FnOnce(T) -> U) -> Staged<U> {
        Staged {
            origin: self.origin,
            write: self.write,
            checkpoint: self.checkpoint,
            value: f(self.value),
        }
    }

    pub(super) fn try_map<U>(self, f: impl FnOnce(T) -> Result<U>) -> Result<Staged<U>> {
        Ok(Staged {
            origin: self.origin,
            write: self.write,
            checkpoint: self.checkpoint,
            value: f(self.value)?,
        })
    }

    /// Commit against the exact grant and revision used to compute the result.
    /// The editor must save intervening edits and restage on a newer revision.
    pub fn commit(self, profile: &mut Profile, store: &mut Store, last: Option<Id>) -> Result<T> {
        self.commit_with(profile, store, last, None)
    }

    fn commit_with(
        self,
        profile: &mut Profile,
        store: &mut Store,
        last: Option<Id>,
        session: Option<&mut Session>,
    ) -> Result<T> {
        self.check(profile, store)?;
        store.check_lan_revision()?;
        if let Some(write) = &self.write {
            write.save(store, &self.origin.doc, last)?;
        }
        self.finish(profile, store, session)
    }

    fn check(&self, profile: &Profile, store: &Store) -> Result<()> {
        ensure!(
            store.path() == self.origin.path
                && store.lan_revision() == self.origin.revision
                && store.lan_epoch() == self.origin.epoch
                && store.credentials().is_some() == self.origin.encrypted
                && *profile == self.origin.profile,
            "Workspace or device access changed during sync. Sync again."
        );
        Ok(())
    }

    fn finish(
        self,
        profile: &mut Profile,
        store: &Store,
        session: Option<&mut Session>,
    ) -> Result<T> {
        let doc = self
            .write
            .as_ref()
            .and_then(|w| w.workspace.clone())
            .or(self.origin.checked);
        if let Some(write) = self.write {
            *profile = write.profile.clone();
        }
        // Publish the checkpoint only after the CAS and durable write.
        if let (Some(session), Some(vault), Some(doc)) = (session, self.checkpoint, doc) {
            session.cached = profile.ready().then(|| Checkpoint {
                epoch: store.lan_epoch(),
                profile: profile.clone(),
                doc,
                vault,
            });
        }
        Ok(self.value)
    }
}

impl Snapshot {
    pub fn read(profile: &Profile, store: &Store, doc: &Arc<Workspace>) -> Result<Self> {
        Self::open(profile, store, doc, None)
    }

    fn open(
        profile: &Profile,
        store: &Store,
        doc: &Arc<Workspace>,
        session: Option<&Session>,
    ) -> Result<Self> {
        store.check_lan_revision()?;
        ensure!(profile.ready(), "This device was removed");
        let base = if let Some(cached) = session.and_then(|s| s.current(profile, store)) {
            Baseline::Verified {
                vault: cached.vault.clone(),
                doc: cached.doc.clone(),
            }
        } else {
            Baseline::Stored(Box::new(store.lan_reader()?), store.lan_checkpoint()?)
        };
        Ok(Self {
            origin: Origin {
                path: store.path().to_owned(),
                revision: store.lan_revision(),
                epoch: store.lan_epoch(),
                encrypted: store.credentials().is_some(),
                profile: profile.clone(),
                doc: doc.clone(),
                session: session.is_some(),
                checked: None,
                stored: journal::Vector::new(),
            },
            base,
        })
    }

    pub(super) fn profile(&self) -> &Profile {
        &self.origin.profile
    }

    pub(super) fn doc(&self) -> &Arc<Workspace> {
        &self.origin.doc
    }

    pub(super) fn unchanged<T>(self, value: T) -> Staged<T> {
        Staged {
            origin: self.origin,
            write: None,
            checkpoint: None,
            value,
        }
    }

    fn load(mut self) -> Result<(Origin, Round, bool)> {
        let profile = &self.origin.profile;
        let (mut vault, baseline, receipt_matches) = match self.base {
            Baseline::Stored(read, receipt) => {
                // A receipt avoids decryption and replay. Always verify the
                // signatures and validate the first document of a session.
                let vault = Vault::read_journal(&read()?, &profile.route)?;
                let verified = match receipt {
                    Some((revision, tag)) if revision <= self.origin.revision => {
                        Some(tag) == vault.checkpoint(profile, revision)?
                    }
                    _ => false,
                };
                (vault, None, verified)
            }
            Baseline::Verified { vault, doc } => (vault, Some(doc), false),
        };
        self.origin.stored = vault.vector();
        let changed = if self.origin.session || receipt_matches {
            let checked = ValidatedWorkspace::check(self.origin.doc.clone(), baseline.as_ref())?;
            let previous = if receipt_matches {
                Some(self.origin.doc.as_ref())
            } else {
                baseline.as_ref().map(|doc| doc.snapshot().as_ref())
            };
            let captured = vault.capture_from(profile, previous, &checked)?;
            self.origin.checked = Some(checked);
            // Re-attest an independently saved frontier even without a new entry.
            captured || previous.is_none() && !vault.pending()
        } else {
            vault.capture(profile, &self.origin.doc)?
        };
        let round = Round {
            route: profile.route.clone(),
            protected: self.origin.encrypted,
            addr: profile.addr,
            vault,
        };
        Ok((self.origin, round, changed))
    }

    pub fn prepare(self) -> Result<Staged<Round>> {
        self.stage_round(None)
    }

    /// Capture the journal and sign the new membership in one SQLite write.
    pub(super) fn stage_round(
        self,
        enrollment: Option<membership::Member>,
    ) -> Result<Staged<Round>> {
        let (origin, mut round, changed) = self.load()?;
        let write = (changed || enrollment.is_some())
            .then(|| {
                let mut profile = origin.profile.clone();
                if let Some(member) = enrollment {
                    ensure!(
                        !round.vault.pending(),
                        "Resolve pending conflicts before pairing"
                    );
                    profile.enroll(member)?;
                    round.route.roster = profile.route.roster.clone();
                }
                Write::new(profile, &round.vault, &origin.stored, None, origin.revision)
            })
            .transpose()?;
        Ok(Staged {
            checkpoint: origin.session.then(|| round.vault.clone()),
            origin,
            write: write.map(Arc::new),
            value: round,
        })
    }

    pub fn apply(self, report: &Report) -> Result<Staged<Applied>> {
        self.apply_parcels(&report.parcels)
    }

    pub(super) fn apply_parcels(self, parcels: &[Parcel]) -> Result<Staged<Applied>> {
        let (origin, mut round, mut changed) = self.load()?;
        let mut contacts = Vec::new();
        for parcel in parcels {
            if !round.route.active() {
                break;
            }
            changed |= round.receive(parcel)?;
            contacts.push(parcel.peer);
        }
        finish(origin, round, changed, contacts)
    }
}

pub fn prepare(
    profile: &Profile,
    store: &mut Store,
    doc: &Arc<Workspace>,
    last: Option<Id>,
) -> Result<Round> {
    // Capture cannot change membership.
    Snapshot::read(profile, store, doc)?
        .prepare()?
        .commit(&mut profile.clone(), store, last)
}

pub fn apply(
    report: Report,
    profile: &mut Profile,
    store: &mut Store,
    doc: &Arc<Workspace>,
    last: Option<Id>,
) -> Result<Applied> {
    Snapshot::read(profile, store, doc)?
        .apply(&report)?
        .commit(profile, store, last)
}

pub(super) fn reclaim(
    remote: Round,
    profile: &mut Profile,
    store: &mut Store,
    doc: &Arc<Workspace>,
    last: Option<Id>,
) -> Result<Applied> {
    let (origin, mut round, mut changed) = Snapshot::read(profile, store, doc)?.load()?;
    ensure!(
        round.route.me == remote.route.me && round.route.verifier == remote.route.verifier,
        "Background identity changed"
    );
    let roster = round.route.roster.merge(&remote.route.roster)?;
    changed |= roster != round.route.roster || round.route.endpoints != remote.route.endpoints;
    round.route.roster = roster;
    round.route.endpoints = remote.route.endpoints;
    changed |= round.vault.extend(&remote.vault)?;
    finish(origin, round, changed, Vec::new())?.commit(profile, store, last)
}

fn finish(
    origin: Origin,
    round: Round,
    mut changed: bool,
    contacts: Vec<Id>,
) -> Result<Staged<Applied>> {
    let mut next = origin.profile.clone();
    next.route = round.route;
    let mut applied = Applied {
        contacts,
        ..Default::default()
    };
    let mut vault = round.vault;
    if vault.pending()
        && next.ready()
        && origin.session
        && let Some(merged) = vault.advance(&next, &origin.doc)?
    {
        applied.workspace = (*origin.doc != merged).then(|| Arc::new(merged));
        changed = true;
    } else if vault.pending() && next.ready() {
        let journal = vault.load(&next, None)?;
        match journal.materialize()? {
            Materialized::Clean(merged) => {
                vault.accept(&next, &journal, &merged)?;
                applied.workspace = (*origin.doc != merged).then(|| Arc::new(merged));
                changed = true;
            }
            Materialized::Conflict(mut review) => {
                // Save even unmerged entries. The other device can leave the
                // network or the editor can close before review finishes.
                review.before = origin.doc.clone();
                review.pending = Some(Box::new(PendingMerge {
                    group: next.group(),
                    journal,
                    vault: vault.clone(),
                }));
                applied.review = Some(review);
            }
        }
    }
    let write = changed
        .then(|| {
            Write::new(
                next,
                &vault,
                &origin.stored,
                applied
                    .workspace
                    .clone()
                    .map(|doc| ValidatedWorkspace::check(doc, origin.checked.as_ref()))
                    .transpose()?,
                origin.revision,
            )
        })
        .transpose()?;
    Ok(Staged {
        checkpoint: origin.session.then_some(vault),
        origin,
        write: write.map(Arc::new),
        value: applied,
    })
}

pub fn resolve(
    review: &mut Review,
    profile: &Profile,
    store: &mut Store,
    doc: &Arc<Workspace>,
    last: Option<Id>,
) -> Result<Applied> {
    ensure!(
        &review.before == doc && profile.ready(),
        "Your notes changed. Sync again to review."
    );
    store.check_lan_revision()?;
    let mut state = review.pending.take().context("Reopen conflict review")?;
    let result = (|| {
        let existing = Vault::read_journal(&store.lan_base()?, &profile.route)?;
        ensure!(
            profile.group() == state.group && existing.bytes()? == state.vault.bytes()?,
            "Sync history changed. Review again."
        );
        state.journal.resolve(profile.id(), review)?;
        match state.journal.materialize()? {
            Materialized::Clean(merged) => {
                let mut vault = state.vault.clone();
                vault.accept(profile, &state.journal, &merged)?;
                let workspace = (**doc != merged).then(|| Arc::new(merged));
                let known = existing.vector();
                Write::new(
                    profile.clone(),
                    &vault,
                    &known,
                    workspace
                        .clone()
                        .map(|doc| ValidatedWorkspace::check(doc, None))
                        .transpose()?,
                    store.lan_revision(),
                )?
                .save(store, doc, last)?;
                Ok(Applied {
                    workspace,
                    ..Default::default()
                })
            }
            Materialized::Conflict(mut more) => {
                more.before = doc.clone();
                Ok(Applied {
                    review: Some(more),
                    ..Default::default()
                })
            }
        }
    })();
    match result {
        Ok(mut applied) => {
            if let Some(next) = &mut applied.review {
                next.pending = Some(state);
            }
            Ok(applied)
        }
        Err(e) => {
            review.pending = Some(state);
            Err(e)
        }
    }
}
