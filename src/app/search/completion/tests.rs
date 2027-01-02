use super::*;
use egui::{Event, Pos2, RawInput};

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        modifiers: Modifiers::NONE,
        pressed: true,
        repeat: false,
    }
}

fn frame(ctx: &egui::Context, app: &mut Notebook, events: Vec<Event>) {
    ctx.run_ui(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 435.))),
            ..Default::default()
        },
        |_| app.search_dialog(ctx),
    )
    .drop_without_applying_deltas();
}

fn press(ctx: &egui::Context, app: &mut Notebook, k: Key) {
    frame(ctx, app, vec![key(k)]);
    let mut release = key(k);
    if let Event::Key { pressed, .. } = &mut release {
        *pressed = false;
    }
    frame(ctx, app, vec![release]);
}

fn type_text(ctx: &egui::Context, app: &mut Notebook, text: &str) {
    frame(ctx, app, vec![Event::Text(text.into())]);
    frame(ctx, app, vec![]);
}

fn fixture() -> Result<(tempfile::TempDir, egui::Context, Notebook)> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("filters"), None, false)?;
    for title in ["Café notes", "Café recipes"] {
        let page = app.workspace.add_page(title, None);
        let block = &mut app.workspace.pages.get_mut(&page).unwrap().blocks[0];
        block.kind = BlockKind::Checklist { checked: false };
        block.text = crate::model::RichText::from_plain("Make tea");
    }
    app.mark_dirty();
    assert!(app.flush());
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    app.start_search(&ctx);
    frame(&ctx, &mut app, vec![]);
    Ok((dir, ctx, app))
}

#[test]
fn completing_and_combining_filters_keeps_the_field_focused_until_a_result_opens() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    type_text(&ctx, &mut app, "in: ca");
    let search = app.search.as_ref().unwrap();
    assert_eq!(search.completion.menu.as_ref().unwrap().items.len(), 2);
    press(&ctx, &mut app, Key::ArrowDown);
    let search = app.search.as_ref().unwrap();
    assert_eq!(search.completion.menu.as_ref().unwrap().selected, 1);
    assert_eq!(search.selected, 0);
    press(&ctx, &mut app, Key::Enter);
    assert_eq!(app.search.as_ref().unwrap().query, "in:\"Café recipes\" ");
    type_text(&ctx, &mut app, "type:ta");
    press(&ctx, &mut app, Key::Tab);
    type_text(&ctx, &mut app, "tea");
    let search = app.search.as_ref().unwrap();
    assert_eq!(search.query, "in:\"Café recipes\" type:task tea");
    assert_eq!(search.text, "tea");
    assert!(ctx.memory(|m| m.has_focus(entry())));
    let rows = search.results.as_ref().unwrap();
    assert_eq!(rows.len(), 1);
    let page = rows[0].hit.page;
    assert_eq!(app.workspace.item_name(page), "Café recipes");
    press(&ctx, &mut app, Key::Enter);
    assert!(app.search.is_none());
    assert_eq!(app.route(), Route::Page(page));
    Ok(())
}

#[test]
fn escape_dismisses_only_the_picker_and_backspace_removes_whole_chips() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    type_text(&ctx, &mut app, "tea in:");
    assert!(app.search.as_ref().unwrap().error.is_none());
    press(&ctx, &mut app, Key::Escape);
    let search = app.search.as_ref().unwrap();
    assert!(!search.completion.open());
    assert_eq!(search.query, "tea in:");
    type_text(&ctx, &mut app, "ca");
    press(&ctx, &mut app, Key::Tab);
    press(&ctx, &mut app, Key::Backspace);
    assert_eq!(app.search.as_ref().unwrap().query, "tea ");
    type_text(&ctx, &mut app, "is:open");
    press(&ctx, &mut app, Key::Tab);
    assert_eq!(app.search.as_ref().unwrap().query, "tea is:open ");
    press(&ctx, &mut app, Key::ArrowLeft);
    press(&ctx, &mut app, Key::ArrowLeft);
    let pos = TextEditState::load(&ctx, entry())
        .unwrap()
        .cursor
        .char_range()
        .unwrap();
    assert_eq!(pos.primary.index.0, 4);
    press(&ctx, &mut app, Key::Delete);
    assert_eq!(app.search.as_ref().unwrap().query, "tea ");
    press(&ctx, &mut app, Key::Escape);
    assert!(app.search.is_none());
    Ok(())
}

