use super::*;
use crate::{
    database::{PropertyKind, Value},
    model::{Block, Link, Marks, RichText as Body},
};
use egui::{Event, Key, PointerButton, RawInput};

#[test]
fn nested_and_folded_content_keeps_marks_and_respects_the_search_scope() {
    let mut w = Workspace::default();
    let first = w.add_page("Cat notes", None);
    let second = w.add_page("Another cat", None);
    let mut child = Block::of(BlockKind::File);
    let target = child.id;
    let marks = Marks {
        bold: true,
        link: Some(Link::Page(second)),
        ..Default::default()
    };
    child.text = Body::with_marks("İ 🐾 CA", marks.clone());
    child.text.append(Body::from_plain("T cats cat"));
    let mut nested = Block::in_layout(vec![child]);
    nested.depth = 1;
    let mut url = Block::of(BlockKind::Bookmark);
    url.text = Body::from_plain("https://cat.test");
    w.pages.get_mut(&first).unwrap().blocks = vec![
        Block::of(BlockKind::Toggle { collapsed: true }),
        nested,
        url,
    ];
    let mut draft = Replace::new("cat".into());
    draft.whole = true;
    draft.replacement = "tiger".into();
    draft.restrict_to([first].into(), [target].into(), false, false);
    draft.refresh(&w);
    assert_eq!(
        draft.preview.selected(&draft.enabled, &draft.replacement),
        (2, 1)
    );
    let Row::Match(excerpt) = draft.preview.row(1) else {
        panic!("Missing match")
    };
    assert_eq!(excerpt.matched, "CAT");
    draft.enabled[2] = false;
    draft.confirm = true;
    assert_eq!(draft.apply(&mut w), Some((1, 1)));
    let page = &w.pages[&first];
    assert_eq!(page.title, "Cat notes");
    let field = &page.find_block(|b| b.id == target).unwrap().text;
    assert_eq!(field.plain(), "İ 🐾 tiger cats cat");
    assert_eq!(field.runs[0].marks, marks);
    assert_eq!(field.runs[0].text, "İ 🐾 tiger");
    assert!(page.blocks[0].kind.is_collapsed());
    assert_eq!(w.pages[&second].title, "Another cat");
    draft.scope = None;
    draft.titles = true;
    draft.case = true;
    draft.refresh(&w);
    assert_eq!(
        draft.preview.selected(&draft.enabled, &draft.replacement),
        (2, 2)
    );
}

#[test]
fn replacement_rechecks_locked_pages_trash_and_stale_ranges_atomically() {
    let mut w = Workspace::default();
    for i in 0..125 {
        w.add_page(format!("Ingredient {i}"), None);
    }
    let hidden = w.add_page("Ingredient", None);
    w.add_page("Ingredient child", Some(hidden));
    w.pages.get_mut(&hidden).unwrap().trashed = true;
    let locked = w.add_page("Ingredient locked", None);
    w.pages.get_mut(&locked).unwrap().locked = true;
    let mut draft = Replace::new("ingredient".into());
    draft.replacement = "Food".into();
    draft.refresh(&w);
    assert_eq!(
        draft.preview.selected(&draft.enabled, &draft.replacement),
        (125, 125)
    );
    assert_eq!(draft.apply(&mut w), None);
    let modified = w.add_page("Ingredient unreviewed", None);
    let after_edit = w.clone();
    draft.confirm = true;
    assert_eq!(draft.apply(&mut w), None);
    assert_eq!(w, after_edit);
    assert!(draft.stale && !draft.confirm);
    assert_eq!(
        draft.preview.selected(&draft.enabled, &draft.replacement),
        (0, 0)
    );
    draft.enabled.fill(true);
    draft.confirm = true;
    assert_eq!(draft.apply(&mut w), Some((126, 126)));
    assert_eq!(w.pages[&modified].title, "Food unreviewed");
    assert_eq!(w.pages[&hidden], after_edit.pages[&hidden]);
    assert_eq!(w.pages[&locked], after_edit.pages[&locked]);
}

#[test]
fn record_text_clear_leaves_urls_and_archived_properties_intact() -> Result<()> {
    let mut w = Workspace::default();
    let mut db = Collection::new("Inventory");
    let id = db.id;
    let memo = db.add_property("Note", PropertyKind::Text);
    let retired = db.add_property("Old note", PropertyKind::Text);
    let link = db.add_property("Site", PropertyKind::Url);
    db.properties
        .iter_mut()
        .find(|p| p.id == retired)
        .unwrap()
        .archived = true;
    let row = db.add_record(&mut w.pages, "cat food");
    let cells = db.records.get_mut(&row).unwrap();
    cells.insert(memo, Value::Text("cat".into()));
    cells.insert(retired, Value::Text("cat".into()));
    cells.insert(link, Value::Url("https://cat.test".into()));
    w.collections.insert(id, db);
    let mut draft = Replace::new("cat".into());
    draft.titles = false;
    draft.refresh(&w);
    draft.confirm = true;
    assert_eq!(draft.apply(&mut w), Some((1, 1)));
    let cells = &w.collections[&id].records[&row];
    assert_eq!(w.pages[&row].title, "cat food");
    assert!(!cells.contains_key(&memo));
    assert_eq!(cells[&retired], Value::Text("cat".into()));
    assert_eq!(cells[&link], Value::Url("https://cat.test".into()));
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("record.db");
    Store::save_copy(&w, None, &path, None)?;
    assert_eq!(Store::open(&path)?.1, w);
    Ok(())
}

