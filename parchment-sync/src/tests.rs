//! Exercise the production transport, editor queue and real SQLite files.
//! Only the test's explicitly selected listener is online for each transfer.
use super::*;
use parchment_core::{
    model::{Block, BlockKind, RichText},
    storage::Store,
};
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

struct Reviewed {
    copy: pairing::Review,
    registration: thread::JoinHandle<Result<pairing::Registration>>,
}

struct Device {
    store: Store,
    doc: Arc<Workspace>,
    session: Session,
    profile: Profile,
    listener: Option<Listener>,
    review: Option<Box<Review>>,
    wakes: Arc<AtomicUsize>,
}

fn local() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

impl Device {
    fn start(path: &Path) -> Result<Self> {
        let (mut store, empty, _) = Store::open(path)?;
        let mut doc = empty.clone();
        doc.library.workspace_id = Some(new_id());
        let id = doc.add_page("Shared", None);
        store.save_with_session(&empty, &doc, Some(id), Some("Desktop session"))?;
        store.set_lan_settings(Some(&Profile::new(local(), "Desktop".into())?.bytes()?))?;
        drop(store);
        Self::open(path)
    }
    fn open(path: &Path) -> Result<Self> {
        let (store, doc, _) = Store::open_existing(path)?;
        let profile = Profile::read(store.lan_settings()?.unwrap())?;
        Ok(Self {
            doc: Arc::new(doc),
            session: Session::default(),
            store,
            profile,
            listener: None,
            review: None,
            wakes: Arc::default(),
        })
    }
    fn listen(&mut self) -> Result<()> {
        if self.listener.is_none() {
            self.profile.addr = local();
            let wakes = self.wakes.clone();
            self.listener = Some(Listener::start(&mut self.profile, move || {
                wakes.fetch_add(1, Ordering::Relaxed);
            })?);
            self.store.set_lan_settings(Some(&self.profile.bytes()?))?;
        }
        Ok(())
    }
    fn edit(&mut self, f: impl FnOnce(&mut Workspace)) -> Result<()> {
        let mut next = (*self.doc).clone();
        f(&mut next);
        self.store.save(&self.doc, &next, None)?;
        self.doc = Arc::new(next);
        Ok(())
    }
    fn add(&mut self, title: &str) -> Result<()> {
        self.edit(|w| {
            w.add_page(title, None);
        })
    }
    fn drive<T: Send>(&mut self, work: impl FnOnce(&Stop) -> Result<T> + Send) -> Result<T> {
        let stop = Stop::new();
        thread::scope(|scope| {
            let worker = scope.spawn(|| work(&stop));
            let end = Instant::now() + Duration::from_secs(12);
            let listener = self.listener.as_mut().unwrap();
            while !worker.is_finished() {
                if Instant::now() > end {
                    stop.cancel();
                    bail!("Peer worker timed out")
                }
                if let Some(pending) = listener.next_pending() {
                    let answer = Snapshot::read(&self.profile, &self.store, &self.doc)?
                        .answer(&pending.incoming())?
                        .commit(&mut self.profile, &mut self.store, None)?;
                    let reply = pending.deliver(answer);
                    if let Some(doc) = reply.workspace {
                        self.doc = doc;
                    }
                    if reply.review.is_some() {
                        self.review = reply.review;
                    }
                } else {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            worker.join().unwrap()
        })
    }
    fn preview(&mut self, name: &str) -> Result<Reviewed> {
        self.listen()?;
        let host = pairing::Browser::open(
            self.profile.addr,
            self.profile.name().into(),
            Some(&self.profile),
            || {},
        )?;
        let mut guest =
            pairing::Browser::open(discovery::device_address(None)?, name.into(), None, || {})?;
        let connect = host.invite(guest.local())?;
        let sender = thread::spawn(move || connect.send(&Stop::new()));
        let end = Instant::now() + Duration::from_secs(5);
        let incoming = loop {
            if let Some(request) = guest.incoming(std::slice::from_ref(host.local())) {
                break request;
            }
            ensure!(Instant::now() < end, "Invitation timed out");
            thread::sleep(Duration::from_millis(2));
        };
        let receiver = thread::spawn(move || incoming.accept(guest, &Stop::new()));
        let accepted = sender.join().unwrap()?;
        let profile = self.profile.clone();
        let protected = self.store.credentials().is_some();
        let doc = self.doc.clone();
        let registration =
            thread::spawn(move || accepted.confirm(&Stop::new(), &profile, &doc, protected));
        Ok(Reviewed {
            copy: receiver.join().unwrap()?,
            registration,
        })
    }

    fn enroll(&mut self, review: Reviewed, merge: Option<(Id, BTreeSet<Id>)>) -> Result<Joined> {
        let receiver = thread::spawn(move || -> Result<Joined> {
            let (joined, receipt) = review.copy.join(&Stop::new(), merge)?;
            receipt.saved()?;
            Ok(joined)
        });
        let sent = review.registration.join().unwrap().and_then(|r| {
            r.prepare(Snapshot::read(&self.profile, &self.store, &self.doc)?)?
                .commit(&mut self.profile, &mut self.store, None)?
                .send(&Stop::new())
        });
        let received = receiver.join().unwrap();
        sent?;
        received
    }

    fn pair(&mut self, path: &Path, name: &str) -> Result<Self> {
        let preview = self.preview(name)?;
        let joined = self.enroll(preview, None)?;
        Store::create_synced(
            path,
            &joined.workspace,
            None,
            &joined.profile.bytes()?,
            &joined.base,
        )?;
        Self::open(path)
    }
    fn exchange(&mut self, peer: &mut Self) -> Result<Applied> {
        self.listener = None;
        peer.listen()?;
        // Use the same persistent checkpoint and commit path as the editor;
        // the peer's synchronous listener exercises the cold path as well.
        let staged = self
            .session
            .read(&self.profile, &self.store, &self.doc)?
            .prepare()?;
        let mut round = self
            .session
            .commit(staged, &mut self.profile, &mut self.store, None)?;
        // Give the sync engine an exact address only for the online device.
        // Other devices are suspended, as when away from the LAN.
        for id in self.profile.peers().keys() {
            let addr = if *id == peer.profile.id() {
                peer.profile.addr
            } else {
                "127.0.0.1:1".parse()?
            };
            round.route.endpoints.insert(*id, addr);
        }
        let report = peer.drive(|stop| round.exchange(stop))?;
        let staged = self
            .session
            .read(&self.profile, &self.store, &self.doc)?
            .apply(&report)?;
        let update = self
            .session
            .commit(staged, &mut self.profile, &mut self.store, None)?;
        if let Some(doc) = &update.workspace {
            self.doc = doc.clone();
        }
        Ok(update)
    }
}

#[test]
fn warm_session_extends_the_saved_frontier_and_replays_offline_branches() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut desktop = Device::start(&dir.path().join("desktop"))?;
    let mut phone = desktop.pair(&dir.path().join("phone"), "Phone")?;
    let mut session = Session::default();
    let receive = |d: &mut Device, p: &mut Device, session: &mut Session| -> Result<Applied> {
        let staged = session.read(&d.profile, &d.store, &d.doc)?.prepare()?;
        let local = session.commit(staged, &mut d.profile, &mut d.store, None)?;
        let remote = prepare(&p.profile, &mut p.store, &p.doc, None)?;
        let parcel = exchange::Parcel {
            peer: p.profile.id(),
            addr: p.profile.route.roster.member(p.profile.id())?.addr,
            roster: p.profile.route.roster.clone(),
            data: remote.vault.since(&local.vault.vector())?.into(),
        };
        let staged = session
            .read(&d.profile, &d.store, &d.doc)?
            .apply_parcels(&[parcel])?;
        let applied = session.commit(staged, &mut d.profile, &mut d.store, None)?;
        if let Some(next) = &applied.workspace {
            d.doc = next.clone();
        }
        Ok(applied)
    };
    phone.add("First")?;
    prepare(&phone.profile, &mut phone.store, &phone.doc, None)?;
    phone.add("Second")?;
    let first = receive(&mut desktop, &mut phone, &mut session)?;
    assert!(first.workspace.is_some());
    assert_eq!(desktop.doc, phone.doc);
    let revision = desktop.store.lan_revision();
    assert!(
        receive(&mut desktop, &mut phone, &mut session)?
            .workspace
            .is_none()
    );
    assert_eq!(revision, desktop.store.lan_revision());
    desktop.add("Local")?;
    phone.add("Remote")?;
    let merged = receive(&mut desktop, &mut phone, &mut session)?;
    assert!(merged.review.is_none());
    assert_eq!(desktop.doc.pages.len(), 5);
    let reopened = Device::open(&dir.path().join("desktop"))?;
    let vault = Vault::read_journal(&reopened.store.lan_base()?, &reopened.profile.route)?;
    let journal::Materialized::Clean(doc) = vault.load(&reopened.profile, None)?.materialize()?
    else {
        panic!("An offline branch disappeared from the persisted journal");
    };
    assert_eq!(doc, *reopened.doc);
    assert_eq!(doc, *desktop.doc);
    Ok(())
}

#[test]
fn rejected_session_writes_do_not_publish_a_checkpoint_or_omit_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut d = Device::start(&dir.path().join("notebook"))?;
    let mut session = Session::default();
    let stage = |s: &Session, d: &Device| s.read(&d.profile, &d.store, &d.doc)?.prepare();
    session.commit(stage(&session, &d)?, &mut d.profile, &mut d.store, None)?;
    let initial = d.store.lan_base()?;
    let epoch = d.store.lan_epoch();
    d.add("First")?;
    let stale = stage(&session, &d)?;
    d.add("Second")?;
    assert!(
        session
            .commit(stale, &mut d.profile, &mut d.store, None)
            .is_err()
    );
    assert_eq!(d.store.lan_epoch(), epoch);
    assert_eq!(d.store.lan_base()?, initial);
    session.commit(stage(&session, &d)?, &mut d.profile, &mut d.store, None)?;
    let vault = Vault::read_journal(&d.store.lan_base()?, &d.profile.route)?;
    assert_eq!(vault.vector()[&d.profile.id()], 2);
    let journal::Materialized::Clean(doc) = vault.load(&d.profile, None)?.materialize()? else {
        panic!("stale session created conflicting changes");
    };
    assert_eq!(doc, *d.doc);
    // A different handle with exactly the same document revision must not
    // silently reuse a read prepared by the old handle.
    let stale = stage(&session, &d)?;
    let mut other = Store::open_existing(d.store.path())?.0;
    assert!(
        session
            .commit(stale, &mut d.profile, &mut other, None)
            .is_err()
    );
    other.set_lan_settings(None)?;
    assert!(stage(&session, &d).is_err());
    Ok(())
}

