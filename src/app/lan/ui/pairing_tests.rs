use super::*;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2};

#[test]
fn password_is_optional_for_a_linked_copy_and_toggling_it_off_forgets_both_fields() -> Result<()> {
    for width in [360., 1100.] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let dir = tempfile::tempdir()?;
        let mut host = Notebook::open(&dir.path().join("host"), None, false)?;
        let mut guest = Notebook::open(&dir.path().join("guest"), None, false)?;
        test_pair::request(&ctx, &mut host, &mut guest)?;
        test_pair::approve(&ctx, &mut host, &mut guest)?;
        let mut lan = std::mem::take(&mut guest.lan);
        let frame = |lan: &mut Lan, events| {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 820.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    dialog::adaptive_form_style(ui);
                    ui.set_width((width - 32.).min(510.));
                    lan.join_sheet(ui, "Personal");
                },
            );
            let nodes = &output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes;
            let visible = |s: &str| {
                nodes.iter().any(|(_, node)| {
                    [node.label(), node.value()]
                        .into_iter()
                        .flatten()
                        .any(|text| text.contains(s))
                })
            };
            assert!(!visible("unencrypted") && !visible("without a password"));
            assert!(!visible("Anyone with the file"));
            if lan.import_review.is_some() {
                assert!(visible("Merge and sync"));
                assert!(visible("I want to share this content"));
                output.drop_without_applying_deltas();
                return None;
            }
            assert!(visible(if lan.merge {
                "Review merge"
            } else {
                "Create linked copy"
            }));
            let switch = nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == egui::Role::CheckBox
                        && node.label() == Some("Protect this copy with a password"))
                    .then(|| node.bounds())
                    .flatten()
                })
                .expect("local protection switch");
            assert!(switch.x1 <= width as f64 + 1.);
            let center = pos2(
                ((switch.x0 + switch.x1) / 2.) as f32,
                ((switch.y0 + switch.y1) / 2.) as f32,
            );
            assert_eq!(visible("Confirm password"), lan.set_password);
            output.drop_without_applying_deltas();
            Some(center)
        };
        let toggle = |lan: &mut Lan| {
            let pos = frame(lan, vec![]).unwrap();
            for pressed in [true, false] {
                frame(
                    lan,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        frame(&mut lan, vec![]);
        assert!(!lan.set_password && lan.validate_copy_password().is_ok());
        toggle(&mut lan);
        frame(&mut lan, vec![]);
        assert!(lan.set_password && lan.validate_copy_password().is_err());
        lan.password.push_str("private");
        assert!(lan.validate_copy_password().is_err());
        lan.confirm.push_str("private");
        assert!(lan.validate_copy_password().is_ok());
        toggle(&mut lan);
        assert!(!lan.set_password && lan.password.is_empty() && lan.confirm.is_empty());
        lan.protected = true;
        frame(&mut lan, vec![]);
        lan.merge = true;
        frame(&mut lan, vec![]);
        assert!(!lan.set_password && lan.validate_copy_password().is_ok());
        let mut source = Workspace::default();
        source.library.workspace_id = Some(crate::model::new_id());
        source.add_page("Test page", None);
        lan.review_import(&Arc::new(source))?;
        assert!(frame(&mut lan, vec![]).is_none());
    }
    Ok(())
}

#[test]
fn consent_buttons_are_clickable_on_phone_and_desktop_without_sharing_until_join() -> Result<()> {
    for width in [320., 515., 760.] {
        let dir = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let mut host = Notebook::open(&dir.path().join("host"), None, false)?;
        let mut guest = Notebook::open(&dir.path().join("guest"), None, false)?;
        host.workspace.rename("Project notes")?;
        host.mark_dirty();
        test_pair::visible(&mut host, "Golden Croissant")?;
        test_pair::visible(&mut guest, "Vanilla Biscuit")?;
        host.lan
            .nearby
            .push(guest.lan.browser.as_ref().unwrap().local().clone());
        guest
            .lan
            .nearby
            .push(host.lan.browser.as_ref().unwrap().local().clone());
        let frame = |app: &mut Notebook, events| {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 720.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    dialog::adaptive_form_style(ui);
                    ui.set_width(width - 16.);
                    app.lan_settings(ui);
                },
            );
            let mut controls = std::collections::BTreeMap::new();
            for (_, node) in &output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
            {
                let Some(text) = node.label().or_else(|| node.value()) else {
                    continue;
                };
                assert!(!text.contains("127.0.0.1") && !text.contains("35981"));
                if let Some(rect) = node.bounds() {
                    if node.role() == egui::Role::Button {
                        assert!(
                            rect.x0 >= -1. && rect.x1 <= f64::from(width) + 1.,
                            "{text} outside {width}: {rect:?}"
                        );
                    }
                    controls.insert(
                        text.to_owned(),
                        pos2(
                            ((rect.x0 + rect.x1) / 2.) as f32,
                            ((rect.y0 + rect.y1) / 2.) as f32,
                        ),
                    );
                }
            }
            output.drop_without_applying_deltas();
            controls
        };
        let click = |app: &mut Notebook, name: &str| {
            let controls = frame(app, vec![]);
            let pos = *controls
                .get(name)
                .unwrap_or_else(|| panic!("{name} missing from {controls:?}"));
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            pressed,
                            button: PointerButton::Primary,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let controls = frame(&mut host, vec![]);
        assert!(controls.contains_key("Nearby devices"));
        let share = controls["Share workspace with Vanilla Biscuit"];
        assert!((share.y - controls["Vanilla Biscuit"].y).abs() < 64.);
        click(&mut host, "Share workspace with Vanilla Biscuit");
        let outgoing = frame(&mut host, vec![]);
        assert!(outgoing.contains_key("From Golden Croissant (this device)"));
        assert!(outgoing.contains_key("To Vanilla Biscuit"));
        let end = Instant::now() + Duration::from_secs(5);
        while guest.lan.pairing.is_none() {
            guest.lan.poll_discovery(&ctx);
            ensure!(Instant::now() < end, "No invitation");
            std::thread::sleep(Duration::from_millis(5));
        }
        let incoming = frame(&mut guest, vec![]);
        assert!(incoming.contains_key("Decline"));
        assert!(incoming.contains_key("Receive a workspace?"));
        assert!(incoming.contains_key("From Golden Croissant"));
        assert!(incoming.contains_key("To Vanilla Biscuit (this device)"));
        assert!(!incoming.keys().any(|s| s.contains("Project notes")));
        click(&mut guest, "Accept");
        test_pair::wait(&ctx, &mut host)?;
        assert!(host.store.lan_settings()?.is_none());
        let confirm = frame(&mut host, vec![]);
        assert!(confirm.contains_key("From Golden Croissant (this device)"));
        assert!(confirm.contains_key("To Vanilla Biscuit"));
        click(&mut host, "Confirm");
        test_pair::wait(&ctx, &mut guest)?;
        let preview = frame(&mut guest, vec![]);
        assert!(preview.contains_key("From Golden Croissant"));
        assert!(preview.contains_key("To Vanilla Biscuit (this device)"));
        assert!(preview.contains_key("Project notes"), "{preview:?}");
        assert!(preview.contains_key("Keep separate") && preview.contains_key("Merge"));
        assert!(host.store.lan_settings()?.is_none());
        click(&mut guest, "Create linked copy");
        test_pair::transfer(&ctx, &mut host, &mut guest)?;
        assert_eq!(guest.workspace.name(), "Project notes");
        assert_eq!(host.lan.linked_device_count(), 1);
        assert_eq!(guest.lan.linked_device_count(), 1);
    }
    Ok(())
}

#[test]
fn repeated_names_cannot_be_selected_by_position() -> Result<()> {
    let ctx = egui::Context::default();
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("one"), None, false)?;
    test_pair::visible(&mut app, "Bun")?;
    let second = sync::pairing::Browser::open(nearby::address(None)?, "Cake".into(), None, || {})?;
    let third = sync::pairing::Browser::open(nearby::address(None)?, "CAKE".into(), None, || {})?;
    app.lan.nearby = vec![second.local().clone(), third.local().clone()];
    for id in [second.local().id(), third.local().id()] {
        assert!(app.lan_action(&ctx, Action::Invite(id)).is_err());
        assert!(app.lan.pairing.is_none());
    }
    Ok(())
}
