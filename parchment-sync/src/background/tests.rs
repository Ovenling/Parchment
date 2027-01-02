use super::*;
use crate::membership::Enrollment;

struct Devices {
    desktop: Profile,
    tablet: Profile,
    common: Workspace,
    first: Id,
    second: Id,
    base: LanJournal,
}

impl Devices {
    fn paired() -> Result<Self> {
        let addr = SocketAddr::from(([127, 0, 0, 1], PORT));
        let mut desktop = Profile::new(addr, "Desktop".into())?;
        let enrollment = Enrollment::new(addr, "Tablet".into())?;
        desktop.enroll(enrollment.member.clone())?;
        let tablet = enrollment.finish(desktop.route.roster.clone(), desktop.secret.clone())?;
        let mut common = Workspace::default();
        let first = common.add_page("Private notebook", None);
        let second = common.add_page("Private diary", None);
        let mut vault = Vault::default();
        vault.capture(&desktop, &common)?;
        Ok(Self {
            desktop,
            tablet,
            common,
            first,
            second,
            base: vault.journal()?,
        })
    }

    fn edit(&self, page: Id, title: &str) -> Workspace {
        let mut next = self.common.clone();
        next.pages.get_mut(&page).unwrap().title = title.into();
        next
    }

    fn closed(
        &self,
        root: &Path,
        profile: &Profile,
        doc: &Workspace,
        encrypted: bool,
    ) -> Result<Arc<Job>> {
        let path = root.join("notes.sqlite3");
        Store::create_synced(
            &path,
            doc,
            encrypted.then(credentials),
            &profile.bytes()?,
            &self.base,
        )?;
        let (store, workspace, _) = Store::open_with_key(&path, encrypted.then(credentials))?;
        let lease = Lease::enable_in(&root.join("state"), &store, profile)?;
        let dir = lease.dir.clone();
        lease.handoff(&store, profile, &workspace)?;
        drop((lease, store));
        Ok(Arc::new(Job::read(&dir)?))
    }
}

fn credentials() -> security::Credentials {
    (security::Key::new([0xab; 32]), [0xcd; 16])
}

fn rename(path: &Path, page: Id, title: &str) -> Result<()> {
    let (mut store, before, _) = Store::open_existing(path)?;
    let mut next = before.clone();
    next.pages.get_mut(&page).unwrap().title = title.into();
    store.save(&before, &next, Some(page))
}

fn state(job: &Job) -> Result<(Store, Workspace, Option<Id>)> {
    Store::open_with_key(&job.binding.path, job.protected().then(credentials))
}

fn claim(job: &Job) -> Result<Lease> {
    Lease::acquire_in(job.dir.parent().unwrap(), &job.binding.path)?
        .context("Missing peer registration")
}

fn reopen(job: &Job) -> Result<(Workspace, Option<Box<Review>>)> {
    let lease = claim(job)?;
    let (mut store, mut doc, mut last) = state(job)?;
    let mut profile = Profile::read(store.lan_settings()?.unwrap())?;
    let review = lease.reclaim(&mut store, &mut profile, &mut doc, &mut last)?;
    assert!(!job.dir.join(READY).exists());
    assert!(!job.dir.join(HEAD).exists());
    assert!(job.claim().is_err());
    Ok((doc, review))
}

// Device names and the transport credentials identify the peers. The
// helper must never acquire either key needed to create workspace changes.
fn check_spool(job: &Job, profile: &Profile, private: Id) -> Result<()> {
    assert!(job.protected());
    for item in fs::read_dir(&job.dir)? {
        let file = item?;
        let bytes = fs::read(file.path())?;
        for needle in [
            b"Private notebook".as_slice(),
            b"Private diary",
            private.as_bytes(),
            private.to_string().as_bytes(),
            &profile.secret.0,
            &serde_json::to_vec(&profile.secret)?,
            &profile.writer.0,
            &serde_json::to_vec(&profile.writer)?,
            credentials().0.as_ref(),
            &serde_json::to_vec(&[0xab_u8; 32])?,
        ] {
            assert!(
                !bytes.windows(needle.len()).any(|s| s == needle),
                "Private data in {:?}",
                file.file_name()
            );
        }
    }
    Ok(())
}