#[test]
fn durable_receipt_matches_only_its_saved_frontier_and_revision() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("peer");
    let mut d = Device::start(&path)?;
    let stage = d.session.read(&d.profile, &d.store, &d.doc)?.prepare()?;
    let write = stage.persist(&d.profile, &d.store, None)?;
    let done = thread::spawn(write).join().unwrap()?;
    stage.publish(&mut d.profile, &mut d.store, &mut d.session, done)?;
    drop(d);
    let mut d = Device::open(&path)?;
    let vault = Vault::read_journal(&d.store.lan_base()?, &d.profile.route)?;
    let (revision, receipt) = d.store.lan_checkpoint()?.unwrap();
    assert_eq!(
        vault.checkpoint(&d.profile, d.store.lan_revision())?,
        Some(receipt)
    );
    assert_ne!(
        vault.checkpoint(&d.profile, d.store.lan_revision() + 1)?,
        Some(receipt)
    );
    assert_ne!(
        Vault::default().checkpoint(&d.profile, d.store.lan_revision())?,
        Some(receipt)
    );
    let stage = d.session.read(&d.profile, &d.store, &d.doc)?.prepare()?;
    assert!(!stage.writes());
    d.store
        .save_with_session(&d.doc, &d.doc, None, Some("another tab"))?;
    assert_eq!(d.store.lan_checkpoint()?, Some((revision, receipt)));
    assert!(
        !d.session
            .read(&d.profile, &d.store, &d.doc)?
            .prepare()?
            .writes()
    );
    d.add("While closed")?;
    d.store
        .save_with_session(&d.doc, &d.doc, None, Some("another tab"))?;
    assert!(d.store.lan_checkpoint()?.is_none());
    let mut d = Device::open(&path)?;
    let stage = d.session.read(&d.profile, &d.store, &d.doc)?.prepare()?;
    assert!(stage.writes());
    d.session
        .commit(stage, &mut d.profile, &mut d.store, None)?;
    let journal =
        Vault::read_journal(&d.store.lan_base()?, &d.profile.route)?.load(&d.profile, None)?;
    let journal::Materialized::Clean(result) = journal.materialize()? else {
        panic!()
    };
    assert_eq!(result, *d.doc);
    // Simulate a syntactically valid but unrelated receipt. The signed
    // history remains authoritative and should be re-attested on commit.
    let old = Vault::read_journal(&d.store.lan_base()?, &d.profile.route)?;
    d.store.append_peer_checkpoint(
        &d.doc,
        &d.doc,
        None,
        (&old.header()?, &[]),
        &d.profile.bytes()?,
        Some(receipt),
    )?;
    let stage = d.session.read(&d.profile, &d.store, &d.doc)?.prepare()?;
    assert!(stage.writes());
    d.session
        .commit(stage, &mut d.profile, &mut d.store, None)?;
    let updated = Vault::read_journal(&d.store.lan_base()?, &d.profile.route)?;
    assert_eq!(old.vector(), updated.vector());
    assert_ne!(d.store.lan_checkpoint()?.unwrap().1, receipt);
    Ok(())
}

