//! Two real editors with independent stores. Supply only the results of a scan
//! here so unrelated tests cannot interfere with device selection on loopback.
use super::*;

pub(super) fn visible(app: &mut Notebook, name: &str) -> Result<()> {
    app.show_settings(SettingsTab::Sync);
    app.lan.name = name.to_owned();
    app.lan.browser = Some(pairing::Browser::open(
        nearby::address(app.lan.profile.as_ref())?,
        name.to_owned(),
        app.lan.profile.as_ref(),
        || {},
    )?);
    app.lan.next_scan = Some(Instant::now() + pairing::TIMEOUT);
    Ok(())
}

pub(super) fn request(
    ctx: &egui::Context,
    host: &mut Notebook,
    guest: &mut Notebook,
) -> Result<()> {
    visible(host, "Golden Croissant")?;
    visible(guest, "Vanilla Biscuit")?;
    let target = guest.lan.browser.as_ref().unwrap().local().clone();
    guest
        .lan
        .nearby
        .push(host.lan.browser.as_ref().unwrap().local().clone());
    host.lan.nearby.push(target.clone());
    host.lan_action(ctx, Action::Invite(target.id()))?;
    let end = Instant::now() + Duration::from_secs(5);
    while !matches!(guest.lan.step(), Some(Step::Incoming(_))) {
        guest.lan.poll_discovery(ctx);
        host.process_lan(ctx)?;
        ensure!(Instant::now() < end, "No incoming request");
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

pub(super) fn wait(ctx: &egui::Context, app: &mut Notebook) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(6);
    while app.lan.busy() {
        ensure!(Instant::now() < end, "Timed out waiting for approval");
        app.process_lan(ctx)?;
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

pub(super) fn approve(
    ctx: &egui::Context,
    host: &mut Notebook,
    guest: &mut Notebook,
) -> Result<()> {
    guest.lan_action(ctx, Action::Accept)?;
    wait(ctx, host)?;
    assert!(matches!(host.lan.step(), Some(Step::Confirm(_))));
    assert!(matches!(guest.lan.step(), Some(Step::Waiting)));
    assert!(host.store.lan_settings()?.is_none());
    host.lan_action(ctx, Action::Confirm)?;
    wait(ctx, guest)?;
    assert!(matches!(guest.lan.step(), Some(Step::Options(_))));
    assert!(host.store.lan_settings()?.is_none());
    Ok(())
}

pub(super) fn transfer(
    ctx: &egui::Context,
    host: &mut Notebook,
    guest: &mut Notebook,
) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(8);
    while host.lan.busy() || guest.lan.busy() {
        ensure!(Instant::now() < end, "Timed out transferring the workspace");
        if host.lan.busy() {
            host.process_lan(ctx)?;
        }
        if guest.lan.busy() {
            guest.process_lan(ctx)?;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

pub(super) fn finish(ctx: &egui::Context, host: &mut Notebook, guest: &mut Notebook) -> Result<()> {
    let original = guest.store.path().to_owned();
    guest.lan_action(ctx, Action::Join)?;
    transfer(ctx, host, guest)?;
    assert_ne!(guest.store.path(), original);
    assert!(host.lan.pairing.is_none() && guest.lan.pairing.is_none());
    assert_eq!(host.lan.linked_device_count(), 1);
    assert_eq!(guest.lan.linked_device_count(), 1);
    // The host resumes normally, but leave outgoing sync to the test.
    host.lan.maintain_listener(ctx, &mut host.store);
    if host.lan.listener.is_none() {
        host.lan.start(ctx, &mut host.store)?;
    }
    host.lan.auto = false;
    guest.lan.pause();
    Ok(())
}

pub(super) fn paired(ctx: &egui::Context, dir: &Path) -> Result<(Notebook, Notebook)> {
    let mut host = Notebook::open(&dir.join("phone.sqlite3"), None, false)?;
    let mut guest = Notebook::open(&dir.join("tablet.sqlite3"), None, false)?;
    request(ctx, &mut host, &mut guest)?;
    approve(ctx, &mut host, &mut guest)?;
    finish(ctx, &mut host, &mut guest)?;
    Ok((host, guest))
}

#[test]
fn declining_cancelling_expiring_or_locking_never_enrolls_a_peer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut a = Notebook::open(&dir.path().join("a"), None, false)?;
    let mut b = Notebook::open(&dir.path().join("b"), None, false)?;
    for case in ["decline", "cancel", "expired", "lock", "leave", "back"] {
        request(&ctx, &mut a, &mut b)?;
        match case {
            "decline" => {
                b.lan_action(&ctx, Action::Cancel)?;
                let end = Instant::now() + Duration::from_secs(5);
                while a.lan.busy() {
                    ensure!(Instant::now() < end, "Decline did not reach sender");
                    a.poll_lan(&ctx);
                    std::thread::sleep(Duration::from_millis(2));
                }
                assert_eq!(a.lan.pairing_notice, Some(pairing::Ended::Cancelled));
                assert!(a.lan.error.is_none());
            }
            "cancel" => {
                b.lan_action(&ctx, Action::Accept)?;
                wait(&ctx, &mut a)?;
                a.lan_action(&ctx, Action::Cancel)?;
                assert!(wait(&ctx, &mut b).is_err());
            }
            "expired" => {
                b.lan.pairing.as_mut().unwrap().until = Instant::now();
                assert!(b.process_lan(&ctx).is_err());
                assert!(wait(&ctx, &mut a).is_err());
            }
            "lock" => {
                b.lan.pause_for_lock();
                assert!(wait(&ctx, &mut a).is_err());
            }
            "leave" => {
                a.workspace_dialog = None;
                a.poll_lan(&ctx);
                assert!(b.process_lan(&ctx).is_err());
            }
            "back" => {
                approve(&ctx, &mut a, &mut b)?;
                b.lan.clear_join();
                assert!(wait(&ctx, &mut a).is_err());
            }
            _ => unreachable!(),
        }
        for app in [&a, &b] {
            assert!(
                app.lan.pairing.is_none() && app.lan.browser.is_none(),
                "{case}"
            );
            assert!(app.store.lan_settings()?.is_none(), "{case}");
            assert!(app.store.lan_base()?.is_empty(), "{case}");
        }
    }
    Ok(())
}

#[test]
fn discovers_unlinked_devices_automatically_and_hides_linked_peers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut a = Notebook::open(&dir.path().join("a"), None, false)?;
    let mut b = Notebook::open(&dir.path().join("b"), None, false)?;
    let scan = |a: &mut Notebook, b: &mut Notebook| -> Result<(Id, Id)> {
        for app in [&mut *a, &mut *b] {
            app.lan.poll_discovery(&ctx);
        }
        let end = Instant::now() + Duration::from_secs(6);
        for app in [&mut *a, &mut *b] {
            while app.lan.scan_results.is_some() {
                ensure!(Instant::now() < end, "Scan did not finish");
                app.lan.poll_discovery(&ctx);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.lan.scan_error.is_none());
        }
        let id = |app: &Notebook| app.lan.browser.as_ref().unwrap().local().id();
        Ok((id(a), id(b)))
    };
    // Both listeners must be ready before the first query.
    visible(&mut a, "Jam Scone")?;
    visible(&mut b, "Honey Bun")?;
    a.lan.next_scan = None;
    b.lan.next_scan = None;
    let (a_id, b_id) = scan(&mut a, &mut b)?;
    assert!(
        a.lan
            .nearby
            .iter()
            .any(|d| d.id() == b_id && d.name() == "Honey Bun")
    );
    assert!(!a.lan.nearby.iter().any(|d| d.id() == a_id));
    assert!(b.lan.nearby.iter().any(|d| d.id() == a_id));
    a.lan_action(&ctx, Action::Invite(b_id))?;
    let end = Instant::now() + Duration::from_secs(5);
    while b.lan.pairing.is_none() {
        b.lan.poll_discovery(&ctx);
        ensure!(Instant::now() < end, "No request");
        std::thread::sleep(Duration::from_millis(3));
    }
    approve(&ctx, &mut a, &mut b)?;
    finish(&ctx, &mut a, &mut b)?;
    assert_eq!(a.lan.profile.as_ref().unwrap().name(), "Jam Scone");
    assert_eq!(b.lan.profile.as_ref().unwrap().name(), "Honey Bun");
    let (a_id, b_id) = scan(&mut a, &mut b)?;
    assert!(!a.lan.nearby.iter().any(|d| d.id() == b_id));
    assert!(!b.lan.nearby.iter().any(|d| d.id() == a_id));
    Ok(())
}
