use super::*;
use egui::{Event, Pos2, RawInput, Rect, vec2};

fn editor_frame(app: &mut Notebook, ctx: &egui::Context, key: Option<char>) -> Result<()> {
    app.process_lan(ctx)?;
    let before = app.snapshot();
    let frame = ctx.cumulative_frame_nr();
    let time = ctx.input(|i| i.time);
    ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 620.))),
            time: Some(time + 1. / 60.),
            events: key
                .into_iter()
                .map(|c| Event::Text(c.to_string()))
                .collect(),
            ..Default::default()
        },
        |ui| {
            app.tab_bar(ui);
            app.panes(ui);
        },
    )
    .drop_without_applying_deltas();
    assert!(ctx.cumulative_frame_nr() > frame);
    assert!(ctx.input(|i| i.time) > time);
    if key.is_some() {
        app.record_edit(before, true);
    }
    Ok(())
}

#[test]
fn typing_survives_stale_preparation_and_merge_while_frames_advance() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let (mut phone, mut tablet) = test_pair::paired(&ctx, dir.path())?;
    let path = tablet.store.path().to_owned();
    let deadline = Instant::now() + Duration::from_secs(30);
    let page = tablet.recent_page.unwrap();
    let block = tablet.workspace.pages[&page].blocks[0].id;
    tablet.tabs.current_mut().editor.focus_block(block);
    editor_frame(&mut tablet, &ctx, None)?;
    let remote = phone.workspace.add_page("From phone", None);
    phone.mark_dirty();
    assert!(phone.flush());

    let text = |app: &Notebook| app.workspace.pages[&page].blocks[0].text.plain();
    let mut expected = String::new();
    tablet.lan.run(&ctx, &tablet.store, &tablet.saved)?;
    // Save during preparation and leave an unsaved edit during merge. Both
    // computations must retry, but the network exchange happens only once.
    for (step, keys) in ["Fast", "", "", " typing", ""].into_iter().enumerate() {
        // Gate delivery of the real worker result, never the UI thread. Even
        // a worker finishing immediately cannot race the input frames.
        let (release, held) = mpsc::channel();
        let job = tablet
            .lan
            .job
            .as_mut()
            .expect("expected a pending sync task");
        let worker = std::mem::replace(&mut job.rx, held);
        for key in keys.chars() {
            editor_frame(&mut tablet, &ctx, Some(key))?;
            expected.push(key);
            assert_eq!(text(&tablet), expected);
            assert!(tablet.lan.job.is_some());
        }
        if step == 0 {
            // The UI may enqueue the first typing burst while the worker
            // still owns its previous immutable journal snapshot.
            tablet.autosave(&ctx);
            assert!(tablet.complete_save(true));
            assert_eq!(Store::open(&path)?.1, tablet.workspace);
        }
        let outcome = loop {
            ensure!(Instant::now() < deadline, "Timed out on sync step {step}");
            phone.process_lan(&ctx)?;
            match worker.recv_timeout(Duration::from_millis(3)) {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(e) => return Err(e.into()),
            }
        };
        match (step, &outcome) {
            (0, Outcome::Prepared(staged)) => {
                assert_ne!(staged.revision(), tablet.store.lan_revision())
            }
            (1, Outcome::Prepared(staged)) => {
                assert_eq!(staged.revision(), tablet.store.lan_revision())
            }
            (2, Outcome::Updated(..)) => assert_eq!(text(&phone), "Fast"),
            (3, Outcome::Merged { .. }) => assert!(tablet.dirty.is_some()),
            (4, Outcome::Merged { staged, .. }) => {
                assert_eq!(staged.revision(), tablet.store.lan_revision())
            }
            _ => panic!("Unexpected sync outcome on step {step}"),
        }
        assert!(release.send(Ok(outcome)).is_ok());
        tablet.process_lan(&ctx)?;
        if step == 4 {
            // The merge is now visible but its journal acknowledgement has
            // not been processed. A keystroke arriving in that same frame
            // must survive publication and be sent in the next exchange.
            assert!(tablet.lan.committing());
            assert!(tablet.workspace.pages.contains_key(&remote));
            assert!(!tablet.saved.pages.contains_key(&remote));
            expected.push('!');
            tablet.workspace.pages.get_mut(&page).unwrap().blocks[0].text =
                crate::model::RichText::from_plain(expected.clone());
            tablet.mark_dirty();
            tablet.autosave(&ctx);
        }
        // A prepared round can be waiting for its journal write, and a
        // merge can be waiting for intervening edits to reach the writer.
        // Drive both editor queues without forcing a synchronous flush.
        while tablet.lan.committing() || tablet.lan.deferred.is_some() {
            ensure!(Instant::now() < deadline, "Timed out writing step {step}");
            phone.process_lan(&ctx)?;
            tablet.process_lan(&ctx)?;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(tablet.lan.review.is_none());
        assert_eq!(text(&tablet), expected);
    }
    assert!(tablet.lan.job.is_none());
    assert!(tablet.workspace.pages.contains_key(&remote));
    assert!(tablet.dirty.is_some());
    assert_eq!(Store::open(&path)?.1, *tablet.saved);
    assert!(tablet.flush());
    assert_eq!(Store::open(&path)?.1, tablet.workspace);

    tablet.lan.run(&ctx, &tablet.store, &tablet.saved)?;
    while tablet.lan.busy() {
        ensure!(
            Instant::now() < deadline,
            "Timed out forwarding latest typing"
        );
        phone.process_lan(&ctx)?;
        tablet.process_lan(&ctx)?;
        std::thread::sleep(Duration::from_millis(3));
    }
    assert_eq!(text(&phone), "Fast typing!");
    Ok(())
}