#[test]
fn staging_never_writes_and_even_read_only_results_recheck_access() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("desktop");
    let mut device = Device::start(&path)?;
    let snapshot = Snapshot::read(&device.profile, &device.store, &device.doc)?;
    let result = thread::spawn(move || snapshot.prepare()).join().unwrap()?;
    assert_eq!(result.revision(), device.store.lan_revision());
    assert!(device.store.lan_base()?.is_empty());
    device.add("Edited while preparing")?;
    assert_ne!(result.revision(), device.store.lan_revision());
    assert!(
        result
            .commit(&mut device.profile, &mut device.store, None)
            .is_err()
    );
    assert!(device.store.lan_base()?.is_empty());

    let stage = |d: &Device| Snapshot::read(&d.profile, &d.store, &d.doc)?.prepare();
    let result = stage(&device)?;
    let mut changed = device.profile.clone();
    changed.rename("Another name".into())?;
    assert!(
        result
            .commit(&mut changed, &mut device.store, None)
            .is_err()
    );
    assert!(device.store.lan_base()?.is_empty());
    stage(&device)?.commit(&mut device.profile, &mut device.store, None)?;
    assert!(!device.store.lan_base()?.is_empty());

    // No edits or pending changes. A different editor forgets the pairing
    // while a worker has a grant that would otherwise need no write at all.
    let result = stage(&device)?;
    let mut other = Store::open_existing(&path)?.0;
    other.set_lan_settings(None)?;
    assert!(
        result
            .commit(&mut device.profile, &mut device.store, None)
            .is_err()
    );
    assert!(other.lan_base()?.is_empty());
    Ok(())
}