#[test]
fn changing_one_operator_in_the_middle_preserves_the_other_terms_and_filters() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    let initial = "🍓 type:task tea in:\"Café recipes\"";
    type_text(&ctx, &mut app, initial);
    let op = query::operators(initial).pop().unwrap();
    select(&ctx, entry(), initial, op.value_start..op.range.end);
    type_text(&ctx, &mut app, "ca");
    press(&ctx, &mut app, Key::Enter);
    let search = app.search.as_ref().unwrap();
    assert_eq!(search.query, "🍓 type:task tea in:\"Café notes\" ");
    let op = query::operators(&search.query).remove(0);
    select(&ctx, entry(), &search.query, op.value_start..op.range.end);
    type_text(&ctx, &mut app, "hea");
    press(&ctx, &mut app, Key::Enter);
    let search = app.search.as_ref().unwrap();
    assert_eq!(search.query, "🍓 type:heading tea in:\"Café notes\" ");
    assert_eq!(search.text, "🍓 tea");
    Ok(())
}

#[test]
fn narrowing_a_location_across_a_space_and_then_typing_more_words() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    type_text(&ctx, &mut app, "in:Café");
    type_text(&ctx, &mut app, " ");
    type_text(&ctx, &mut app, "r");
    let menu = app
        .search
        .as_ref()
        .unwrap()
        .completion
        .menu
        .as_ref()
        .unwrap();
    assert_eq!(menu.items.len(), 1);
    assert_eq!(
        menu.items.get(&app.workspace, 0).unwrap().label,
        "Café recipes"
    );
    press(&ctx, &mut app, Key::Tab);
    type_text(&ctx, &mut app, "tea");
    assert_eq!(
        app.search.as_ref().unwrap().query,
        "in:\"Café recipes\" tea"
    );
    assert!(!app.search.as_ref().unwrap().completion.open());
    Ok(())
}

#[test]
fn mouse_completion_and_editing_a_chip_do_not_open_a_result() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    ctx.enable_accesskit();
    let locate = |app: &mut Notebook, label: &str| {
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 435.))),
                ..Default::default()
            },
            |_| app.search_dialog(&ctx),
        );
        let point = out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                if !node.label()?.starts_with(label) {
                    return None;
                }
                let b = node.bounds()?;
                Some(egui::pos2(b.x0 as f32 + 18., ((b.y0 + b.y1) / 2.) as f32))
            });
        out.drop_without_applying_deltas();
        point.unwrap_or_else(|| panic!("No suggestion or field named {label}"))
    };
    let click = |app: &mut Notebook, pos: Pos2| {
        for pressed in [true, false] {
            frame(
                &ctx,
                app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        frame(&ctx, app, vec![]);
    };
    type_text(&ctx, &mut app, "in:Ca");
    let point = locate(&mut app, "Café recipes Page");
    click(&mut app, point);
    type_text(&ctx, &mut app, "tea");
    assert_eq!(
        app.search.as_ref().unwrap().query,
        "in:\"Café recipes\" tea"
    );
    let field = locate(&mut app, "Search pages, notes and properties");
    click(&mut app, field);
    let point = locate(&mut app, "Café notes Page");
    click(&mut app, point);
    assert_eq!(app.search.as_ref().unwrap().query, "in:\"Café notes\" tea");
    Ok(())
}

#[test]
fn completing_inside_a_group_keeps_the_close_and_the_next_clause() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    let initial = "(tea OR ) AND type:task";
    type_text(&ctx, &mut app, initial);
    let at = initial.find(')').unwrap();
    select(&ctx, entry(), initial, at..at);
    type_text(&ctx, &mut app, "in:\"ca");
    assert!(app.search.as_ref().unwrap().completion.open());
    press(&ctx, &mut app, Key::Tab);
    let search = app.search.as_ref().unwrap();
    assert_eq!(search.query, r#"(tea OR in:"Café notes") AND type:task"#);
    assert!(!search.completion.open());
    assert!(ctx.memory(|m| m.has_focus(entry())));
    query::Query::parse(&search.query)?;

    let start = search.query.find("in:").unwrap();
    let end = search.query.find(')').unwrap();
    select(&ctx, entry(), &search.query, start..end);
    type_text(&ctx, &mut app, "type:hea");
    press(&ctx, &mut app, Key::Enter);
    let search = app.search.as_ref().unwrap();
    assert_eq!(search.query, "(tea OR type:heading) AND type:task");
    query::Query::parse(&search.query)?;
    Ok(())
}

#[test]
fn touch_filter_prefix_opens_suggestions_without_swallowing_the_next_word() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    type_text(&ctx, &mut app, "tea");
    let search = app.search.as_mut().unwrap();
    select(&ctx, entry(), &search.query, 0..0);
    search
        .completion
        .insert_filter(&ctx, &app.workspace, &mut search.query, "type:");
    let menu = search.completion.menu.as_ref().unwrap();
    assert_eq!(menu.op.name, "type");
    assert_eq!(menu.items.get(&app.workspace, 0).unwrap().value, "page");
    frame(&ctx, &mut app, vec![]);
    press(&ctx, &mut app, Key::Enter);
    assert_eq!(app.search.as_ref().unwrap().query, "type:page tea");
    Ok(())
}