#[test]
fn closed_peers_exchange_both_ways_and_do_not_reapply_changes() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let d = Devices::paired()?;
    let mut desktop_edit = d.edit(d.first, "Desktop edit");
    let tablet_edit = d.edit(d.second, "Tablet edit");
    let desktop = d.closed(a.path(), &d.desktop, &desktop_edit, false)?;
    let tablet = d.closed(b.path(), &d.tablet, &tablet_edit, false)?;
    let first = desktop.listen()?;
    let second = tablet.listen()?;
    assert!(tablet.exchange(&Stop::new(), Some(second.address()))?);
    desktop_edit.pages.get_mut(&d.second).unwrap().title = "Tablet edit".into();
    let (store, actual, _) = state(&desktop)?;
    assert_eq!(actual, desktop_edit);
    assert_eq!(state(&tablet)?.1, desktop_edit);
    let ledger = store.lan_base()?;
    let revision = store.lan_revision();
    assert!(!tablet.exchange(&Stop::new(), Some(second.address()))?);
    assert_eq!(state(&desktop)?.0.lan_revision(), revision);
    assert_eq!(state(&desktop)?.0.lan_base()?, ledger);
    // The peer which received the first connection can initiate the next.
    rename(&tablet.binding.path, d.first, "Later on the tablet")?;
    assert!(desktop.exchange(&Stop::new(), Some(first.address()))?);
    assert_eq!(
        state(&desktop)?.1.pages[&d.first].title,
        "Later on the tablet"
    );
    assert_eq!(state(&desktop)?.1, state(&tablet)?.1);
    Ok(())
}

#[test]
fn conflicts_survive_restarts_and_manual_resolution_reaches_the_other_peer() -> Result<()> {
    for encrypted in [false, true] {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let d = Devices::paired()?;
        let here = d.edit(d.first, "Computer");
        let there = d.edit(d.first, "Tablet edit");
        let computer = d.closed(a.path(), &d.desktop, &here, encrypted)?;
        let tablet = d.closed(b.path(), &d.tablet, &there, encrypted)?;
        let relay = computer.listen()?;
        tablet.exchange(&Stop::new(), None)?;
        assert_eq!(state(&computer)?.1, here);
        assert_eq!(state(&tablet)?.1, there);
        let (doc, review) = reopen(&tablet)?;
        assert_eq!(doc, there);
        assert!(review.is_some());
        // Closing the review leaves both sealed branches in the file.
        let (mut store, before, last) = state(&tablet)?;
        let mut profile = Profile::read(store.lan_settings()?.unwrap())?;
        let before = Arc::new(before);
        let mut review = apply(Report::default(), &mut profile, &mut store, &before, last)?
            .review
            .context("Missing conflict after restart")?;
        assert_eq!(review.before, before);
        assert_eq!(review.conflicts.len(), 1);
        review.choices[0] = Some(if review.conflicts[0].local == "Tablet edit" {
            merge::Side::Local
        } else {
            merge::Side::Remote
        });
        let applied = resolve(&mut review, &profile, &mut store, &before, last)?;
        assert!(applied.review.is_none());
        let resolved = applied.workspace.unwrap_or(before);
        assert_eq!(*resolved, there);
        let lease = claim(&tablet)?;
        lease.handoff(&store, &profile, &resolved)?;
        drop((store, lease));
        Job::read(&tablet.dir)?.exchange(&Stop::new(), None)?;
        drop(relay);
        let (doc, review) = reopen(&computer)?;
        assert_eq!(doc, there);
        assert!(review.is_none());
    }
    Ok(())
}

