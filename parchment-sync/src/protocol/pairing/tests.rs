use super::*;

fn browser(name: &str) -> Result<Browser> {
    Browser::open(
        crate::discovery::device_address(None)?,
        name.to_owned(),
        None,
        || {},
    )
}

#[test]
fn invitation_requires_the_same_live_advertisement_in_both_directions() -> Result<()> {
    let caller = browser("Butter Roll")?;
    let mut target = browser("Honey Cake")?;
    let connect = caller.invite(target.local())?;
    let worker = thread::spawn(move || connect.send(&Stop::new()));
    target.pending = Some(target.queue.recv_timeout(Duration::from_secs(5))?);
    assert!(target.incoming(&[]).is_none());
    assert!(target.pending.is_some());
    let mut renamed = caller.local().clone();
    renamed.visitor.name = "Sugar Bun".to_owned();
    assert!(target.incoming(&[renamed]).is_none());
    assert!(target.pending.is_none());
    assert!(worker.join().unwrap().is_err());

    let mut connect = caller.invite(target.local())?;
    connect.peer.visitor.name = "Pretzel".into();
    let worker = thread::spawn(move || connect.send(&Stop::new()));
    target.pending = Some(target.queue.recv_timeout(Duration::from_secs(5))?);
    assert!(
        target
            .incoming(std::slice::from_ref(caller.local()))
            .is_none()
    );
    assert!(worker.join().unwrap().is_err());
    Ok(())
}

#[test]
fn expired_requests_and_requests_from_an_earlier_visit_cannot_be_accepted() -> Result<()> {
    let caller = browser("Butter Roll")?;
    for expired in [false, true] {
        let mut target = browser("Honey Cake")?;
        let connect = caller.invite(target.local())?;
        let worker = thread::spawn(move || connect.send(&Stop::new()));
        target.pending = Some(target.queue.recv_timeout(Duration::from_secs(5))?);
        let mut invitation = target
            .incoming(std::slice::from_ref(caller.local()))
            .unwrap();
        if expired {
            invitation.link.until = Instant::now();
            assert!(!invitation.live());
        } else {
            target = browser("Honey Cake")?;
        }
        assert!(invitation.accept(target, &Stop::new()).is_err());
        assert!(worker.join().unwrap().is_err());
    }
    Ok(())
}

#[test]
fn acceptance_must_be_signed_by_the_selected_device() -> Result<()> {
    let caller = browser("Butter Roll")?;
    let mut target = browser("Honey Cake")?;
    let connect = caller.invite(target.local())?;
    let worker = thread::spawn(move || connect.send(&Stop::new()));
    target.pending = Some(target.queue.recv_timeout(Duration::from_secs(5))?);
    let mut request = target
        .incoming(std::slice::from_ref(caller.local()))
        .unwrap();
    let signature = Token::new()?.sign(&proof(
        &request.link.channel,
        target.local(),
        caller.local(),
    )?)?;
    send(&mut request.link.channel, &Approval { signature })?;
    assert!(worker.join().unwrap().is_err());
    Ok(())
}

#[test]
fn approval_read_allows_the_full_five_minute_pairing_window() -> Result<()> {
    let caller = browser("Butter Roll")?;
    let mut target = browser("Honey Cake")?;
    let connect = caller.invite(target.local())?;
    let worker = thread::spawn(move || connect.send(&Stop::new()));
    target.pending = Some(target.queue.recv_timeout(Duration::from_secs(5))?);
    let invitation = target
        .incoming(std::slice::from_ref(caller.local()))
        .unwrap();
    let receiver = thread::spawn(move || invitation.accept(target, &Stop::new()));
    let accepted = worker.join().unwrap()?;
    let timeout = accepted.link.channel.socket()?.read_timeout()?.unwrap();
    drop(accepted);
    assert!(receiver.join().unwrap().is_err());
    assert_eq!(TIMEOUT, Duration::from_secs(300));
    assert!(timeout >= TIMEOUT - Duration::from_secs(10));
    Ok(())
}