#[test]
fn toolbar_inserts_at_the_caret_and_wraps_selections_without_splitting_chips() -> Result<()> {
    let ctx = egui::Context::default();
    let mut raw = String::from("🍵 tea coffee");
    let at = raw.find("coffee").unwrap();
    select(&ctx, entry(), &raw, at..raw.len());
    insert(&ctx, &mut raw, "OR");
    assert_eq!(raw, "🍵 tea OR coffee");
    let at = raw.find("tea").unwrap();
    select(&ctx, entry(), &raw, at..raw.len());
    insert(&ctx, &mut raw, "()");
    assert_eq!(raw, "🍵 (tea OR coffee) ");
    let at = raw.find(')').unwrap();
    select(&ctx, entry(), &raw, at..at);
    insert(&ctx, &mut raw, r#"in:"Café (West)""#);
    assert_eq!(raw, r#"🍵 (tea OR coffee in:"Café (West)") "#);
    let at = raw.find("Café").unwrap();
    select(&ctx, entry(), &raw, at..at + "Café".len());
    insert(&ctx, &mut raw, "NOT");
    assert_eq!(raw, r#"🍵 (tea OR coffee NOT (in:"Café (West)")) "#);
    query::Query::parse(&raw)?;
    Ok(())
}

#[test]
fn pattern_insertion_escapes_delimiters_and_selects_the_placeholder() -> Result<()> {
    let ctx = egui::Context::default();
    let mut raw = String::from(r"tea AND a/b\/c");
    let at = raw.find("a/").unwrap();
    select(&ctx, entry(), &raw, at..raw.len());
    insert(&ctx, &mut raw, "/pattern/i");
    assert_eq!(raw, r"tea AND /a\/b\/c/i ");
    query::Query::parse(&raw)?;
    insert(&ctx, &mut raw, "/pattern/");
    let selection = TextEditState::load(&ctx, entry())
        .unwrap()
        .cursor
        .char_range()
        .unwrap();
    let start = byte_index(&raw, selection.secondary);
    let end = byte_index(&raw, selection.primary);
    assert_eq!(&raw[start..end], "pattern");
    assert!(ctx.memory(|m| m.has_focus(entry())));
    Ok(())
}

#[test]
fn replace_shortcut_stays_in_search_for_patterns_and_boolean_expressions() -> Result<()> {
    let (_dir, ctx, mut app) = fixture()?;
    let replace = |app: &mut Notebook| {
        for pressed in [true, false] {
            frame(
                &ctx,
                app,
                vec![Event::Key {
                    key: Key::H,
                    physical_key: None,
                    modifiers: Modifiers::COMMAND | Modifiers::SHIFT,
                    pressed,
                    repeat: false,
                }],
            );
        }
    };
    for raw in [
        "tea OR coffee",
        "(tea)",
        "NOT type:task",
        "/tea/i",
        r#"regex:"green tea""#,
    ] {
        app.search.as_mut().unwrap().set_query(&ctx, raw.into());
        frame(&ctx, &mut app, vec![]);
        let original = app.search.as_ref().unwrap().query.clone();
        replace(&mut app);
        assert!(app.replace.is_none());
        assert_eq!(app.search.as_ref().unwrap().query, original);
        assert!(ctx.memory(|m| m.has_focus(entry())));
    }
    app.search
        .as_mut()
        .unwrap()
        .set_query(&ctx, "tea type:task".into());
    frame(&ctx, &mut app, vec![]);
    replace(&mut app);
    assert!(app.replace.is_some());
    Ok(())
}
