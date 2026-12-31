use super::*;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
use std::collections::BTreeMap;

fn workspace(path: &Path, name: &str, credentials: Option<Credentials>) -> Result<()> {
    let mut workspace = Workspace::default();
    workspace.rename(name)?;
    let home = workspace.add_page("Home", None);
    Store::save_copy_with_key(path, &workspace, Some(home), None, credentials)?;
    workspace_catalog::remember(path, name, false)
}

#[test]
fn picker_on_phone_and_desktop_leaves_the_source_locked() -> Result<()> {
    for size in [vec2(320., 600.), vec2(1100., 740.)] {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("one.sqlite3");
        let other = dir.path().join("two.sqlite3");
        let private = dir.path().join("three.sqlite3");
        let locator = dir.path().join("active-workspace");
        workspace(
            &source,
            "Original",
            Some((security::Key::new([1; 32]), [2; 16])),
        )?;
        workspace(&other, "Travel", None)?;
        workspace(
            &private,
            "Secret",
            Some((security::Key::new([3; 32]), [4; 16])),
        )?;
        workspace_catalog::remember(&private, "Secret", true)?;
        workspace_paths::remember(Some(&locator), &source)?;
        let original = fs::read(&source)?;
        let Shell::Locked(mut screen) = Shell::open(&source, Some(locator.clone()), false, false)?
        else {
            panic!("Expected a locked workspace");
        };
        screen.prompt.input.push_str("partial password");
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let bounds = Rect::from_min_size(Pos2::ZERO, size);
        let frame = |screen: &mut Locked, events| {
            let mut opened = None;
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(bounds),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if opened.is_none() {
                        opened = screen.show(ui.ctx());
                    }
                },
            );
            let controls = output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let b = node.bounds()?;
                    Some((
                        node.label()?.to_owned(),
                        Rect::from_min_max(
                            pos2(b.x0 as f32, b.y0 as f32),
                            pos2(b.x1 as f32, b.y1 as f32),
                        ),
                    ))
                })
                .collect::<BTreeMap<_, _>>();
            output.drop_without_applying_deltas();
            (controls, opened)
        };
        let click = |screen: &mut Locked, name: &str| {
            for _ in 0..2 {
                assert!(frame(screen, vec![]).1.is_none());
            }
            let (items, opened) = frame(screen, vec![]);
            assert!(opened.is_none());
            for hidden in [
                "Original · Current workspace",
                "Secret",
                "Rename workspace",
                "New workspace",
                "Import workspace…",
            ] {
                assert!(!items.contains_key(hidden));
            }
            let rect = items[name];
            assert!(bounds.contains_rect(rect), "{name} {rect:?}");
            let pos = rect.center();
            let pointer = |pressed| {
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    },
                ]
            };
            assert!(frame(screen, pointer(true)).1.is_none());
            frame(screen, pointer(false)).1
        };

        assert!(click(&mut screen, "Switch workspace").is_none());
        assert!(screen.prompt.input.is_empty());
        assert!(click(&mut screen, "Locked workspace").is_none());
        assert!(click(&mut screen, "Cancel").is_none());
        assert!(click(&mut screen, "Close").is_none());
        assert!(screen.switcher.is_none());
        assert_eq!(fs::read_to_string(&locator)?, source.to_string_lossy());

        assert!(click(&mut screen, "Switch workspace").is_none());
        let app = click(&mut screen, "Travel").expect("open the unprotected destination");
        // The catalog stores a canonical path, including the Windows verbatim prefix.
        let canonical = other.canonicalize()?;
        assert_eq!(app.store.path(), canonical);
        assert_eq!(fs::read_to_string(&locator)?, canonical.to_string_lossy());
        assert_eq!(fs::read(&source)?, original);
        assert!(matches!(
            Shell::open(&source, None, false, false)?,
            Shell::Locked(_)
        ));
    }
    Ok(())
}

#[test]
fn switching_checks_the_destination_key_and_preserves_the_locator_on_failure() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("one.sqlite3");
    let other = dir.path().join("two.sqlite3");
    let locator = dir.path().join("active-workspace");
    let first = (security::Key::new([1; 32]), [2; 16]);
    let second = (security::Key::new([3; 32]), [4; 16]);
    workspace(&source, "First", Some(first.clone()))?;
    workspace_paths::remember(Some(&locator), &source)?;
    let Shell::Locked(screen) = Shell::open(&source, Some(locator.clone()), false, false)? else {
        panic!("Expected a locked workspace");
    };
    let ctx = egui::Context::default();
    assert!(screen.open_destination(&ctx, &other, None).is_err());
    assert!(!other.exists());
    workspace(&other, "Second", Some(second.clone()))?;
    assert!(screen.open_destination(&ctx, &other, Some(first)).is_err());
    assert_eq!(fs::read_to_string(&locator)?, source.to_string_lossy());
    let app = screen.open_destination(&ctx, &other, Some(second))?;
    assert_eq!(app.workspace.name(), "Second");
    assert_eq!(fs::read_to_string(&locator)?, other.to_string_lossy());
    Ok(())
}
