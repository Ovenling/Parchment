use super::*;

fn press(pos: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}
fn select(pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key: Key::A,
        physical_key: None,
        modifiers: Modifiers::COMMAND,
        pressed,
        repeat,
    }
}

fn native_frame(
    ctx: &egui::Context,
    editor: &mut Editor,
    page: &mut Page,
    events: Vec<Event>,
    button: Option<&str>,
) -> Vec<egui::Pos2> {
    let output = ctx.run_ui(
        egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(790., 860.))),
            ..Default::default()
        },
        |ui| {
            ui.set_width(740.);
            editor.show(ui, page, &[], false, |_, _| {});
        },
    );
    let mut inputs = vec![];
    for (_, node) in &output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
    {
        if let Some(name) = button {
            if node.label() == Some(name)
                && let Some(rect) = node.bounds()
            {
                inputs.push(egui::pos2(rect.x0 as f32 + 10., rect.y0 as f32 + 10.));
            }
            continue;
        }
        if matches!(
            node.role(),
            egui::accesskit::Role::TextInput | egui::accesskit::Role::MultilineTextInput
        ) && let Some(rect) = node.bounds()
            // The ordinary paragraph at the origin uses the page editor.
            && rect.y0 > 1.
            && rect.width() > 40.
            && rect.height() > 5.
        {
            inputs.push(egui::pos2(rect.x0 as f32 + 14., rect.y0 as f32 + 10.));
        }
    }
    output.drop_without_applying_deltas();
    inputs
}

#[test]
fn footnote_button_uses_the_caret_even_after_the_notes_section() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut page = Page::new("References");
    let mut editor = Editor::default();
    page.blocks[0].text = RichText::from_plain("First");
    footnotes::insert(&mut page, 0, 5, None);
    let mut later = Block::of(BlockKind::Bullet);
    later.text = RichText::from_plain("αβγδ");
    let id = later.id;
    page.blocks.push(later);
    editor.focus_block(id);
    editor.set_point(id, 2, false);
    native_frame(&ctx, &mut editor, &mut page, vec![], None);
    let add = native_frame(&ctx, &mut editor, &mut page, vec![], Some("Add footnote"))[0];
    for events in [
        vec![Event::PointerMoved(add), press(add, true)],
        vec![press(add, false)],
        vec![],
    ] {
        native_frame(&ctx, &mut editor, &mut page, events, None);
    }
    assert_eq!(page.blocks[0].text.plain(), "First¹");
    assert_eq!(page.blocks[2].text.plain(), "αβ²γδ");
    assert_eq!(footnotes::prepare(&mut page).anchors[1].1, id);
    assert_eq!(
        editor.selection().unwrap().focus,
        Point {
            block: id,
            offset: 3
        }
    );
}

#[test]
fn footnote_list_ignores_automatic_focus_until_the_user_places_the_caret() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut page = Page::new("References");
    let mut editor = Editor::default();
    page.blocks[0].text = RichText::from_plain("First");
    page.blocks.push(Block::of(BlockKind::Paragraph));
    let mut following = Block::of(BlockKind::Paragraph);
    following.text = RichText::from_plain("Next");
    page.blocks.push(following);
    editor.focus_block(page.blocks[1].id);
    native_frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("footnotes".into()),
            key(Key::Enter, Modifiers::NONE),
        ],
        None,
    );
    assert_eq!(page.blocks[1].kind, BlockKind::Widget(Kind::Footnotes));
    let section = page.blocks[1].id;
    let next = page.blocks[2].id;
    assert_eq!(editor.selection.unwrap().focus.block, next);
    assert!(editor.add_footnote(&mut page, Some(section)));
    assert_eq!(page.blocks[0].text.plain(), "First¹");
    assert_eq!(page.blocks[2].text.plain(), "Next");
    editor.set_point(next, 0, false);
    assert!(editor.add_footnote(&mut page, Some(section)));
    assert_eq!(page.blocks[2].text.plain(), "²Next");
}