#[test]
fn keyboard_open_preview_and_pointer_confirmation_make_one_undoable_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("pages"), None, false)?;
    let a = app.workspace.add_page("Apple", None);
    let b = app.workspace.add_page("Apple pie", None);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    app.preferences.apply(&ctx);
    ctx.enable_accesskit();
    let frame = |app: &mut Notebook, events, label: &str| {
        let input = RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(850., 620.),
            )),
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let out = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
        let pos = out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                if node.label() != Some(label) {
                    return None;
                }
                let b = node.bounds()?;
                Some(egui::pos2(
                    (b.x0 + b.x1) as f32 / 2.,
                    (b.y0 + b.y1) as f32 / 2.,
                ))
            });
        out.drop_without_applying_deltas();
        pos
    };
    let key = |key, modifiers, pressed| Event::Key {
        key,
        physical_key: None,
        modifiers,
        pressed,
        repeat: false,
    };
    frame(&mut app, vec![], "");
    frame(
        &mut app,
        vec![
            key(Key::H, Modifiers::COMMAND | Modifiers::SHIFT, true),
            Event::Text("Apple".into()),
        ],
        "",
    );
    assert_eq!(app.replace.as_ref().unwrap().query, "Apple");
    frame(&mut app, vec![key(Key::Enter, Modifiers::NONE, true)], "");
    frame(
        &mut app,
        vec![
            key(Key::Enter, Modifiers::NONE, false),
            Event::Text("Pear".into()),
        ],
        "",
    );
    assert_eq!(app.replace.as_ref().unwrap().replacement, "Pear");
    frame(&mut app, vec![key(Key::Enter, Modifiers::NONE, true)], "");
    assert_eq!(app.workspace.pages[&a].title, "Apple");
    let prior = app.undo.len();
    for name in ["Review changes", "Replace"] {
        frame(&mut app, vec![], "");
        let pos = frame(&mut app, vec![], name).unwrap_or_else(|| panic!("Missing {name}"));
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        button: PointerButton::Primary,
                        pos,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                "",
            );
        }
    }
    assert!(app.replace.is_none());
    assert_eq!(app.workspace.pages[&a].title, "Pear");
    assert_eq!(app.workspace.pages[&b].title, "Pear pie");
    assert_eq!(app.undo.len(), prior + 1);
    app.history(false);
    assert_eq!(app.workspace.pages[&a].title, "Apple");
    assert_eq!(app.workspace.pages[&b].title, "Apple pie");
    Ok(())
}

#[test]
fn filtered_search_replaces_all_matching_headings_beyond_the_preview_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("headings"), None, false)?;
    let root = app.workspace.add_page("Kitchen", None);
    let outside = app.workspace.add_page("Kitchen gallery", None);
    let total = crate::storage::SEARCH_LIMIT + 8;
    for i in 0..=total {
        let parent = if i == total { outside } else { root };
        let id = app.workspace.add_page("Rose", Some(parent));
        let p = app.workspace.pages.get_mut(&id).unwrap();
        let mut heading = Block::of(BlockKind::Heading2);
        heading.text = Body::from_plain("Rose");
        p.blocks[0].text = Body::from_plain("Rose");
        p.blocks.push(heading);
    }
    app.mark_dirty();
    assert!(app.flush());
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    app.preferences.apply(&ctx);
    app.start_search(&ctx);
    for events in [
        vec![Event::Text(r#"in:"Kitchen" type:heading Rose"#.into())],
        vec![Event::Key {
            key: Key::H,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
        }],
    ] {
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |_| app.search_dialog(&ctx),
        )
        .drop_without_applying_deltas();
    }
    assert!(app.search.is_none());
    let mut edit = app.replace.take().unwrap();
    assert_eq!(edit.query, "Rose");
    edit.replacement = "Lily".into();
    edit.refresh(&app.workspace);
    edit.confirm = true;
    assert_eq!(edit.apply(&mut app.workspace), Some((total, total)));
    for page in app.workspace.pages.values().filter(|p| p.parent.is_some()) {
        assert_eq!(page.title, "Rose");
        assert_eq!(page.blocks[0].text.plain(), "Rose");
        assert_eq!(
            page.blocks[1].text.plain(),
            if page.parent == Some(root) {
                "Lily"
            } else {
                "Rose"
            }
        );
    }
    Ok(())
}