#[test]
fn cached_encrypted_handoff_includes_last_save_and_checks_replaced_spools() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut d = Devices::paired()?;
    let path = tmp.path().join("notes.sqlite3");
    Store::create_synced(
        &path,
        &d.common,
        Some(credentials()),
        &d.desktop.bytes()?,
        &d.base,
    )?;
    let (mut store, original, _) = Store::open_with_key(&path, Some(credentials()))?;
    let original = Arc::new(original);
    let mut session = Session::default();
    let stage = session.read(&d.desktop, &store, &original)?.prepare()?;
    session.commit(stage, &mut d.desktop, &mut store, None)?;
    let next = d.edit(d.second, "Just before locking");
    store.save(&original, &next, None)?;
    let lease = Lease::enable_in(&tmp.path().join("state"), &store, &d.desktop)?;
    lease.handoff_cached(&store, &d.desktop, &next, &session)?;
    let job = Job::read(&lease.dir)?;
    drop((lease, session, store, original));
    let guard = job.claim()?;
    let round = job.load()?.0;
    assert_eq!(round.vault.vector()[&d.desktop.id()], 2);
    assert!(job.cache.lock().unwrap().is_some());
    check_spool(&job, &d.desktop, d.first)?;
    let journal = round.vault.load(&d.desktop, None)?;
    let journal::Materialized::Clean(loaded) = journal.materialize()? else {
        panic!()
    };
    assert_eq!(loaded, next);
    atomic(&job.dir, HEAD, |out| Ok(out.write_all(b"corrupt")?))?;
    assert!(job.load().is_err());
    drop(guard);
    Ok(())
}

#[test]
fn protected_exchange_survives_helper_restart_without_unsealing_either_database() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let d = Devices::paired()?;
    let left = d.edit(d.first, "Private notebook revision");
    let right = d.edit(d.second, "Private diary revision");
    let desktop = d.closed(a.path(), &d.desktop, &left, true)?;
    let tablet = d.closed(b.path(), &d.tablet, &right, true)?;
    let disk_a = fs::read(&desktop.binding.path)?;
    let disk_b = fs::read(&tablet.binding.path)?;
    {
        let _service = desktop.listen()?;
        assert!(!tablet.exchange(&Stop::new(), None)?);
    }
    let first = desktop.get()?.vault.vector();
    assert_eq!(first, tablet.get()?.vault.vector());
    assert!(first.contains_key(&d.desktop.id()) && first.contains_key(&d.tablet.id()));
    {
        let mobile = Arc::new(Job::read(&tablet.dir)?);
        let _service = mobile.listen()?;
        Job::read(&desktop.dir)?.exchange(&Stop::new(), None)?;
    }
    assert_eq!(first, desktop.get()?.vault.vector());
    assert_eq!(first, tablet.get()?.vault.vector());
    assert_eq!(fs::read(&desktop.binding.path)?, disk_a);
    assert_eq!(fs::read(&tablet.binding.path)?, disk_b);
    check_spool(&desktop, &d.desktop, d.first)?;
    check_spool(&tablet, &d.tablet, d.second)?;
    let mut expected = left;
    expected.pages.get_mut(&d.second).unwrap().title = "Private diary revision".into();
    for job in [desktop, tablet] {
        let (doc, review) = reopen(&job)?;
        assert!(review.is_none());
        assert_eq!(doc, expected);
        assert_eq!(state(&job)?.1, expected);
    }
    Ok(())
}

#[test]
fn local_password_changes_keep_the_background_registration_bound_to_the_new_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let devices = Devices::paired()?;
    let mut current = devices.closed(dir.path(), &devices.desktop, &devices.common, false)?;
    let mut current_key = None;
    for next in [
        Some(credentials()),
        Some((security::Key::new([31; 32]), [32; 16])),
        None,
    ] {
        let mut lease = claim(&current)?;
        let (mut store, mut doc, mut last) =
            Store::open_with_key(&current.binding.path, current_key)?;
        let mut profile = Profile::read(store.lan_settings()?.unwrap())?;
        assert!(
            lease
                .reclaim(&mut store, &mut profile, &mut doc, &mut last)?
                .is_none()
        );
        store.protect(next.clone())?;
        current_key = next;
        assert!(current.binding.check().is_err());
        lease.rebind_after_protection_change(&store, &profile)?;
        lease.handoff(&store, &profile, &doc)?;
        drop((lease, store));
        current = Arc::new(Job::read(&current.dir)?);
        assert_eq!(
            current.binding.salt,
            current_key.as_ref().map(|(_, salt)| *salt)
        );
        assert_eq!(current.binding.workspace, devices.desktop.group());
    }
    assert_eq!(reopen(&current)?.0, devices.common);
    Ok(())
}