#[test]
fn incoming_commit_can_be_restaged_without_acknowledging_stale_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("desktop");
    let mut desktop = Device::start(&path)?;
    let mut phone = desktop.pair(&dir.path().join("phone"), "Phone")?;
    phone.add("From phone")?;
    let round = prepare(&phone.profile, &mut phone.store, &phone.doc, None)?;
    let worker = thread::spawn(move || round.exchange(&Stop::new()));
    let listener = desktop.listener.as_ref().unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let pending = || -> Result<Pending> {
        loop {
            if let Some(request) = listener.next_pending() {
                return Ok(request);
            }
            ensure!(Instant::now() < deadline, "Timed out waiting for peer");
            thread::sleep(Duration::from_millis(1));
        }
    };
    let start = pending()?;
    let answer = Snapshot::read(&desktop.profile, &desktop.store, &desktop.doc)?
        .answer(&start.incoming())?
        .commit(&mut desktop.profile, &mut desktop.store, None)?;
    assert!(start.deliver(answer).workspace.is_none());
    let commit = pending()?;
    let incoming = commit.incoming();
    let stage = |d: &Device| {
        let snapshot = Snapshot::read(&d.profile, &d.store, &d.doc)?;
        let request = incoming.clone();
        thread::spawn(move || snapshot.answer(&request))
            .join()
            .unwrap()
    };
    let stale = stage(&desktop)?;
    desktop.add("Local edit during merge")?;
    assert!(
        stale
            .commit(&mut desktop.profile, &mut desktop.store, None)
            .is_err()
    );
    assert!(!worker.is_finished());
    let answer = stage(&desktop)?.commit(&mut desktop.profile, &mut desktop.store, None)?;
    let saved = Store::open_existing(&path)?.1;
    for title in ["Local edit during merge", "From phone"] {
        assert!(saved.pages.values().any(|page| page.title == title));
    }
    assert!(!worker.is_finished());
    assert_eq!(*commit.deliver(answer).workspace.unwrap(), saved);
    worker.join().unwrap()?;
    Ok(())
}