#[test]
fn first_press_selects_the_active_widget_input_second_press_selects_the_entire_page() {
    for (kind, count) in [
        (Kind::Calculator, 1),
        (Kind::Ai, 1),
        (Kind::Equation, 1),
        (Kind::Qr, 1),
        (Kind::Countdown, 3),
        (Kind::QuickLog, 1),
        (Kind::Json, 1),
        (Kind::Synced, 2),
        (Kind::Query, 1),
        (Kind::Table, 9),
        (Kind::Action, 1),
        (Kind::Drawing, 1),
        (Kind::Diff, 2),
        (Kind::Footnotes, 1),
    ] {
        for field in 0..count {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::configure(&ctx);
            let mut editor = Editor::default();
            let mut page = Page::new("Body");
            page.blocks[0].text = RichText::from_plain("First block");
            page.blocks.push(Block::of(BlockKind::Widget(kind)));
            if kind == Kind::Footnotes {
                footnotes::insert(&mut page, 0, 1, None);
            }
            page.blocks.push(Block::of(BlockKind::Divider));
            let frame = |editor: &mut Editor, page: &mut Page, ev| {
                native_frame(&ctx, editor, page, ev, None)
            };
            frame(&mut editor, &mut page, vec![]);
            if kind == Kind::Drawing {
                let p = native_frame(&ctx, &mut editor, &mut page, vec![], Some("Text"))[0];
                frame(
                    &mut editor,
                    &mut page,
                    vec![Event::PointerMoved(p), press(p, true)],
                );
                frame(&mut editor, &mut page, vec![press(p, false)]);
            }
            let inputs = frame(&mut editor, &mut page, vec![]);
            assert_eq!(inputs.len(), count, "{kind:?} {inputs:?}");
            let pos = inputs[field];
            for events in [
                vec![Event::PointerMoved(pos), press(pos, true)],
                vec![press(pos, false)],
                vec![Event::Text("αβユ".into())],
                vec![],
                vec![select(true, false), select(true, true)],
                vec![],
            ] {
                frame(&mut editor, &mut page, events);
            }
            let focused = editor
                .native_field
                .unwrap_or_else(|| panic!("{kind:?} input {field} did not register"));
            let cursor = egui::TextEdit::load_state(&ctx, focused)
                .unwrap()
                .cursor
                .char_range()
                .unwrap();
            let range = cursor.as_sorted_char_range();
            assert_eq!(range.start.0..range.end.0, 0..3, "{kind:?} {field}");
            assert!(!editor.selection.is_some_and(|s| s.structural()));
            let saved = page.clone();
            frame(
                &mut editor,
                &mut page,
                vec![
                    select(false, false),
                    key(Key::ControlLeft, Modifiers::COMMAND),
                    select(true, false),
                    Event::Copy,
                ],
            );
            assert_eq!(
                editor.selection.unwrap().scope,
                SelectionScope::Page,
                "{kind:?} {field}"
            );
            assert_eq!(editor.clip.as_ref().unwrap().1, saved.blocks);
            assert_eq!(saved, page);
        }
    }
}

#[test]
fn nested_editor_selects_parent_document_not_just_current_panel() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Nested");
    let mut inner = Block::of(BlockKind::Paragraph);
    inner.text = RichText::from_plain("Inside");
    let id = inner.id;
    page.blocks.push(Block::in_layout(vec![inner]));
    editor.reveal_block(&mut page, id);
    for events in [
        vec![],
        vec![],
        vec![select(true, false)],
        vec![select(false, false), select(true, false)],
        vec![Event::Copy],
    ] {
        frame(&ctx, &mut editor, &mut page, events);
    }
    assert_eq!(editor.selection.unwrap().scope, SelectionScope::Page);
    assert_eq!(editor.clip.unwrap().1, page.blocks);
}

#[test]
fn heading_sections_can_be_folded_moved_and_revealed_without_reindenting() -> anyhow::Result<()> {
    use crate::model::{TextColor, Workspace};
    let mut w = Workspace::default();
    let id = w.add_page("Outline", None);
    let page = w.pages.get_mut(&id).unwrap();
    page.blocks = [
        BlockKind::Heading1,
        BlockKind::Paragraph,
        BlockKind::Heading2,
        BlockKind::Paragraph,
        BlockKind::Heading2,
        BlockKind::Heading1,
        BlockKind::Paragraph,
    ]
    .into_iter()
    .map(Block::of)
    .collect();
    page.blocks[0].background = Some(TextColor::Blue);
    page.blocks[2].background = Some(TextColor::Green);
    let mut editor = Editor::default();
    editor.toggle(page, 2);
    assert_eq!(
        edit::visible(&page.blocks).collect::<Vec<_>>(),
        [0, 1, 2, 4, 5, 6]
    );
    editor.toggle(page, 0);
    assert_eq!(edit::visible(&page.blocks).collect::<Vec<_>>(), [0, 5, 6]);
    assert_eq!(edit::subtree_end(&page.blocks, 0), 5);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("folds.sqlite3");
    crate::storage::Store::save_copy(&w, Some(id), &path, None)?;
    let (_, mut reopened, _) = crate::storage::Store::open(&path)?;
    assert_eq!(reopened, w);
    let page = reopened.pages.get_mut(&id).unwrap();
    let target = page.blocks[3].id;
    editor.reveal_block(page, target);
    assert_eq!(edit::visible(&page.blocks).count(), 7);
    assert!(page.blocks.iter().all(|b| b.depth == 0));
    assert_eq!(page.blocks[2].background, Some(TextColor::Green));
    Ok(())
}