#[test]
fn mixed_protection_merges_plain_edits_immediately_and_sealed_edits_on_unlock() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let d = Devices::paired()?;
    let private = d.edit(d.first, "Private notebook locked edits");
    let plain = d.edit(d.second, "Private diary tablet edits");
    let desktop = d.closed(a.path(), &d.desktop, &private, true)?;
    let tablet = d.closed(b.path(), &d.tablet, &plain, false)?;
    let locked_bytes = fs::read(&desktop.binding.path)?;
    let desktop_listener = desktop.listen()?;
    let tablet_listener = tablet.listen()?;

    assert!(tablet.exchange(&Stop::new(), Some(tablet_listener.address()))?);
    let mut expected = private;
    expected.pages.get_mut(&d.second).unwrap().title = "Private diary tablet edits".into();
    assert_eq!(Store::open_existing(&tablet.binding.path)?.1, expected);
    assert_eq!(
        desktop.get()?.vault.vector(),
        tablet.load()?.0.vault.vector()
    );

    // The locked device can also initiate sync. Its helper only updates the sealed journal.
    rename(&tablet.binding.path, d.second, "Private diary later edit")?;
    assert!(!desktop.exchange(&Stop::new(), Some(desktop_listener.address()))?);
    drop((desktop_listener, tablet_listener));
    assert_eq!(fs::read(&desktop.binding.path)?, locked_bytes);
    check_spool(&desktop, &d.desktop, d.first)?;

    expected.pages.get_mut(&d.second).unwrap().title = "Private diary later edit".into();
    let (doc, review) = reopen(&desktop)?;
    assert!(review.is_none());
    assert_eq!(doc, expected);
    assert_eq!(state(&desktop)?.1, expected);
    assert!(Store::open_existing(&desktop.binding.path).is_err());
    assert_eq!(Store::open_existing(&tablet.binding.path)?.1, expected);
    Ok(())
}

#[test]
fn corrupt_unknown_or_revoked_updates_never_enter_a_closed_workspace() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let mut d = Devices::paired()?;
    let desktop = d.closed(a.path(), &d.desktop, &d.common, false)?;
    let tablet = d.closed(
        b.path(),
        &d.tablet,
        &d.edit(d.second, "Remote update"),
        false,
    )?;
    let _relay = desktop.listen()?;
    let round = tablet.load()?.0;
    let mut data = round.vault.since(&desktop.load()?.0.vault.vector())?;
    *data.last_mut().context("Missing delta")? ^= 1;
    let damaged = exchange::Parcel {
        peer: d.tablet.id(),
        addr: d.tablet.addr,
        roster: d.tablet.route.roster.clone(),
        data: data.into(),
    };
    assert!(desktop.serve(Request::Commit(Box::new(damaged))).is_err());
    let mut bad = tablet.load()?.0;
    bad.route.auth = Token::new()?;
    assert!(bad.exchange(&Stop::new()).is_err());
    // Knowing the transport endpoint and public certificate does not confer
    // membership. Try a valid signed request from an unrelated workspace.
    let mut outsider = Profile::new(d.tablet.addr, "Other workspace".into())?;
    outsider.enroll(d.desktop.route.roster.member(d.desktop.id())?.clone())?;
    let mut stranger = tablet.load()?.0;
    stranger.route = outsider.route;
    assert!(stranger.exchange(&Stop::new()).is_err());
    assert_eq!(state(&desktop)?.1, d.common);
    assert_eq!(state(&desktop)?.0.lan_base()?, d.base);

    // Removed devices receive an authenticated removal notice, with no
    // workspace data in either direction even when both have new changes.
    d.desktop.revoke(d.tablet.id())?;
    let mut store = state(&desktop)?.0;
    store.set_lan_settings(Some(&d.desktop.bytes()?))?;
    rename(&desktop.binding.path, d.first, "After removal")?;
    let report = tablet.load()?.0.exchange(&Stop::new())?;
    assert_eq!(report.parcels.len(), 1);
    assert!(report.parcels[0].data.is_empty());
    let before = state(&tablet)?.0.lan_base()?;
    assert!(!tablet.exchange(&Stop::new(), None)?);
    let (tablet_store, local, _) = state(&tablet)?;
    assert!(Profile::read(tablet_store.lan_settings()?.unwrap())?.revoked());
    assert_eq!(tablet_store.lan_base()?, before);
    assert_eq!(local, d.edit(d.second, "Remote update"));
    assert_eq!(state(&desktop)?.1, d.edit(d.first, "After removal"));
    Ok(())
}