#[test]
fn three_devices_forward_offline_edits_once_and_survive_restarts() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = |s: &str| d.path().join(s);
    let mut desktop = Device::start(&path("desktop"))?;
    let mut phone = desktop.pair(&path("phone"), "Phone")?;
    drop(desktop);
    let mut tablet = phone.pair(&path("tablet"), "Tablet")?;
    phone.add("Only on phone")?;
    tablet.add("Only on tablet")?;
    tablet.exchange(&mut phone)?;
    assert_eq!(tablet.doc, phone.doc);
    assert!(phone.wakes.load(Ordering::Relaxed) > 0);
    assert_eq!(phone.listener.as_ref().unwrap().activity().recent, 1);
    drop(phone);
    // A previously unknown tablet authenticates using the grant signed by
    // the offline phone. The original device never paired with it directly.
    let mut desktop = Device::open(&path("desktop"))?;
    desktop.add("Only on desktop")?;
    let update = tablet.exchange(&mut desktop)?;
    assert_eq!(update.contacts, [desktop.profile.id()]);
    assert_eq!(desktop.doc, tablet.doc);
    assert_eq!(desktop.doc.pages.len(), 4);
    assert_eq!(desktop.profile.peers().len(), 2);
    drop(tablet);
    let mut phone = Device::open(&path("phone"))?;
    phone.exchange(&mut desktop)?;
    assert_eq!(phone.doc, desktop.doc);
    assert_eq!(
        desktop.store.tab_session()?.as_deref(),
        Some("Desktop session")
    );
    assert!(phone.store.tab_session()?.is_none());
    let db = desktop.store.lan_base()?;
    let revision = desktop.store.lan_revision();
    let replay = phone.exchange(&mut desktop)?;
    assert!(replay.workspace.is_none() && replay.review.is_none());
    assert_eq!(desktop.store.lan_base()?, db);
    assert_eq!(desktop.store.lan_revision(), revision);
    Ok(())
}

#[test]
fn pairing_preview_requires_a_workspace_id() -> Result<()> {
    let profile = Profile::new(local(), "Desktop".into())?;
    let mut workspace = Workspace::default();
    assert!(WorkspaceInfo::new(&profile, &workspace, profile.id()).is_err());
    let id = new_id();
    workspace.library.workspace_id = Some(id);
    assert_eq!(
        WorkspaceInfo::new(&profile, &workspace, profile.id())?.id,
        id
    );
    Ok(())
}

#[test]
fn mutual_approval_previews_without_enrolling_or_exporting_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut host = Device::start(&tmp.path().join("a"))?;
    let id = new_id();
    host.edit(|w| {
        w.library.workspace_id = Some(id);
        w.rename("Field notes").unwrap();
        w.add_page("Private page", None);
    })?;
    host.listen()?;
    let before = host.store.lan_revision();
    let stale = host.preview("Phone")?;
    let info = stale.copy.info();
    assert_eq!(info.name, "Field notes");
    assert_eq!(info.device, host.profile.name());
    assert_eq!(info.id, id);
    assert!(!serde_json::to_string(&info)?.contains("Private page"));
    assert_eq!(host.store.lan_revision(), before);
    assert!(host.store.lan_base()?.is_empty());
    host.edit(|w| w.rename("Renamed").unwrap())?;
    assert!(host.enroll(stale, None).is_err());
    let current = host.preview("Phone")?;
    assert_eq!(current.copy.info().name, "Renamed");
    let listener = host.listener.as_ref().unwrap();
    assert!(listener.take_connections().is_empty());
    assert_eq!(listener.activity(), Activity::default());
    assert!(host.profile.peers().is_empty());
    let copy = host.enroll(current, None)?;
    assert_eq!(copy.workspace, *host.doc);
    Ok(())
}

