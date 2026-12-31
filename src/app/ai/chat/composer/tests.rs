use super::*;
use egui::{Pos2, RawInput};

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        modifiers: Modifiers::NONE,
        repeat: false,
    }
}

#[derive(Default)]
struct Test {
    ctx: egui::Context,
    w: Workspace,
    draft: String,
    mentions: Mentions,
}

impl Test {
    fn frame(&mut self, events: Vec<Event>) -> Vec<OutputCommand> {
        let mut send = false;
        let result = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(350., 640.))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.add_space(500.);
                let focus = !self.mentions.bound;
                send |= self
                    .mentions
                    .field(ui, &self.w, &mut self.draft, false, focus);
            },
        );
        assert!(!send, "selection submitted a message");
        let commands = result.platform_output.commands.clone();
        result.drop_without_applying_deltas();
        commands
    }

    fn start(&mut self) {
        theme::configure(&self.ctx);
        self.frame(vec![]);
        self.frame(vec![]);
    }
}

#[test]
fn mention_is_one_caret_stop_in_multilingual_text_and_backspace_deletes_it() {
    let mut app = Test::default();
    let id = app.w.add_page("Winter projects", None);
    app.start();
    app.frame(vec![Event::Text("Смотри @wp".into())]);
    app.frame(vec![key(Key::Enter)]);
    assert_eq!(app.draft.chars().count(), 8);
    assert_eq!(
        app.mentions.expand(&app.draft),
        format!("Смотри [Winter projects](parchment://page/{id})")
    );
    app.frame(vec![Event::Text("!".into())]);
    app.frame(vec![key(Key::ArrowLeft), key(Key::Backspace)]);
    assert_eq!(app.draft, "Смотри !");
    assert_eq!(selected(&app.ctx, &app.draft).start, "Смотри ".len());
}

#[test]
fn mentions_copy_paste_restore_links_and_delete_as_a_unit() {
    let mut app = Test::default();
    let id = app.w.add_page("A [private] note", None);
    app.start();
    app.frame(vec![Event::Text("@private".into())]);
    app.frame(vec![key(Key::Tab)]);
    assert_eq!(app.draft.chars().count(), 1);
    let mut select = key(Key::ArrowLeft);
    if let Event::Key { modifiers, .. } = &mut select {
        *modifiers = Modifiers::SHIFT;
    }
    let commands = app.frame(vec![select, Event::Cut]);
    assert!(app.draft.is_empty());
    let copied = commands
        .iter()
        .find_map(|c| {
            if let OutputCommand::CopyText(s) = c {
                Some(s.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(
        copied,
        format!("[A \\[private\\] note](parchment://page/{id})")
    );
    app.frame(vec![Event::Paste(copied.clone())]);
    assert_eq!(app.draft.chars().count(), 1);
    assert_eq!(app.mentions.expand(&app.draft), copied);
    app.frame(vec![key(Key::ArrowLeft), key(Key::Delete)]);
    assert!(app.draft.is_empty());
}

#[test]
fn database_card_and_plain_link_are_distinct_and_trashed_items_are_excluded() {
    let mut app = Test::default();
    let id = app.w.add_page("Suppliers", None);
    app.w.pages.get_mut(&id).unwrap().trashed = true;
    let db = Collection::new("Suppliers");
    let db_id = db.id;
    app.w.collections.insert(db.id, db);
    app.start();
    app.frame(vec![Event::Text("@sup".into())]);
    app.frame(vec![key(Key::ArrowRight)]);
    app.frame(vec![key(Key::Enter)]);
    assert_eq!(app.draft.chars().count(), 1);
    let card = app.mentions.expand(&app.draft);
    assert!(card.contains("\"kind\":\"database\""));
    assert!(card.contains(&db_id.to_string()));
    app.frame(vec![key(Key::Backspace)]);
    app.frame(vec![Event::Text("[[sup".into())]);
    app.frame(vec![key(Key::Enter)]);
    assert_eq!(
        app.mentions.expand(&app.draft),
        format!("[Suppliers](parchment://database/{db_id})")
    );
}

#[test]
fn filtered_card_replaces_only_one_mention_without_modifying_the_saved_view() {
    let mut app = Test::default();
    let db = Collection::new("Materials");
    let id = db.id;
    app.w.collections.insert(id, db.clone());
    app.start();
    app.frame(vec![Event::Text("Find @mat".into())]);
    app.frame(vec![key(Key::Enter)]);
    app.frame(vec![]);
    let field = app.ctx.read_response(field_id()).unwrap();
    let pos = field.rect.left_top() + vec2(60., 12.);
    for pressed in [true, false] {
        app.frame(vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    let mut editor = app
        .mentions
        .database
        .take()
        .expect("Clicking a database should open card options");
    editor.spec.filters.push(embeds::Rule {
        property: "Name".into(),
        op: "contains".into(),
        value: "ébène".into(),
    });
    let card = editor.card(&app.w).unwrap();
    assert_eq!(card.database_spec().unwrap(), editor.spec);
    let span = 5..app.draft.len();
    app.mentions.insert(&app.ctx, &mut app.draft, span, card);
    assert_eq!(app.draft.chars().count(), 6);
    assert!(app.mentions.expand(&app.draft).contains("ébène"));
    app.frame(vec![key(Key::Backspace)]);
    assert_eq!(app.draft, "Find ");
    assert_eq!(app.w.collections[&id], db);
}

#[test]
fn slash_queries_become_single_cards_with_original_text() {
    let mut app = Test::default();
    app.start();
    for kind in ["search", "gallery", "tasks"] {
        app.frame(vec![Event::Text(format!("/{kind} São Paulo"))]);
        app.frame(vec![key(Key::Enter)]);
        assert_eq!(app.draft.chars().count(), 1);
        let card = app.mentions.expand(&app.draft);
        assert!(card.contains("São Paulo") && card.contains(kind));
        app.frame(vec![key(Key::Backspace)]);
        assert!(app.draft.is_empty());
    }
}

#[test]
fn no_lookups_for_email_or_files_and_escape_keeps_the_text() {
    let mut app = Test::default();
    app.w.add_page("Note", None);
    app.start();
    app.frame(vec![Event::Text("me@example.com https://host/path".into())]);
    assert!(app.mentions.picker.is_none());
    app.frame(vec![Event::Text(" @no".into())]);
    assert!(app.mentions.picker.is_some());
    app.frame(vec![key(Key::Escape)]);
    assert!(app.mentions.picker.is_none());
    assert!(app.draft.ends_with(" @no"));
}

#[test]
fn a_wrapped_mention_keeps_its_width_and_editor_indices() {
    let mut app = Test::default();
    app.start();
    let chip = Chip::link(
        Id::new_v4(),
        "page",
        "A very long title with spaces that cannot fit on one line",
        Icon::FileText,
    );
    let c = app.mentions.token(chip, "");
    let text = format!("A word {c} then\n{c}…");
    app.ctx
        .run_ui(Default::default(), |ui| {
            let galley = layout::layout(ui, &text, &app.mentions.tokens, 132.);
            assert_eq!(galley.text(), text);
            let mut count = 0;
            for row in &galley.rows {
                for glyph in &row.glyphs {
                    if app.mentions.tokens.contains_key(&glyph.chr) {
                        assert!((90.0..=132.).contains(&glyph.advance_width), "{glyph:?}");
                        assert!(row.size.y <= 22.);
                        count += 1;
                    }
                }
            }
            assert_eq!(count, 2);
        })
        .drop_without_applying_deltas();
}