#[test]
fn foreground_ownership_disabling_and_file_replacement_fence_previous_jobs() -> Result<()> {
    let a = tempfile::tempdir()?;
    let root = a.path().join("state");
    let d = Devices::paired()?;
    let old = d.closed(a.path(), &d.desktop, &d.common, false)?;
    let path = &old.binding.path;
    let lease = claim(&old)?;
    assert!(old.claim().is_err());
    lease.disable()?;
    drop(lease);
    assert!(Job::read(&old.dir).is_err());
    assert!(Lease::acquire_in(&root, path)?.is_none());
    let (store, doc, _) = state(&old)?;
    let lease = Lease::enable_in(&root, &store, &d.desktop)?;
    lease.handoff(&store, &d.desktop, &doc)?;
    drop((lease, store));
    let current = Job::read(&old.dir)?;
    assert!(old.claim().is_err());
    current.claim()?;
    fs::rename(path, a.path().join("moved.sqlite3"))?;
    assert!(current.claim().is_err());
    assert!(!path.exists());
    Store::create_synced(path, &doc, None, &d.desktop.bytes()?, &d.base)?;
    assert!(current.claim().is_err());
    assert!(Lease::acquire_in(&root, path)?.is_none());
    Ok(())
}

#[test]
fn transfer_releases_local_ownership_and_rechecks_before_publishing() -> Result<()> {
    for disable in [true, false] {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let d = Devices::paired()?;
        let remote = d.edit(d.first, "Other peer");
        let local = d.edit(d.second, "Initial tablet edit");
        let desktop = d.closed(a.path(), &d.desktop, &remote, false)?;
        let tablet = d.closed(b.path(), &d.tablet, &local, false)?;
        let state_before = desktop.load()?.0;
        let other = desktop.clone();
        let during = tablet.clone();
        let page = d.second;
        let _relay = Relay::background(&state_before, move |request| {
            if matches!(request, Request::Start(_)) {
                let lease = claim(&during)?;
                if disable {
                    lease.disable()?;
                } else {
                    rename(&during.binding.path, page, "While waiting")?;
                }
            }
            other.serve(request)
        })?;
        let outcome = tablet.exchange(&Stop::new(), None);
        if disable {
            assert!(outcome.is_err());
            assert!(tablet.claim().is_err());
            assert_eq!(state(&desktop)?.1, remote);
            assert_eq!(state(&tablet)?.1, local);
        } else {
            assert!(outcome?);
            let doc = state(&tablet)?.1;
            assert_eq!(doc.pages[&d.first].title, "Other peer");
            assert_eq!(doc.pages[&d.second].title, "While waiting");
        }
    }
    Ok(())
}

#[test]
fn scheduled_pass_observes_cancellation_ownership_and_encrypted_handoffs() -> Result<()> {
    for encrypted in [false, true] {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let d = Devices::paired()?;
        let changed = d.edit(d.first, "Private notebook update");
        let desktop = d.closed(a.path(), &d.desktop, &changed, encrypted)?;
        let tablet = d.closed(b.path(), &d.tablet, &d.common, encrypted)?;
        let root = b.path().join("state");
        assert!(scheduled::registered_in(&root)?);
        let _relay = desktop.listen()?;
        let cancelled = Stop::new();
        cancelled.cancel();
        assert!(!scheduled::run_in(&root, &cancelled, false)?);
        let lease = claim(&tablet)?;
        assert!(lease.last_check().is_none());
        assert!(!scheduled::run_in(&root, &Stop::new(), false)?);
        assert!(lease.last_check().is_none());
        assert_eq!(state(&tablet)?.1, d.common);
        drop(lease);
        let before = fs::read(&tablet.binding.path)?;
        assert_eq!(scheduled::run_in(&root, &Stop::new(), false)?, !encrypted);
        assert!(!scheduled::run_in(&root, &Stop::new(), false)?);
        assert!(matches!(claim(&tablet)?.last_check(), Some((_, true))));
        if encrypted {
            check_spool(&tablet, &d.tablet, d.first)?;
            assert_eq!(fs::read(&tablet.binding.path)?, before);
        }
        assert_eq!(reopen(&tablet)?.0, changed);
        let lease = claim(&tablet)?;
        assert!(scheduled::registered_in(&root)?);
        lease.disable()?;
        assert!(lease.last_check().is_none());
        assert!(!scheduled::registered_in(&root)?);
    }
    Ok(())
}