#[test]
fn reviewed_merge_is_staged_once_and_reaches_the_other_device() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut host = Device::start(&tmp.path().join("a"))?;
    let id = host.doc.library.workspace_id.unwrap();
    let source_id = new_id();
    let mut source = Workspace::default();
    source.library.workspace_id = Some(source_id);
    source.add_page("From phone", None);
    for duplicate in [(id, BTreeSet::new()), (source_id, BTreeSet::from([id]))] {
        let preview = host.preview("Phone")?;
        assert_eq!(preview.copy.info().id, id);
        assert!(host.enroll(preview, Some(duplicate)).is_err());
        assert!(host.profile.peers().is_empty());
    }
    let preview = host.preview("Phone")?;
    let mut joined = host.enroll(preview, Some((source_id, BTreeSet::new())))?;
    // A journal error after constructing the import must leave both parts untouched.
    let original = std::mem::replace(&mut joined.base.header, vec![1]);
    assert!(joined.merge_source(&source, source_id).is_err());
    assert_eq!(joined.workspace, *host.doc);
    assert_eq!(joined.base.header, [1]);
    joined.base.header = original;
    joined.merge_source(&source, source_id)?;
    assert!(joined.merge_source(&source, source_id).is_err());
    assert_eq!(host.doc.pages.len(), 1);
    assert_eq!(joined.workspace.pages.len(), 2);
    let path = tmp.path().join("b");
    Store::create_synced(
        &path,
        &joined.workspace,
        None,
        &joined.profile.bytes()?,
        &joined.base,
    )?;
    let mut phone = Device::open(&path)?;
    let vault = Vault::read_journal(&phone.store.lan_base()?, &phone.profile.route)?;
    assert!(vault.vector().contains_key(&phone.profile.id()));
    phone.exchange(&mut host)?;
    assert_eq!(host.doc, phone.doc);
    assert!(host.doc.library.merged_sources.contains(&source_id));
    assert!(host.doc.pages.values().any(|p| p.title == "From phone"));
    let preview = host.preview("Tablet")?;
    assert!(preview.copy.info().merged_sources.contains(&source_id));
    assert!(
        host.enroll(preview, Some((source_id, BTreeSet::new())))
            .is_err()
    );
    assert_eq!(host.profile.peers().len(), 1);
    Ok(())
}

#[test]
fn revocation_propagates_through_another_device_and_prevents_reenrollment() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let p = |s: &str| tmp.path().join(s);
    let mut a = Device::start(&p("a"))?;
    let mut b = a.pair(&p("b"), "B")?;
    let mut c = a.pair(&p("c"), "C")?;
    b.exchange(&mut a)?;
    a.profile.revoke(b.profile.id())?;
    a.store.set_lan_settings(Some(&a.profile.bytes()?))?;
    let stale_path = p("stale");
    Store::create_synced(
        &stale_path,
        &b.doc,
        None,
        &b.profile.bytes()?,
        &b.store.lan_base()?,
    )?;
    b.exchange(&mut a)?;
    assert!(b.profile.revoked() && Device::open(&p("b"))?.profile.revoked());
    let mut b = Device::open(&stale_path)?;
    c.exchange(&mut a)?;
    assert!(!c.profile.peers().contains_key(&b.profile.id()));
    drop(a);

    // A stale copy may still sign a child, but the chain is fenced.
    let mut child = b.pair(&p("child"), "New")?;
    assert!(child.exchange(&mut c).is_err());
    assert_eq!(c.profile.peers().len(), 1);
    Ok(())
}

#[test]
fn conflicts_are_durable_stale_reviews_fail_and_resolution_converges() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut a = Device::start(&tmp.path().join("a"))?;
    let mut b = a.pair(&tmp.path().join("b"), "Phone")?;
    let page = *a.doc.pages.keys().next().unwrap();
    a.edit(|w| w.pages.get_mut(&page).unwrap().title = "A".into())?;
    b.edit(|w| w.pages.get_mut(&page).unwrap().title = "B".into())?;
    let mut review = b.exchange(&mut a)?.review.context("expected a conflict")?;
    assert_eq!(a.doc.pages[&page].title, "A");
    assert_eq!(b.doc.pages[&page].title, "B");
    assert!(a.review.is_some());
    b.add("Unrelated")?;
    review.choices.fill(Some(merge::Side::Local));
    assert!(resolve(&mut review, &b.profile, &mut b.store, &b.doc, None).is_err());
    drop(b);
    let mut b = Device::open(&tmp.path().join("b"))?;
    let mut review = apply(
        Report::default(),
        &mut b.profile,
        &mut b.store,
        &b.doc,
        None,
    )?
    .review
    .unwrap();
    review.choices.fill(Some(merge::Side::Remote));
    let resolved = resolve(&mut review, &b.profile, &mut b.store, &b.doc, None)?;
    if let Some(doc) = resolved.workspace {
        b.doc = doc;
    }
    assert!(b.exchange(&mut a)?.review.is_none());
    assert_eq!(a.doc, b.doc);
    assert_eq!(a.doc.pages.len(), 2);
    Ok(())
}