#[test]
fn sweeping_the_margin_copies_and_deletes_only_selected_blocks() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Margin");
    for t in ["Before", "Start", "End", "After"] {
        let mut block = Block::of(BlockKind::Paragraph);
        block.text = RichText::from_plain(t);
        page.blocks.push(block);
    }
    page.blocks.insert(3, Block::of(BlockKind::Divider));
    let draw = |editor: &mut Editor, page: &mut Page, events| {
        let out = ctx.run_ui(
            egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(840., 650.))),
                ..Default::default()
            },
            |ui| {
                ui.horizontal_top(|ui| {
                    ui.add_space(96.);
                    ui.vertical(|ui| {
                        ui.set_width(594.);
                        editor.show(ui, page, &[], false, |_, _| {});
                    });
                });
            },
        );
        let mut labels = std::collections::BTreeMap::new();
        for shape in &out.shapes {
            if let egui::Shape::Text(t) = &shape.shape {
                labels.insert(t.galley.job.text.clone(), egui::pos2(70., t.pos.y + 8.));
            }
        }
        out.drop_without_applying_deltas();
        labels
    };
    let labels = draw(&mut editor, &mut page, vec![]);
    let start = labels["End"];
    let end = labels["Start"];
    for events in [
        vec![Event::PointerMoved(start), press(start, true)],
        vec![Event::PointerMoved(end)],
        vec![press(end, false)],
        vec![Event::Copy],
    ] {
        draw(&mut editor, &mut page, events);
    }
    assert_eq!(editor.clip.as_ref().unwrap().1, page.blocks[2..5]);
    draw(
        &mut editor,
        &mut page,
        vec![key(Key::Delete, Modifiers::NONE)],
    );
    assert_eq!(page.blocks.len(), 4);
    assert_eq!(page.blocks[1].text.plain(), "Before");
    assert_eq!(page.blocks[3].text.plain(), "After");
}

#[test]
fn dragging_up_from_below_the_page_anchors_at_the_last_block_without_appending() {
    for locked in [false, true] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let mut page = Page::new("From below");
        page.locked = locked;
        page.blocks[0].text = RichText::from_plain("Keep");
        let mut selected = Block::of(BlockKind::Paragraph);
        selected.text = RichText::from_plain("Selected");
        page.blocks.push(selected);
        page.blocks.push(Block::of(BlockKind::Divider));
        let original = page.clone();
        let output = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(360.);
            editor.show(ui, &mut page, &[], true, |_, _| {});
        });
        let to = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.job.text == "Selected" => {
                    Some(t.pos + vec2(14., 8.))
                }
                _ => None,
            })
            .unwrap();
        output.drop_without_applying_deltas();
        let from = egui::pos2(320., 380.);
        for events in [
            vec![Event::PointerMoved(from), press(from, true)],
            vec![Event::PointerMoved(to)],
            vec![press(to, false)],
            vec![Event::Copy],
        ] {
            frame(&ctx, &mut editor, &mut page, events);
        }
        assert_eq!(page, original);
        assert_eq!(editor.selection().unwrap().anchor.block, page.blocks[2].id);
        assert_eq!(editor.selection().unwrap().block_range(&page), Some(1..3));
        assert_eq!(editor.clip.as_ref().unwrap().1, page.blocks[1..]);
        frame(
            &ctx,
            &mut editor,
            &mut page,
            vec![key(Key::Delete, Modifiers::NONE)],
        );
        if locked {
            assert_eq!(page, original);
        } else {
            assert_eq!(page.blocks.len(), 2);
            assert_eq!(page.blocks[0], original.blocks[0]);
            assert!(page.blocks[1].text.is_empty());
        }
    }
}

#[test]
fn pointer_drag_selects_text_in_one_block_then_whole_blocks_across_rows() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Text drag");
    page.blocks[0].text = RichText::from_plain("First");
    let mut last = Block::of(BlockKind::Bullet);
    last.depth = 1;
    last.text = RichText::from_plain("Second");
    page.blocks.push(Block::of(BlockKind::Divider));
    page.blocks.push(last);
    let output = ctx.run_ui(Default::default(), |ui| {
        ui.set_width(360.);
        editor.show(ui, &mut page, &[], true, |_, _| {});
    });
    let caret = |label: &str, index| {
        output
            .shapes
            .iter()
            .find_map(|s| {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.job.text == label
                {
                    let pos = t.galley.pos_from_cursor(CCursor::new(index));
                    return Some(t.pos + pos.center().to_vec2());
                }
                None
            })
            .unwrap()
    };
    let start = caret("First", 2);
    let same = caret("First", 4);
    let end = caret("Second", 4);
    output.drop_without_applying_deltas();
    for events in [
        vec![Event::PointerMoved(start), press(start, true)],
        vec![Event::PointerMoved(same)],
        vec![press(same, false)],
        vec![Event::Copy],
    ] {
        frame(&ctx, &mut editor, &mut page, events);
    }
    assert_eq!(editor.clip.as_ref().unwrap().0, "rs");
    assert_eq!(editor.selection().unwrap().scope, SelectionScope::Text);
    let divider = egui::pos2(start.x, (start.y + end.y) / 2.);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![Event::PointerMoved(start), press(start, true)],
    );
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![Event::PointerMoved(divider)],
    );
    assert_eq!(editor.selection().unwrap().block_range(&page), Some(0..2));
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![Event::PointerMoved(end), press(end, false)],
    );
    assert_eq!(editor.selection().unwrap().block_range(&page), Some(0..3));
    assert_eq!(editor.copy_blocks(&page), page.blocks);
}