#[test]
fn extended_mobile_session_accepts_incoming_edits_until_cancelled() -> Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let d = Devices::paired()?;
    let private = d.edit(d.first, "Private notebook revision");
    let writer = d.closed(a.path(), &d.desktop, &private, true)?;
    let reader = d.closed(b.path(), &d.tablet, &d.common, true)?;
    let root = b.path().join("state");
    let stop = Stop::new();
    thread::scope(|scope| -> Result<()> {
        let session = scope.spawn(|| scheduled::run_in(&root, &stop, true));
        let until = Instant::now() + Duration::from_secs(8);
        // Writer never listens. Any transfer must use the listener that
        // survives the initial outgoing pass on the mobile device.
        while !reader.dir.join(CHECK).exists() && !session.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        let result = writer.exchange(&Stop::new(), None);
        stop.cancel();
        session.join().expect("mobile worker panicked")?;
        result?;
        Ok(())
    })?;
    assert_eq!(reopen(&reader)?.0, private);
    Ok(())
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn restarting_the_supervisor_retains_the_grant_and_disable_releases_the_route() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("state");
    let mut d = Devices::paired()?;
    // No outbound contacts should race checking the listener lifetime.
    d.desktop.revoke(d.tablet.id())?;
    let job = d.closed(temp.path(), &d.desktop, &d.common, true)?;
    let probe = || Listener::start(&mut d.desktop.clone(), || {});
    let mut daemon = runtime::Supervisor::default();
    daemon.tick(&root)?;
    assert!(probe().is_err());
    drop(daemon);
    drop(probe()?);
    // A stopped sender may still be releasing its last short disk claim.
    // Wait for ownership the same way the editor does before restarting.
    drop(claim(&job)?);
    let mut restarted = runtime::Supervisor::default();
    restarted.tick(&root)?;
    assert!(probe().is_err());
    claim(&job)?.disable()?;
    restarted.tick(&root)?;
    drop(probe()?);
    Ok(())
}

#[test]
fn damaged_handoff_is_preserved_instead_of_overwriting_local_notes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let d = Devices::paired()?;
    let job = d.closed(tmp.path(), &d.desktop, &d.common, true)?;
    let lease = claim(&job)?;
    let (mut store, mut doc, mut last) = state(&job)?;
    let mut profile = d.desktop;
    let mut damaged = fs::read(job.dir.join(HEAD))?;
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(job.dir.join(HEAD), &damaged)?;
    assert!(
        lease
            .reclaim(&mut store, &mut profile, &mut doc, &mut last)
            .is_err()
    );
    assert_eq!(doc, d.common);
    let preserved = lease.preserve()?;
    assert_eq!(fs::read(preserved.join(HEAD))?, damaged);
    assert!(Job::read(&preserved).is_err());
    assert!(job.claim().is_err());
    assert_eq!(state(&job)?.1, d.common);
    Ok(())
}

#[test]
fn enabling_after_a_broken_registration_preserves_packets_and_keeps_ownership() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let d = Devices::paired()?;
    let job = d.closed(tmp.path(), &d.desktop, &d.common, true)?;
    let root = tmp.path().join("state");
    let original = fs::read(job.dir.join(HEAD))?;
    fs::write(job.dir.join(READY), b"broken")?;
    let (store, doc, _) = state(&job)?;
    let lease = Lease::enable_in(&root, &store, &d.desktop)?;
    assert!(claim_slot(&job.dir).is_err());
    let preserved = fs::read_dir(&root)?
        .filter_map(|entry| entry.ok())
        .find(|entry| entry.file_name().to_string_lossy().starts_with("paused-"))
        .context("The previous transfer should be preserved")?
        .path();
    assert_eq!(fs::read(preserved.join(HEAD))?, original);
    assert_eq!(fs::read(preserved.join(READY))?, b"broken");
    assert!(jobs(&root)?.is_empty());
    lease.handoff(&store, &d.desktop, &doc)?;
    assert!(claim_slot(&job.dir).is_err());
    drop(lease);
    assert!(job.claim().is_err());
    Job::read(&job.dir)?.claim()?;
    Ok(())
}