#[test]
fn data_authorship_integrity_and_workspace_isolation_are_checked() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut a = Device::start(&tmp.path().join("a"))?;
    let b = Device::start(&tmp.path().join("b"))?;
    assert!(
        a.profile
            .route
            .roster
            .merge(&b.profile.route.roster)
            .is_err()
    );
    let round = prepare(&a.profile, &mut a.store, &a.doc, None)?;
    let mut data = round.vault.since(&journal::Vector::new())?;
    assert!(Vault::batch(&data, &b.profile.route).is_err());
    for pos in [0, 16, 24, 88, data.len() - 1] {
        data[pos] ^= 1;
        assert!(Vault::batch(&data, &a.profile.route).is_err());
        data[pos] ^= 1;
    }
    let mut forged = a.profile.clone();
    forged.rename("New name".into())?;
    let mut profile = serde_json::to_value(&forged)?;
    profile["route"]["roster"]["names"][a.profile.id().to_string()]["data"][1] = "Spoof".into();
    assert!(Profile::read(serde_json::to_vec(&profile)?).is_err());
    Ok(())
}

#[test]
fn encrypted_inviter_and_plain_joiner_can_change_local_protection_independently() -> Result<()> {
    use parchment_core::security::{Key, encrypted_id};
    let tmp = tempfile::tempdir()?;
    let first = tmp.path().join("first.sqlite3");
    let second = tmp.path().join("second.sqlite3");
    let mut host = Device::start(&first)?;
    let key = |n| Some((Key::new([n; 32]), [n; 16]));
    host.store.protect(key(1))?;
    let preview = host.preview("Phone")?;
    let joined = host.enroll(preview, None)?;
    Store::create_synced(
        &second,
        &joined.workspace,
        None,
        &joined.profile.bytes()?,
        &joined.base,
    )?;
    let mut phone = Device::open(&second)?;
    let group = host.profile.group();
    assert_eq!(encrypted_id(&first)?, Some([1; 16]));
    assert_eq!(encrypted_id(&second)?, None);
    assert!(!phone.store.credentials().is_some());
    phone.add("From the plain phone")?;
    host.add("From the encrypted desktop")?;
    phone.exchange(&mut host)?;
    assert_eq!(host.doc, phone.doc);
    assert_eq!(phone.doc.pages.len(), 3);

    phone.store.protect(key(2))?;
    host.store.protect(None)?;
    assert!(phone.store.credentials().is_some());
    assert!(!host.store.credentials().is_some());
    phone.store.protect(key(3))?;
    host.add("After removing the desktop password")?;
    phone.add("After changing the phone password")?;
    host.exchange(&mut phone)?;
    assert_eq!(host.doc, phone.doc);
    let expected = host.doc.clone();
    drop((host, phone));

    assert_eq!(encrypted_id(&first)?, None);
    assert_eq!(encrypted_id(&second)?, Some([3; 16]));
    assert!(Store::open_with_key(&second, key(2)).is_err());
    let desktop = Device::open(&first)?;
    let (phone, doc, _) = Store::open_with_key(&second, key(3))?;
    assert_eq!(desktop.profile.group(), group);
    assert_eq!(
        Profile::read(phone.lan_settings()?.unwrap())?.group(),
        group
    );
    assert_eq!(desktop.doc, expected);
    assert_eq!(doc, *expected);
    Ok(())
}

#[test]
fn changed_inviter_encryption_requires_an_updated_preview() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut host = Device::start(&tmp.path().join("host"))?;
    let stale = host.preview("Phone")?;
    host.store
        .protect(Some((parchment_core::security::Key::new([4; 32]), [5; 16])))?;
    assert!(host.enroll(stale, None).is_err());
    assert!(host.profile.peers().is_empty());
    assert!(host.store.credentials().is_some());
    Ok(())
}

