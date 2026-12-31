use super::*;
use egui::{Event, Pos2, RawInput, Vec2, pos2};

#[test]
fn search_ranks_titles_and_parent_paths_and_preserves_move_rules() {
    let mut w = Workspace::default();
    let source = w.add_page("Move me", None);
    let child = w.add_page("Child", Some(source));
    let grandchild = w.add_page("Grandchild", Some(child));
    let trash = w.add_page("Trash", None);
    w.pages.get_mut(&trash).unwrap().trashed = true;
    let hidden = w.add_page("Hidden", Some(trash));
    let folder = w.add_page("Design", None);
    let first = w.add_page("Sketches", Some(folder));
    // Moving a sidebar item under a locked page doesn't write its body.
    w.pages.get_mut(&first).unwrap().locked = true;
    let mut db = Collection::new("Archive");
    let record = db.add_record(&mut w.pages, "Projects");
    w.collections.insert(db.id, db);
    let second = w.add_page("Sketches", Some(record));
    let pages = destinations(&w, source);
    for excluded in [source, child, grandchild, trash, hidden] {
        assert!(pages.iter().all(|d| d.id != excluded));
    }
    assert_eq!(
        pages.iter().find(|p| p.id == second).unwrap().path,
        "Archive / Projects"
    );
    let find = |query| {
        matches(&pages, query)
            .into_iter()
            .map(|i| pages[i].id)
            .collect::<Vec<_>>()
    };
    assert_eq!(find("SKETCHES"), [second, first]);
    assert_eq!(find("skteches"), [second, first]);
    assert_eq!(find("sketch design"), [first]);
    assert_eq!(find("archive sketches"), [second]);
    assert_eq!(find("projects")[0], record);
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        modifiers: Modifiers::NONE,
        physical_key: None,
        pressed: true,
        repeat: false,
    }
}

fn frame(
    app: &mut Notebook,
    ctx: &egui::Context,
    size: Vec2,
    events: Vec<Event>,
) -> BTreeMap<String, Rect> {
    let output = ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |_| app.move_page_dialog(ctx),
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
        .collect();
    output.drop_without_applying_deltas();
    controls
}

#[test]
fn keyboard_search_keeps_the_first_character_and_enter_uses_the_selected_page() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("workspace"), None, false)?;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.enable_accesskit();
    let size = vec2(1050., 720.);
    let folder = app.workspace.add_page("Folder", None);
    let source = app.workspace.add_page("Source", Some(folder));
    app.workspace.add_page("Recipe A", None);
    let chosen = app.workspace.add_page("Recipe B", None);
    app.collapsed.insert(chosen);
    app.move_page = Some(MovePage::open(&ctx, source));
    frame(&mut app, &ctx, size, vec![Event::Text("R".into())]);
    assert_eq!(app.move_page.as_ref().unwrap().query, "R");
    frame(
        &mut app,
        &ctx,
        size,
        vec![Event::Text("ecipe".into()), key(Key::ArrowDown)],
    );
    assert!(ctx.memory(|m| m.has_focus(id().with("query"))));
    frame(&mut app, &ctx, size, vec![key(Key::Enter)]);
    assert_eq!(app.workspace.parent(source), Some(chosen));
    assert!(!app.collapsed.contains(&chosen));
    assert!(app.move_page.is_none());

    app.move_page = Some(MovePage::open(&ctx, source));
    frame(
        &mut app,
        &ctx,
        size,
        vec![Event::Text("not-in-this-workspace".into()), key(Key::Enter)],
    );
    assert!(app.move_page.is_some());
    frame(&mut app, &ctx, size, vec![key(Key::Escape)]);
    assert!(app.move_page.is_none());
    assert_eq!(app.workspace.parent(source), Some(chosen));
    Ok(())
}

#[test]
fn phone_keeps_the_root_and_search_above_a_virtualized_list() -> Result<()> {
    for size in [vec2(320., 360.), vec2(680., 210.)] {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("workspace"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let folder = app.workspace.add_page("Folder", None);
        let source = app.workspace.add_page("Source", Some(folder));
        for i in 0..100 {
            app.workspace.add_page(format!("Item {i:03}"), None);
        }
        app.move_page = Some(MovePage::open(&ctx, source));
        frame(&mut app, &ctx, size, vec![]);
        let initial = frame(&mut app, &ctx, size, vec![]);
        let root = initial["Workspace root"];
        assert!(root.height() >= dialog::TOUCH_SIZE);
        assert!(initial["Search destinations"].bottom() <= root.top());
        assert!(Rect::from_min_size(Pos2::ZERO, size).contains_rect(root));
        assert!(initial.keys().filter(|k| k.starts_with("Item ")).count() < 12);
        frame(
            &mut app,
            &ctx,
            size,
            vec![key(Key::PageDown), key(Key::PageDown), key(Key::PageDown)],
        );
        let scrolled = frame(&mut app, &ctx, size, vec![]);
        assert!(app.move_page.as_ref().unwrap().offset > 0.);
        assert_eq!(scrolled["Workspace root"], root);
        for pressed in [true, false] {
            frame(
                &mut app,
                &ctx,
                size,
                vec![
                    Event::PointerMoved(root.center()),
                    Event::PointerButton {
                        pos: root.center(),
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(app.move_page.is_none());
        assert_eq!(app.workspace.parent(source), None);
    }
    Ok(())
}