#[test]
fn encrypted_peers_can_use_independent_passwords_and_data_nonces_are_unique() -> Result<()> {
    use parchment_core::security::Key;
    let tmp = tempfile::tempdir()?;
    let mut a = Device::start(&tmp.path().join("a"))?;
    a.store.protect(Some((Key::new([2; 32]), [3; 16])))?;
    let preview = a.preview("Phone")?;
    let joined = a.enroll(preview, None)?;
    let path = tmp.path().join("encrypted");
    let key = || Some((Key::new([5; 32]), [6; 16]));
    Store::create_synced(
        &path,
        &joined.workspace,
        key(),
        &joined.profile.bytes()?,
        &joined.base,
    )?;
    let (mut store, doc, last) = Store::open_with_key(&path, key())?;
    let round = prepare(&joined.profile, &mut store, &Arc::new(doc), last)?;
    let report = a.drive(|stop| round.exchange(stop))?;
    assert_eq!(report.parcels.len(), 1);
    assert!(report.parcels[0].data.is_empty());
    let cipher = joined.profile.cipher()?;
    let first = cipher.seal(vec![1; 20])?;
    let second = cipher.seal(vec![1; 20])?;
    assert_eq!(first.stamp, second.stamp);
    assert_ne!(first.bytes, second.bytes);
    Ok(())
}

#[test]
fn cancelled_transfer_cannot_write_and_missing_history_is_rejected() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut a = Device::start(&tmp.path().join("a"))?;
    let mut b = a.pair(&tmp.path().join("b"), "Tablet")?;
    let stop = Stop::new();
    stop.cancel();
    let round = prepare(&b.profile, &mut b.store, &b.doc, None)?;
    assert!(round.exchange(&stop).is_err());
    b.edit(|w| {
        let mut block = Block::of(BlockKind::Paragraph);
        block.text = RichText::from_plain("offline insert");
        w.pages.values_mut().next().unwrap().blocks.push(block);
    })?;
    let state = prepare(&b.profile, &mut b.store, &b.doc, None)?;
    let mut seen = state.vault.vector();
    seen.remove(&b.profile.id());
    let delta = state.vault.since(&seen)?;
    assert!(!delta.is_empty());
    let partial = Vault::batch(&delta, &b.profile.route)?;
    assert!(partial.load(&b.profile, None).is_err());
    Ok(())
}

#[test]
fn stale_registration_does_not_publish_the_grant_or_journal() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut host = Device::start(&tmp.path().join("host"))?;
    let reviewed = host.preview("Tablet")?;
    let recipient = thread::spawn(move || reviewed.copy.join(&Stop::new(), None));
    let registration = reviewed.registration.join().unwrap()?;
    let prepared = registration.prepare(Snapshot::read(&host.profile, &host.store, &host.doc)?)?;
    assert!(host.store.lan_base()?.is_empty());
    host.add("Changed after the review")?;
    assert!(
        prepared
            .commit(&mut host.profile, &mut host.store, None)
            .is_err()
    );
    assert!(recipient.join().unwrap().is_err());
    assert!(host.store.lan_base()?.is_empty());
    assert!(host.profile.peers().is_empty());
    assert!(
        Profile::read(host.store.lan_settings()?.unwrap())?
            .peers()
            .is_empty()
    );
    Ok(())
}

#[test]
fn interrupted_copy_cannot_report_success_without_the_save_receipt() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut host = Device::start(&tmp.path().join("host"))?;
    let reviewed = host.preview("Tablet")?;
    let recipient = thread::spawn(move || reviewed.copy.join(&Stop::new(), None));
    let transfer = reviewed
        .registration
        .join()
        .unwrap()?
        .prepare(Snapshot::read(&host.profile, &host.store, &host.doc)?)?
        .commit(&mut host.profile, &mut host.store, None)?;
    let sending = thread::spawn(move || transfer.send(&Stop::new()));
    let (copy, receipt) = recipient.join().unwrap()?;
    assert_eq!(copy.workspace, *host.doc);
    assert!(!sending.is_finished());
    drop(receipt);
    assert!(sending.join().unwrap().is_err());
    Ok(())
}
