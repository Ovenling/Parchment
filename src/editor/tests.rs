use super::*;
mod block_inputs;
mod touch;

#[test]
fn long_pages_defer_text_layout_and_release_distant_glyphs() {
    let mut page = Page::new("Large");
    page.blocks = (0..1000)
        .map(|i| {
            let mut b = Block::of(BlockKind::Paragraph);
            b.text = RichText::from_plain(format!("Row {i}"));
            b
        })
        .collect();
    let mut editor = Editor::default();
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let show = |editor: &mut Editor, page: &mut Page, offset| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(500., 330.))),
                ..Default::default()
            },
            |ui| {
                egui::ScrollArea::vertical()
                    .vertical_scroll_offset(offset)
                    .show(ui, |ui| {
                        editor.show(ui, page, &[], false, |_, _| {});
                    });
            },
        )
        .drop_without_applying_deltas();
    };
    show(&mut editor, &mut page, 0.);
    let first = page.blocks[0].id;
    let last = page.blocks.last().unwrap().id;
    assert!(editor.layouts.contains_key(&first));
    assert!(!editor.layouts.contains_key(&last));
    assert!(editor.layouts.len() < 40);
    show(&mut editor, &mut page, 1800.);
    show(&mut editor, &mut page, 1800.);
    assert!(!editor.layouts.contains_key(&first));
    assert!(editor.measurements.contains_key(&first));
    assert!(editor.layouts.len() < 40);
    page.blocks[0].text = RichText::from_plain("Changed offscreen");
    show(&mut editor, &mut page, 0.);
    assert_eq!(editor.layouts[&first].galley.job.text, "Changed offscreen");
    editor.focus_block(last);
    show(&mut editor, &mut page, 0.);
    assert!(editor.layouts.contains_key(&last));
}

fn filtered_commands(text: &str) -> Vec<usize> {
    commands_at(text, 0)
}

#[test]
fn slash_matches_initials_skipped_letters_typos_and_shortcuts_in_rank_order() {
    let names = |query| {
        filtered_commands(query)
            .into_iter()
            .map(|i| COMMANDS[i].0)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        filtered_commands("  "),
        (0..COMMANDS.len()).collect::<Vec<_>>()
    );
    for query in ["h3", " H 3 ", "hdg3"] {
        assert_eq!(names(query), ["Heading 3", "Toggle heading 3"], "{query}");
    }
    assert!(names("h4").is_empty());
    assert_eq!(names("th2"), ["Toggle heading 2"]);
    assert_eq!(names("heading 3")[..2], ["Heading 3", "Toggle heading 3"]);
    for (query, expected) in [
        ("chekclist", "Checklist"),
        ("code", "Code block"),
        ("toc", "Table of contents"),
        ("grid", "Simple table"),
        ("table", "Simple table"),
        ("tab", "Tabbed section"),
        ("tabs", "Tabbed section"),
        ("photo", "Image"),
        ("picture", "Image"),
        ("spredshet", "Simple table"),
        ("qrcode", "QR code"),
        ("ai", "AI instructions"),
        ("mind map", "Embed page"),
        ("mindmap", "Embed page"),
        ("map", "Embed page"),
        ("embed", "Embed page"),
        ("embed blocks", "Embed blocks"),
        ("database", "Database view"),
        ("record comparison", "Record comparison"),
        ("comparison", "Record comparison"),
        ("image comparison", "Image comparison"),
        ("pdf excerpt", "PDF excerpt"),
        ("pdf", "PDF viewer"),
        ("video", "Image gallery"),
    ] {
        assert_eq!(names(query).first(), Some(&expected), "{query}");
    }
    assert_eq!(names("tbs")[0], "Tabbed section");
    for (query, expected) in [("map", "Embed page"), ("database", "Database view")] {
        assert_eq!(
            COMMANDS[commands_at(query, MAX_LAYOUT_DEPTH)[0]].0,
            expected
        );
    }
    assert!(
        commands_at("tbs", MAX_LAYOUT_DEPTH)
            .iter()
            .all(|&i| COMMANDS[i].1 != Some(BlockKind::Widget(Kind::Tabs)))
    );
}

#[test]
fn callout_enter_nests_the_next_block_and_blank_enter_leaves_it() {
    let mut editor = Editor::default();
    let mut page = Page::new("Notes");
    page.blocks[0].kind = BlockKind::Callout {
        tone: CalloutTone::Tip,
    };
    editor.focus_block(page.blocks[0].id);
    editor.insert_text(&mut page, "Bake");
    editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
    assert_eq!(page.blocks[1].depth, 1);
    assert_eq!(page.blocks[1].kind, BlockKind::Paragraph);
    editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
    assert_eq!(page.blocks[1].depth, 0);
    assert_eq!(page.blocks[0].text.plain(), "Bake");
    for kind in [
        BlockKind::Checklist { checked: false },
        BlockKind::Bullet,
        BlockKind::Numbered,
    ] {
        page.blocks[1].kind = kind;
        page.blocks[1].depth = 1;
        editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
        assert_eq!(page.blocks[1].depth, 0);
        assert_eq!(page.blocks[1].kind, BlockKind::Paragraph);
    }
}

#[test]
fn inserting_ai_instructions_focuses_the_field_and_keeps_the_first_character() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Prompts");
    editor.focus_block(page.blocks[0].id);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("ai".into()),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![Event::Text("Example".into())],
    );
    assert_eq!(
        crate::widgets::ai_instructions(&page.blocks[0]),
        Some("Example")
    );
    assert!(editor.native_field.is_some());
    assert!(page.blocks[1].text.is_empty());
}

#[test]
fn ai_prompt_does_not_run_while_typing_and_runs_after_leaving_the_field() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    crate::app::ai::enable_for_test(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Notes");
    editor.focus_block(page.blocks[0].id);
    editor.command(&mut page, filtered_commands("ai")[0]);
    let block = page.blocks[0].id;
    frame(&ctx, &mut editor, &mut page, vec![]);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![Event::Text("Summarize".into())],
    );
    assert!(!crate::app::ai::busy(&ctx, block));
    assert!(editor.native_field.is_some());
    ctx.memory_mut(|m| m.surrender_focus(editor.native_field.unwrap()));
    frame(&ctx, &mut editor, &mut page, vec![]);
    assert!(crate::app::ai::busy(&ctx, block));
}

#[test]
fn a_paste_in_the_same_frame_as_slash_enter_goes_into_the_json_field() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Notes");
    let mut editor = Editor::default();
    editor.focus_block(page.blocks[0].id);
    let json = r#"{"price":22}"#;
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("json".into()),
            key(Key::Enter, Modifiers::NONE),
            Event::Paste(json.into()),
        ],
    );
    frame(&ctx, &mut editor, &mut page, vec![]);
    frame(&ctx, &mut editor, &mut page, vec![]);
    let Some(Widget::Json(state)) = page.blocks[0].widget.as_deref() else {
        panic!("Expected JSON inspector")
    };
    assert_eq!(state.source, json);
    assert!(page.blocks[1].text.is_empty());
}

#[test]
fn newly_inserted_text_widgets_accept_the_first_keystroke_in_their_input() {
    for kind in [Kind::Countdown, Kind::QuickLog, Kind::Json] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut page = Page::new("Notes");
        let mut editor = Editor::default();
        editor.focus_block(page.blocks[0].id);
        editor.command(&mut page, filtered_commands(kind.label())[0]);
        frame(&ctx, &mut editor, &mut page, vec![]);
        let field = editor
            .native_field
            .expect("inserted block should take focus");
        frame(&ctx, &mut editor, &mut page, vec![Event::Text("1".into())]);
        let cursor = egui::TextEdit::load_state(&ctx, field)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        assert_eq!(cursor.as_sorted_char_range().end.0, 1, "{kind:?}");
        assert!(page.blocks.last().unwrap().text.is_empty());
    }
}

#[test]
fn slash_keyboard_uses_the_same_ranked_results_as_the_menu() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Notes");
    let mut editor = Editor::default();
    editor.focus_block(page.blocks[0].id);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("h3".into()),
            key(Key::ArrowDown, Modifiers::NONE),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    assert_eq!(
        page.blocks[0].kind,
        BlockKind::ToggleHeading {
            level: HeadingLevel::Three,
            collapsed: false
        }
    );
    assert!(editor.slash.is_none());
}

#[test]
fn slash_menu_regrows_after_filtering_reopening_and_resizing() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let id = egui::Id::unique("slash-menu-test");
    let mut show = |query: Option<&str>, height, y| {
        editor.slash = query.map(|text| (text.to_owned(), 0));
        let caret = Rect::from_min_size(egui::pos2(80.0, y), vec2(1.0, 20.0));
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, height))),
                ..Default::default()
            },
            |ui| {
                editor.slash_popup(ui, caret, id);
            },
        )
        .drop_without_applying_deltas();
        ctx.memory(|m| m.area_rect(id.with("commands"))).unwrap()
    };

    let full = show(Some(""), 800.0, 90.0);
    assert!(full.height() > 300.0 && full.height() <= 376.0);
    assert_eq!(full.top(), 115.0);
    assert!(show(Some("h3"), 800.0, 90.0).height() < 150.0);
    assert_eq!(show(Some(""), 800.0, 90.0).height(), full.height());

    assert!(show(Some("zzzzzzzz"), 800.0, 700.0).height() < 100.0);
    show(None, 800.0, 700.0);
    let reopened = show(Some(""), 800.0, 700.0);
    assert_eq!(reopened.bottom(), 695.0);
    assert_eq!(reopened.height(), full.height());

    let short = show(Some(""), 300.0, 160.0);
    assert!(short.top() >= 0.0);
    assert_eq!(short.bottom(), 155.0);
    assert_eq!(show(Some(""), 800.0, 90.0).height(), full.height());
}

#[test]
fn deepest_panel_offers_only_blocks_it_can_edit() {
    let commands = commands_at("", MAX_LAYOUT_DEPTH);
    assert_eq!(commands.len(), COMMANDS.len() - 2);
    for name in ["Tabbed section", "Columns"] {
        assert!(commands_at(name, MAX_LAYOUT_DEPTH).is_empty());
        assert!(!commands_at(name, MAX_LAYOUT_DEPTH - 1).is_empty());
    }
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        modifiers,
        physical_key: None,
        pressed: true,
        repeat: false,
    }
}

fn frame(ctx: &egui::Context, editor: &mut Editor, page: &mut Page, events: Vec<Event>) {
    ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| {
            ui.set_width(360.0);
            editor.show(ui, page, &[], true, |_, _| {});
            assert!(
                ui.min_rect().width() <= 361.0,
                "Editor overflows: {:?}",
                ui.min_rect()
            );
        },
    )
    .drop_without_applying_deltas();
}

#[test]
fn selection_preserves_unicode_links_and_independent_colors_when_underlining() {
    use crate::model::TextColor;
    let mut page = Page::new("Draft");
    let id = page.blocks[0].id;
    page.blocks[0].text = RichText::from_plain("a🪶éz");
    let mut editor = Editor::default();
    editor.set_point(id, 1, false);
    editor.set_point(id, 3, true);
    let link = Link::Url("https://example.org/".into());
    editor.apply_marks(&mut page, |marks| {
        marks.link = Some(link.clone());
        marks.highlight = Some(TextColor::Blue);
        marks.color = Some(TextColor::Orange);
    });
    editor.apply_command(&mut page, crate::shortcuts::Action::Underline);
    let marks = editor.selected_marks(&page);
    assert!(marks.underline);
    assert_eq!(marks.color, Some(TextColor::Orange));
    assert_eq!(marks.highlight, Some(TextColor::Blue));
    assert_eq!(page.blocks[0].text.runs[1].text, "🪶é");
    editor.apply_command(&mut page, crate::shortcuts::Action::Underline);
    let text = &page.blocks[0].text;
    assert!(!text.marks_at(3).underline);
    assert_eq!(text.marks_at(3).link, Some(link));
    assert_eq!(text.marks_at(1), Marks::default());
    assert_eq!(text.marks_at(4), Marks::default());
}

#[test]
fn locked_editor_can_select_and_copy_but_ignores_edits_and_paste() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Read only");
    page.blocks[0].text = RichText::from_plain("Keep me");
    page.locked = true;
    let source = page.clone();
    editor.focus_block(page.blocks[0].id);
    frame(&ctx, &mut editor, &mut page, vec![]);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            key(Key::A, Modifiers::COMMAND),
            Event::Copy,
            key(Key::U, Modifiers::COMMAND),
            Event::Cut,
            Event::Paste("Test".into()),
            Event::Text("!".into()),
            key(Key::Backspace, Modifiers::NONE),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    assert_eq!(
        editor.clip.as_ref().map(|(text, _)| text.as_str()),
        Some("Keep me")
    );
    editor.insert_block(&mut page, BlockKind::Divider);
    assert_eq!(page, source);
}

#[test]
fn slash_cancels_cleanly_and_the_next_keystroke_goes_to_the_clicked_block() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Commands");
    editor.focus_block(page.blocks[0].id);
    frame(&ctx, &mut editor, &mut page, vec![Event::Text("/".into())]);
    assert!(editor.slash.is_some());
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("calc".into()),
            key(Key::Escape, Modifiers::NONE),
        ],
    );
    assert!(editor.slash.is_none());
    assert!(page.blocks[0].text.is_empty());
    frame(&ctx, &mut editor, &mut page, vec![Event::Text("/".into())]);
    frame(&ctx, &mut editor, &mut page, vec![]);
    let pos = egui::pos2(320.0, 405.0);
    for pressed in [true, false] {
        frame(
            &ctx,
            &mut editor,
            &mut page,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pos,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    frame(&ctx, &mut editor, &mut page, vec![Event::Text("X".into())]);
    assert!(editor.slash.is_none());
    assert_eq!(page.blocks[0].text.plain(), "X");
}

#[test]
fn nested_placement_and_footnote_copies_are_independent() -> anyhow::Result<()> {
    let mut workspace = crate::model::Workspace::default();
    let owner = workspace.add_page("Notebook", None);
    let child = workspace.add_page("Child", Some(owner));
    let page = workspace.pages.get_mut(&owner).unwrap();
    page.blocks[0].text = RichText::from_plain("A sentence.");
    footnotes::insert(page, 0, 11, None);
    page.blocks
        .push(Block::in_layout(vec![Block::of(BlockKind::ChildPage {
            page: child,
        })]));
    let tail = Block::of(BlockKind::Paragraph);
    let last = tail.id;
    page.blocks.push(tail);
    let mut editor = Editor::default();
    editor.select_page(page);
    let copied = editor.copy_blocks(page);
    let content = edit::clipboard_text(&copied);
    editor.clip = Some((content.clone(), copied));
    editor.focus_block(last);
    editor.paste(page, &content);
    assert_eq!(footnotes::prepare(page).anchors.len(), 2);
    assert!(
        page.find_block(|b| b.kind == BlockKind::PageLink { page: Some(child) })
            .is_some()
    );
    page.blocks[0].text = RichText::from_plain("No reference");
    assert_eq!(footnotes::prepare(page).anchors.len(), 1);
    workspace.validate()
}

#[test]
fn pasted_video_links_use_the_standard_bookmark_choices() {
    let url = "https://youtu.be/AbCd_EfG-h1?t=32";
    for (key_code, expected) in [
        (Key::ArrowDown, BlockKind::Bookmark),
        (Key::ArrowUp, BlockKind::Bookmark),
        (Key::Escape, BlockKind::Paragraph),
    ] {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let mut page = Page::new("");
        editor.focus_block(page.blocks[0].id);
        frame(&ctx, &mut editor, &mut page, vec![Event::Paste(url.into())]);
        assert_eq!(page.blocks[0].text.plain(), url);
        assert!(editor.paste_offer.is_some());
        let mut events = vec![key(key_code, Modifiers::NONE)];
        if key_code != Key::Escape {
            events.push(key(Key::Enter, Modifiers::NONE));
        }
        frame(&ctx, &mut editor, &mut page, events);
        frame(&ctx, &mut editor, &mut page, vec![]);
        assert_eq!(page.blocks[0].kind, expected);
        if key_code == Key::ArrowDown {
            assert!(page.blocks[0].widget.is_none());
            assert_eq!(page.blocks[1].kind, BlockKind::Paragraph);
        }
    }
}

#[test]
fn every_new_slash_block_renders_in_the_inspector_and_persists() -> anyhow::Result<()> {
    let mut workspace = crate::model::Workspace::default();
    let mut overflow = Vec::new();
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    for &kind in Kind::ALL {
        let id = workspace.add_page(kind.label(), None);
        let page = workspace.pages.get_mut(&id).unwrap();
        let mut editor = Editor::default();
        editor.focus_block(page.blocks[0].id);
        let cmd = filtered_commands(kind.label())[0];
        editor.command(page, cmd);
        assert_eq!(page.blocks[0].kind, BlockKind::Widget(kind));
        for width in [360.0, 220.0] {
            for _ in 0..2 {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(width, 740.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        editor.show(ui, page, &[], true, |_, _| {});
                        if ui.min_rect().width() > width + 1.0 {
                            overflow.push((kind, width, ui.min_rect().width()));
                        }
                    },
                )
                .drop_without_applying_deltas();
            }
        }
    }
    assert!(overflow.is_empty(), "Overflows: {overflow:?}");
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes");
    let (mut store, empty, _) = crate::storage::Store::open(&path)?;
    store.save(&empty, &workspace, None)?;
    drop(store);
    assert_eq!(crate::storage::Store::open(&path)?.1, workspace);
    Ok(())
}

#[test]
fn clicking_below_the_page_reuses_a_blank_tail_and_keeps_the_first_keystroke() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Click below");
    let mut editor = Editor::default();
    let pos = egui::pos2(330.0, 380.0);
    let click = |editor: &mut Editor, page: &mut Page| {
        frame(&ctx, editor, page, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                &ctx,
                editor,
                page,
                vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert_eq!(
            editor.selection().unwrap().focus,
            Point {
                block: page.blocks.last().unwrap().id,
                offset: 0,
            }
        );
    };
    click(&mut editor, &mut page);
    assert_eq!(page.blocks.len(), 1);
    frame(&ctx, &mut editor, &mut page, vec![Event::Text("A".into())]);
    assert_eq!(page.blocks[0].text.plain(), "A");
    click(&mut editor, &mut page);
    click(&mut editor, &mut page);
    assert_eq!(page.blocks.len(), 2);
    frame(&ctx, &mut editor, &mut page, vec![Event::Text("B".into())]);
    assert_eq!(page.blocks[1].text.plain(), "B");
    page.blocks.push(Block::of(BlockKind::Divider));
    click(&mut editor, &mut page);
    assert_eq!(page.blocks.len(), 4);
    assert_eq!(page.blocks[3].kind, BlockKind::Paragraph);
}

#[test]
fn select_all_round_trip_preserves_attachments_and_the_single_trailing_paragraph() {
    let mut page = Page::new("Documents");
    let mut file = Block::of(BlockKind::File);
    file.attachment = Some(Arc::new(crate::model::Attachment {
        name: "Notes.txt".into(),
        bytes: b"Notes".as_slice().into(),
    }));
    page.blocks.insert(0, file.clone());
    let mut editor = Editor::default();
    editor.focus_block(page.blocks[1].id);
    editor.key(&mut page, &[], Key::A, Modifiers::COMMAND);
    editor.key(&mut page, &[], Key::A, Modifiers::COMMAND);
    let parts = editor.copy_blocks(&page);
    let text = edit::clipboard_text(&parts);
    assert_eq!(text, "Notes.txt\n");
    editor.clip = Some((text.clone(), parts));
    editor.paste(&mut page, &text);
    assert_eq!(page.blocks.len(), 2);
    assert_eq!(page.blocks[0].attachment, file.attachment);
    assert_ne!(page.blocks[0].id, file.id);
    assert_eq!(editor.selection().unwrap().focus.block, page.blocks[1].id);
}

#[test]
fn select_all_starts_with_the_block_then_includes_the_whole_outline() {
    for kind in [
        BlockKind::Paragraph,
        BlockKind::Heading1,
        BlockKind::Heading2,
        BlockKind::Heading3,
        BlockKind::Bullet,
        BlockKind::Numbered,
        BlockKind::Checklist { checked: true },
        BlockKind::Callout {
            tone: CalloutTone::Note,
        },
        BlockKind::Toggle { collapsed: false },
        BlockKind::ToggleHeading {
            level: HeadingLevel::Two,
            collapsed: false,
        },
        BlockKind::Progress,
        BlockKind::Code {
            language: Language::Auto,
        },
        BlockKind::Quote,
    ] {
        for text in ["", "Hello 🌱\n世界"] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut editor = Editor::default();
            let mut page = Page::new("Title");
            page.blocks[0].kind = BlockKind::Divider;
            let mut current = Block::of(kind);
            current.text = RichText::from_plain(text);
            editor.focus_block(current.id);
            page.blocks.push(current);
            page.blocks
                .push(Block::of(BlockKind::Toggle { collapsed: true }));
            let mut hidden = Block::of(BlockKind::Paragraph);
            hidden.depth = 1;
            hidden.text = RichText::from_plain("Hidden");
            page.blocks.push(hidden);
            page.blocks.push(Block::of(BlockKind::TableOfContents));
            let select = key(Key::A, Modifiers::COMMAND);
            let mut held = select.clone();
            if let Event::Key { repeat, .. } = &mut held {
                *repeat = true;
            }
            frame(&ctx, &mut editor, &mut page, vec![select.clone(), held]);
            let selection = editor.selection().unwrap();
            assert_eq!(selection.scope, SelectionScope::Block);
            assert_eq!(
                bounds(&page, selection),
                Some(((1, 0), (1, text.chars().count())))
            );
            let mut release = select.clone();
            if let Event::Key { pressed, .. } = &mut release {
                *pressed = false;
            }
            frame(
                &ctx,
                &mut editor,
                &mut page,
                vec![release, select, Event::Copy],
            );
            assert_eq!(editor.clip.as_ref().unwrap().1, page.blocks);
            frame(
                &ctx,
                &mut editor,
                &mut page,
                vec![key(Key::Delete, Modifiers::NONE)],
            );
            assert_eq!(page.title, "Title");
            assert_eq!(page.blocks.len(), 1);
            assert_eq!(page.blocks[0].kind, BlockKind::Paragraph);
            assert!(page.blocks[0].text.is_empty());
        }
    }
}

#[test]
fn typing_after_one_select_all_replaces_only_the_current_block_and_resets_the_shortcut() {
    let mut editor = Editor::default();
    let mut page = Page::new("");
    page.blocks[0].text = RichText::from_plain("Before");
    page.blocks.push(Block::of(BlockKind::Heading1));
    editor.focus_block(page.blocks[1].id);
    editor.insert_text(&mut page, "Heading");
    for text in ["New", "Again"] {
        editor.key(&mut page, &[], Key::A, Modifiers::COMMAND);
        editor.insert_text(&mut page, text);
        assert_eq!(page.blocks[0].text.plain(), "Before");
        assert_eq!(page.blocks[1].kind, BlockKind::Heading1);
        assert_eq!(page.blocks[1].text.plain(), text);
    }
}

#[test]
fn slash_code_keeps_focus_and_uses_native_editing_with_highlighting() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Scratchpad");
    let code = page.blocks[0].id;
    editor.focus_block(code);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("code".into()),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    assert_eq!(
        page.blocks[0].kind,
        BlockKind::Code {
            language: Language::Auto
        }
    );
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("/ test".into()),
            key(Key::Enter, Modifiers::NONE),
        ],
    );
    assert_eq!(page.blocks[0].text.plain(), "// test\n");
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("fn main() {".into()),
            key(Key::Enter, Modifiers::NONE),
            Event::Paste("let n = 3;\r\n}".into()),
        ],
    );
    let source = "// test\nfn main() {\n    let n = 3;\n}";
    assert_eq!(page.blocks[0].text.plain(), source);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            key(Key::A, Modifiers::COMMAND),
            key(Key::B, Modifiers::COMMAND),
            Event::Copy,
        ],
    );
    assert_eq!(editor.clip.as_ref().unwrap().0, source);
    assert_eq!(page.blocks[0].text, RichText::from_plain(source));
    // The editable text is available before the background grammar finishes.
    assert_eq!(editor.layouts[&code].galley.job.text, source);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.layouts[&code].pending.is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "syntax worker timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        frame(&ctx, &mut editor, &mut page, vec![]);
    }
    let job = &editor.layouts[&code].galley.job;
    assert_eq!(job.text, source);
    assert!(job.sections.len() > 1);
    assert!(
        job.sections
            .iter()
            .all(|section| section.format.font_id.family == FontFamily::Monospace)
    );
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            key(Key::Enter, Modifiers::COMMAND),
            Event::Text("Notes".into()),
        ],
    );
    assert_eq!(page.blocks.len(), 2);
    assert_eq!(page.blocks[0].text.plain(), source);
    assert_eq!(page.blocks[1].kind, BlockKind::Paragraph);
    assert_eq!(page.blocks[1].text.plain(), "Notes");
}

#[test]
fn code_indentation_preserves_unicode_and_backward_selections() {
    let mut editor = Editor::default();
    let mut page = Page::new("Code");
    let id = page.blocks[0].id;
    editor.focus_block(id);
    editor.format(&mut page, Mark::Bold);
    editor.insert_text(&mut page, "αβ\nλ\n🌲");
    editor.command(&mut page, filtered_commands("code")[0]);
    assert_eq!(page.blocks[0].text, RichText::from_plain("αβ\nλ\n🌲"));
    editor.set_point(id, 5, false);
    editor.set_point(id, 1, true);
    let selection = editor.selection();
    editor.key(&mut page, &[], Key::Tab, Modifiers::NONE);
    assert_eq!(page.blocks[0].text.plain(), "    αβ\n    λ\n🌲");
    editor.key(&mut page, &[], Key::Tab, Modifiers::SHIFT);
    assert_eq!(page.blocks[0].text.plain(), "αβ\nλ\n🌲");
    assert_eq!(editor.selection(), selection);
    editor.set_point(id, 1, false);
    editor.key(&mut page, &[], Key::Tab, Modifiers::NONE);
    assert_eq!(page.blocks[0].text.plain(), "α   β\nλ\n🌲");
    editor.key(&mut page, &[], Key::A, Modifiers::COMMAND);
    editor.paste(&mut page, "first\nsecond\n");
    assert_eq!(page.blocks.len(), 1);
    assert_eq!(page.blocks[0].text, RichText::from_plain("first\nsecond\n"));
}

#[test]
fn nested_toggles_hide_children_from_navigation_copy_and_deletion() {
    let mut editor = Editor::default();
    let mut page = Page::new("Outline");
    editor.focus_block(page.blocks[0].id);
    for title in ["Outer", "Inner"] {
        editor.command(&mut page, filtered_commands("toggle")[0]);
        editor.insert_text(&mut page, title);
        editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
    }
    editor.insert_text(&mut page, "Hidden");
    assert_eq!(page.blocks[2].depth, 2);
    editor.exit_block(&mut page, 0);
    let last = page.blocks[3].id;
    editor.insert_text(&mut page, "End");
    editor.toggle(&mut page, 1);
    editor.toggle(&mut page, 0);
    let descendants = page.blocks[1..3].to_vec();
    assert_eq!(edit::visible(&page.blocks).collect::<Vec<_>>(), [0, 3]);
    editor.key(&mut page, &[], Key::ArrowRight, Modifiers::SHIFT);
    assert_eq!(editor.selection().unwrap().focus.block, last);
    assert_eq!(editor.copy_blocks(&page).len(), 2);
    editor.key(&mut page, &[], Key::Backspace, Modifiers::NONE);
    assert_eq!(page.blocks[1..3], descendants);
    editor.key(&mut page, &[], Key::Enter, Modifiers::COMMAND);
    assert_eq!(edit::visible(&page.blocks).collect::<Vec<_>>(), [0, 1, 3]);
    edit::expand_ancestors(&mut page, 2);
    assert_eq!(edit::visible(&page.blocks).count(), 4);
}

#[test]
fn selection_ending_in_a_folded_toggle_preserves_its_tail_and_children() {
    let mut page = Page::new("Outline");
    let mut editor = Editor::default();
    let first = page.blocks[0].id;
    editor.focus_block(first);
    editor.insert_text(&mut page, "Before");
    editor.split(&mut page);
    editor.command(&mut page, filtered_commands("toggle")[0]);
    editor.insert_text(&mut page, "Title");
    editor.split(&mut page);
    editor.insert_text(&mut page, "Hidden");
    editor.toggle(&mut page, 1);
    let original = page.blocks.clone();

    editor.set_point(first, 6, false);
    editor.key(&mut page, &[], Key::ArrowRight, Modifiers::SHIFT);
    editor.key(&mut page, &[], Key::Backspace, Modifiers::NONE);
    assert_eq!(page.blocks, original);

    editor.set_point(first, 6, false);
    editor.set_point(original[1].id, 2, true);
    editor.key(&mut page, &[], Key::Backspace, Modifiers::NONE);
    assert_eq!(page.blocks[1].text.plain(), "tle");
    assert_eq!(page.blocks[1].id, original[1].id);
    assert_eq!(page.blocks[2], original[2]);
    assert_eq!(edit::visible(&page.blocks).collect::<Vec<_>>(), [0, 1]);
}

#[test]
fn new_blocks_persist_and_live_contents_reveal_a_folded_heading() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("blocks.sqlite3");
    let (mut store, empty, _) = crate::storage::Store::open(&path)?;
    let mut workspace = empty.clone();
    let id = workspace.add_page("Reference", None);
    let page = workspace.pages.get_mut(&id).unwrap();
    page.blocks = [
        (0, BlockKind::TableOfContents, ""),
        (0, BlockKind::Toggle { collapsed: true }, "More"),
        (1, BlockKind::Heading2, "Details"),
        (
            1,
            BlockKind::Callout {
                tone: CalloutTone::Tip,
            },
            "Remember",
        ),
        (0, BlockKind::Bookmark, "https://example.org/docs"),
        (
            0,
            BlockKind::Code {
                language: Language::Rust,
            },
            "fn main() {}",
        ),
    ]
    .into_iter()
    .map(|(depth, kind, text)| {
        let mut b = Block::of(kind);
        b.depth = depth;
        b.text = RichText::from_plain(text);
        b
    })
    .collect();
    store.save(&empty, &workspace, Some(id))?;
    drop(store);
    let (mut store, mut reopened, _) = crate::storage::Store::open(&path)?;
    assert_eq!(workspace, reopened);
    let page = reopened.pages.get_mut(&id).unwrap();
    let heading = page.blocks[2].id;
    assert_eq!(blocks::outline(page), [(heading, 1, "Details".into())]);
    page.blocks[2].text = RichText::from_plain("New title");
    assert_eq!(blocks::outline(page)[0].2, "New title");
    page.blocks[2].text = RichText::from_plain("Details");
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    frame(&ctx, &mut editor, page, vec![]);
    assert!(!editor.layouts.contains_key(&heading));
    editor.reveal_block(page, heading);
    assert_eq!(editor.selection().unwrap().focus.block, heading);
    assert_eq!(page.blocks[1].kind, BlockKind::Toggle { collapsed: false });
    // A save in the search acceptance frame must already include the expansion.
    store.save(&workspace, &reopened, Some(id))?;
    drop(store);
    assert_eq!(crate::storage::Store::open(&path)?.1, reopened);
    frame(
        &ctx,
        &mut editor,
        reopened.pages.get_mut(&id).unwrap(),
        vec![],
    );
    assert!(editor.layouts.contains_key(&heading));
    Ok(())
}

#[test]
fn bookmarks_require_a_complete_web_address() {
    assert_eq!(
        blocks::bookmark_url("https://example.org/docs")
            .unwrap()
            .host_str(),
        Some("example.org")
    );
    for bad in [
        "file:///tmp/note",
        "http://",
        "https:///missing",
        "https://a b",
        "javascript:void(0)",
    ] {
        assert!(blocks::bookmark_url(bad).is_none());
    }
}

#[test]
fn multiline_quote_has_one_full_height_rail_and_enter_returns_to_prose() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Quotes");
    let mut editor = Editor::default();
    let id = page.blocks[0].id;
    editor.focus_block(id);
    editor.command(&mut page, filtered_commands("quote")[0]);
    editor.insert_text(&mut page, "First");
    editor.key(&mut page, &[], Key::Enter, Modifiers::SHIFT);
    editor.paste(&mut page, "Second\r\nThird");
    assert_eq!(page.blocks.len(), 1);
    assert_eq!(page.blocks[0].text.plain(), "First\nSecond\nThird");
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.set_width(360.0);
        editor.show(ui, &mut page, &[], false, |_, _| {});
    });
    let height = editor.layouts[&id].galley.size().y;
    assert!(height > 60.0);
    let rails: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(rect)
                if rect.fill == theme::palette().muted && rect.rect.width() == 3.0 =>
            {
                Some(rect.rect.height())
            }
            _ => None,
        })
        .collect();
    output.drop_without_applying_deltas();
    assert_eq!(rails.len(), 1);
    assert!((rails[0] - height).abs() <= 1.0);
    editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
    assert_eq!(page.blocks[0].kind, BlockKind::Quote);
    assert_eq!(page.blocks[1].kind, BlockKind::Paragraph);
}

#[test]
fn toggle_headings_are_nested_searchable_and_listed_in_the_outline() {
    let mut page = Page::new("Summary");
    let mut editor = Editor::default();
    for level in 1..=3 {
        let i = level - 1;
        editor.focus_block(page.blocks[i].id);
        let title = format!("Toggle heading {level}");
        editor.command(&mut page, filtered_commands(&title)[0]);
        editor.insert_text(&mut page, &title);
        editor.split(&mut page);
        assert_eq!(usize::from(page.blocks[level].depth), level);
    }
    editor.insert_text(&mut page, "Find me");
    let target = page.blocks[3].id;
    page.blocks.push(Block::of(BlockKind::TableOfContents));
    let outline = blocks::outline(&page);
    assert_eq!(outline.iter().map(|o| o.1).collect::<Vec<_>>(), [0, 1, 2]);
    editor.toggle(&mut page, 1);
    editor.toggle(&mut page, 0);
    assert_eq!(edit::visible(&page.blocks).collect::<Vec<_>>(), [0, 4]);
    editor.reveal_block(&mut page, target);
    assert_eq!(edit::visible(&page.blocks).count(), 5);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    frame(&ctx, &mut editor, &mut page, vec![]);
    for (id, _, _) in outline {
        assert_eq!(
            editor.layouts[&id].galley.job.sections[0]
                .format
                .font_id
                .family,
            FontFamily::Name("Bold".into())
        );
    }
}

#[test]
fn progress_counts_nested_checklists_and_tracks_outdented_tasks() {
    let mut editor = Editor::default();
    let mut page = Page::new("Milestones");
    editor.focus_block(page.blocks[0].id);
    editor.command(&mut page, filtered_commands("progress")[0]);
    editor.insert_text(&mut page, "First milestone");
    editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
    editor.insert_text(&mut page, "A");
    editor.key(&mut page, &[], Key::Enter, Modifiers::COMMAND);
    editor.add_task(&mut page, 0);
    editor.insert_text(&mut page, "B");
    editor.indent(&mut page, 2, true);
    assert_eq!(page.blocks[2].depth, 2);
    let progress = blocks::Progress::read(&page.blocks, 0);
    assert_eq!((progress.done, progress.total), (1, 2));
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    frame(&ctx, &mut editor, &mut page, vec![]);
    editor.indent(&mut page, 2, false);
    editor.indent(&mut page, 2, false);
    let progress = blocks::Progress::read(&page.blocks, 0);
    assert_eq!((progress.done, progress.total), (1, 1));
    editor.add_task(&mut page, 0);
    editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
    assert_eq!(page.blocks[2].kind, BlockKind::Paragraph);
    assert_eq!(page.blocks[2].depth, 0);
    assert_eq!(blocks::Progress::read(&page.blocks, 0).total, 1);
}

#[test]
fn page_reference_picker_searches_by_title_without_reparenting() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut workspace = crate::model::Workspace::default();
    let source = workspace.add_page("Index", None);
    let owner = workspace.add_page("Books", None);
    let target = workspace.add_page("Reference", Some(owner));
    let names = workspace
        .pages
        .values()
        .map(|p| PageLink {
            id: p.id,
            database: false,
            mind_map: false,
            title: p.title.clone(),
            icon: None,
            blocks: Default::default(),
            source: None,
        })
        .collect::<Vec<_>>();
    let page = workspace.pages.get_mut(&source).unwrap();
    editor.focus_block(page.blocks[0].id);
    editor.command(page, filtered_commands("link to page")[0]);
    for (n, events) in [
        vec![Event::Text("r".into())],
        vec![],
        vec![key(Key::Enter, Modifiers::NONE)],
        vec![],
    ]
    .into_iter()
    .enumerate()
    {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(360.0);
                editor.show(ui, page, &names, true, |_, _| {});
            },
        )
        .drop_without_applying_deltas();
        if n < 2 {
            assert!(egui::Popup::is_any_open(&ctx), "Missing popup on frame {n}");
            assert!(uses_local_undo(&ctx), "Picker lost focus on frame {n}");
        }
    }
    assert_eq!(
        page.blocks[0].kind,
        BlockKind::PageLink { page: Some(target) }
    );
    assert!(page.blocks[1].text.is_empty());
    assert_eq!(workspace.parent(target), Some(owner));
    workspace.validate().unwrap();
}

#[test]
fn slash_embed_searches_pages_and_maps_and_renders_only_visible_targets() {
    let mut page = Page::new("First");
    let mut editor = Editor::default();
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let target = crate::model::new_id();
    let other = crate::model::new_id();
    let note = crate::model::new_id();
    let names = [
        (page.id, "First", false, false),
        (note, "Agenda", false, false),
        (crate::model::new_id(), "Inspiration", true, false),
        (target, "Brainstorming", false, true),
        (other, "Architecture", false, true),
    ]
    .map(|(id, title, database, mind_map)| PageLink {
        id,
        database,
        mind_map,
        title: title.into(),
        icon: None,
        blocks: Default::default(),
        source: None,
    });
    let ids = |query| {
        embed_targets(&names, page.id, query, false)
            .into_iter()
            .map(|p| p.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(""), [other, target, note]);
    assert!(embed_targets(&names, page.id, "Inspiration", true)[0].database);
    assert_eq!(ids("Mind Map"), [other, target]);
    assert_eq!(ids("AGnDa"), [note]);
    editor.focus_block(page.blocks[0].id);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("map".into()),
            key(Key::Enter, Modifiers::NONE),
            Event::Text("Brnst".into()),
        ],
    );
    let mut render = |page: &mut Page, names: &[PageLink], events| {
        let mut previews = vec![];
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                previews.clear();
                ui.set_width(240.);
                editor.document(ui, page, names, true, &mut |ui, slot| {
                    if let Embedded::Page(id, _) = slot {
                        previews.push(id);
                        ui.label("Live preview");
                    }
                    None
                });
                assert!(ui.min_rect().width() <= 241.);
            },
        )
        .drop_without_applying_deltas();
        previews
    };
    render(&mut page, &names, vec![]);
    assert!(egui::Popup::is_any_open(&ctx));
    render(&mut page, &names, vec![]);
    render(&mut page, &names, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(
        page.blocks[0].kind,
        BlockKind::PageEmbed { page: Some(target) }
    );
    assert!(!editable(page.blocks[0].kind));
    assert!(page.blocks[1].text.is_empty());
    assert_eq!(render(&mut page, &names, vec![]), [target]);
    assert!(render(&mut page, &[], vec![]).is_empty());
    page.locked = true;
    assert_eq!(render(&mut page, &names, vec![]), [target]);
    page.blocks[0].kind = BlockKind::PageEmbed { page: Some(note) };
    assert_eq!(render(&mut page, &names, vec![]), [note]);
    page.blocks[0].kind = BlockKind::PageEmbed {
        page: Some(page.id),
    };
    assert!(render(&mut page, &names, vec![]).is_empty());
}

#[test]
fn reveal_tracks_a_page_embed_in_an_inactive_nested_tab() {
    let mut page = Page::new("Notes");
    let source = crate::model::new_id();
    let selected = crate::model::new_id();
    let mut block = Block::of(BlockKind::PageEmbed { page: Some(source) });
    block.embedded_blocks = vec![selected];
    let target = block.id;
    page.blocks = vec![Block::in_layout(vec![block])];
    let mut editor = Editor::default();
    editor.reveal_block(&mut page, target);
    assert_eq!(editor.pending_block(), Some(target));
    editor.restore_selection(None);
    assert_eq!(editor.pending_block(), None);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let names = [PageLink {
        id: source,
        database: false,
        mind_map: false,
        title: "Source".into(),
        icon: None,
        blocks: Default::default(),
        source: None,
    }];
    let mut found = false;
    ctx.run_ui(egui::RawInput::default(), |ui| {
        editor.document(ui, &mut page, &names, false, &mut |_, slot| {
            if let Embedded::Page(id, ids) = slot {
                assert_eq!(id, source);
                assert_eq!(ids, [selected]);
                found = true;
            }
            None
        });
    })
    .drop_without_applying_deltas();
    assert!(found);
}

#[test]
fn language_search_prioritizes_exact_extensions_and_labels() {
    assert_eq!(picker::languages(""), Language::ALL);
    for (query, expected) in [
        ("ts", Language::TypeScript),
        ("js", Language::JavaScript),
        ("rust", Language::Rust),
        (".rs", Language::Rust),
        ("nixos", Language::Nix),
    ] {
        assert_eq!(picker::languages(query)[0], expected, "{query}");
    }
    assert!(picker::languages("no-such-language").is_empty());
}

#[test]
fn language_popup_keeps_first_key_and_enter_returns_to_code() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Example");
    let mut editor = Editor::default();
    editor.focus_block(page.blocks[0].id);
    editor.command(&mut page, filtered_commands("code")[0]);
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.set_width(360.0);
        editor.show(ui, &mut page, &[], true, |_, _| {});
    });
    let pos = output
        .shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(text) = &shape.shape
                && text.galley.job.text == "Auto"
            {
                Some(text.pos + text.galley.size() / 2.0)
            } else {
                None
            }
        })
        .unwrap();
    output.drop_without_applying_deltas();
    let button = |pressed| Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![Event::PointerMoved(pos), button(true)],
    );
    frame(&ctx, &mut editor, &mut page, vec![button(false)]);
    assert!(uses_local_undo(&ctx));
    for ch in ["j", "s"] {
        frame(&ctx, &mut editor, &mut page, vec![Event::Text(ch.into())]);
    }
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![key(Key::Enter, Modifiers::NONE)],
    );
    assert_eq!(
        page.blocks[0].kind,
        BlockKind::Code {
            language: Language::JavaScript
        }
    );
    assert!(!egui::Popup::is_any_open(&ctx));
    frame(&ctx, &mut editor, &mut page, vec![Event::Text("x".into())]);
    assert_eq!(page.blocks[0].text.plain(), "x");
}

#[test]
fn rich_bookmark_supports_keyboard_entry_and_editing_without_opening_the_link() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Clips");
    let start = page.blocks[0].id;
    let url = "https://example.org/a";
    let mut bookmark = Block::of(BlockKind::Bookmark);
    let id = bookmark.id;
    bookmark.text = RichText::from_plain(url);
    bookmark.bookmark = Some(Arc::new(crate::model::BookmarkMetadata {
        url: url.into(),
        title: Some("A saved preview".into()),
        description: Some("Details".into()),
        ..Default::default()
    }));
    page.blocks.push(bookmark);
    editor.focus_block(start);
    frame(&ctx, &mut editor, &mut page, vec![]);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![key(Key::ArrowDown, Modifiers::NONE)],
    );
    assert_eq!(editor.selection().unwrap().focus.block, id);
    frame(&ctx, &mut editor, &mut page, vec![]);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![key(Key::End, Modifiers::NONE), Event::Text("b".into())],
    );
    assert_eq!(
        editor.bookmark_draft.as_ref().unwrap().url,
        "https://example.org/ab"
    );
    assert_eq!(page.blocks[1].text.plain(), url);
    assert!(page.blocks[1].bookmark.is_some());
    assert!(uses_local_undo(&ctx));
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![key(Key::Escape, Modifiers::NONE)],
    );
    assert!(editor.bookmark_draft.is_none());
    assert_eq!(page.blocks[1].text.plain(), url);
    assert!(page.blocks[1].bookmark.is_some());

    editor.focus_block(id);
    frame(&ctx, &mut editor, &mut page, vec![]);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            key(Key::A, Modifiers::COMMAND),
            Event::Text("not a URL".into()),
        ],
    );
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![key(Key::Enter, Modifiers::NONE)],
    );
    assert!(editor.bookmark_draft.is_some());
    assert_eq!(page.blocks[1].text.plain(), url);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            key(Key::A, Modifiers::COMMAND),
            Event::Paste("https://example.org/new".into()),
        ],
    );
    assert_eq!(page.blocks[1].text.plain(), url);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![key(Key::Enter, Modifiers::NONE)],
    );
    assert_eq!(page.blocks[1].text.plain(), "https://example.org/new");
    assert!(editor.bookmark_draft.is_none());
    // The loader takes the previous preview after editor rendering.
    assert_eq!(page.blocks[1].bookmark.as_ref().unwrap().url, url);
    assert_eq!(page.blocks.len(), 2);
}

#[test]
fn paste_keeps_text_until_the_bookmark_option_is_explicitly_chosen() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let url = "https://example.org/read?q=leaf";
    for dismiss in [Some(Key::Escape), Some(Key::Enter), None] {
        let mut editor = Editor::default();
        let mut page = Page::new("Links");
        let id = page.blocks[0].id;
        editor.focus_block(id);
        frame(&ctx, &mut editor, &mut page, vec![Event::Paste(url.into())]);
        assert!(editor.paste_offer.is_some());
        assert_eq!(page.blocks[0].kind, BlockKind::Paragraph);
        assert_eq!(page.blocks[0].text.plain(), url);
        frame(&ctx, &mut editor, &mut page, vec![]);
        if let Some(dismiss) = dismiss {
            frame(
                &ctx,
                &mut editor,
                &mut page,
                vec![key(dismiss, Modifiers::NONE)],
            );
            assert_eq!(page.blocks[0].kind, BlockKind::Paragraph);
            assert_eq!(page.blocks.len(), 1);
        } else {
            frame(
                &ctx,
                &mut editor,
                &mut page,
                vec![key(Key::ArrowDown, Modifiers::NONE)],
            );
            frame(
                &ctx,
                &mut editor,
                &mut page,
                vec![key(Key::Enter, Modifiers::NONE)],
            );
            assert_eq!(page.blocks[0].kind, BlockKind::Bookmark);
            assert_eq!(page.blocks[0].id, id);
            assert_eq!(page.blocks[1].kind, BlockKind::Paragraph);
        }
        assert!(editor.paste_offer.is_none());
        assert_eq!(page.blocks[0].text.plain(), url);
    }
}

#[test]
fn mixed_urls_code_and_nonempty_blocks_keep_the_ordinary_paste_path() {
    let url = "https://example.org";
    for (kind, initial, text) in [
        (BlockKind::Paragraph, "See ", url),
        (BlockKind::Paragraph, "", "file:///path"),
        (BlockKind::Paragraph, "", "https://example.org and more"),
        (BlockKind::Paragraph, "", "https://example.org\nmore"),
        (
            BlockKind::Code {
                language: Language::Auto,
            },
            "",
            url,
        ),
        (BlockKind::Bookmark, "", url),
    ] {
        let mut editor = Editor::default();
        let mut page = Page::new("Examples");
        page.blocks[0].kind = kind;
        editor.focus_block(page.blocks[0].id);
        editor.insert_text(&mut page, initial);
        editor.paste_with_offer(&mut page, text);
        assert!(editor.paste_offer.is_none(), "{kind:?} {text}");
        assert_eq!(page.blocks[0].kind, kind);
        assert_eq!(
            page.blocks
                .iter()
                .map(|b| b.text.plain())
                .collect::<Vec<_>>()
                .join("\n"),
            format!("{initial}{text}")
        );
    }
}

#[test]
fn middle_paste_targets_the_pointer_and_outside_click_dismisses_without_loss() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Links");
    let mut pos = egui::Pos2::ZERO;
    ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.set_width(360.0);
        pos = ui.next_widget_position() + vec2(4.0, 7.0);
        editor.show(ui, &mut page, &[], true, |_, _| {});
    })
    .drop_without_applying_deltas();
    let url = "https://example.org/clip";
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![Event::MiddleClickPaste {
            pos,
            text: url.into(),
        }],
    );
    assert!(editor.paste_offer.is_some());
    let outside = egui::pos2(490.0, 360.0);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::PointerMoved(outside),
            Event::PointerButton {
                pos: outside,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ],
    );
    assert!(editor.paste_offer.is_none());
    assert_eq!(page.blocks[0].kind, BlockKind::Paragraph);
    assert_eq!(page.blocks[0].text.plain(), url);
}

#[test]
fn same_page_editors_have_independent_focus_and_each_keystroke_runs_once() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Shared");
    let block = page.blocks[0].id;
    let mut editors = [Editor::default(), Editor::default()];
    let mut render = |editors: &mut [Editor; 2], events: Vec<Event>| {
        let mut ids = Vec::new();
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ids.clear();
                ui.horizontal_top(|ui| {
                    for (pane, editor) in editors.iter_mut().enumerate() {
                        ui.push_id(pane, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(310.0);
                                ids.push(ui.make_persistent_id(("editor-body", page.id)));
                                editor.show(ui, &mut page, &[], false, |_, _| {});
                            });
                        });
                    }
                });
            },
        )
        .drop_without_applying_deltas();
        assert_ne!(ids[0], ids[1]);
        (ids, page.blocks[0].text.plain())
    };
    editors[0].focus_block(block);
    let (ids, _) = render(&mut editors, vec![]);
    assert_eq!(ctx.memory(|m| m.focused()), Some(ids[0]));
    assert_eq!(render(&mut editors, vec![Event::Text("x".into())]).1, "x");
    assert_eq!(editors[1].selection(), None);
    editors[1].focus_block(block);
    render(&mut editors, vec![]);
    assert_eq!(ctx.memory(|m| m.focused()), Some(ids[1]));
    assert_eq!(render(&mut editors, vec![Event::Text("y".into())]).1, "yx");
    editors[0].focus_block(block);
    editors[1].focus_block(block);
    assert_eq!(render(&mut editors, vec![Event::Text("z".into())]).1, "zyx");
}

#[test]
fn trashed_child_placement_disappears_without_a_placeholder_and_returns_on_restore() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut parent = Page::new("Parent");
    let child = crate::model::new_id();
    parent
        .blocks
        .insert(0, Block::of(BlockKind::ChildPage { page: child }));
    let names = [PageLink {
        id: child,
        database: false,
        mind_map: false,
        title: "Sketches".into(),
        icon: None,
        blocks: Default::default(),
        source: None,
    }];
    let mut render = |names: &[PageLink]| {
        let output = ctx.run_ui(Default::default(), |ui| {
            editor.show(ui, &mut parent, names, false, |_, _| {});
        });
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        labels
    };
    assert!(render(&names).iter().any(|s| s == "Sketches"));
    assert!(render(&[]).iter().all(|s| s != "Sketches" && s != "Page"));
    assert!(render(&names).iter().any(|s| s == "Sketches"));
}

#[test]
fn page_reference_child_and_inline_context_menus_open_their_own_target() {
    use egui::{PointerButton, Pos2};
    let ids = [crate::model::new_id(), crate::model::new_id()];
    let names = [
        PageLink {
            id: ids[0],
            database: false,
            mind_map: false,
            title: "Reference".into(),
            icon: None,
            blocks: Default::default(),
            source: None,
        },
        PageLink {
            id: ids[1],
            database: false,
            mind_map: false,
            title: "Child".into(),
            icon: None,
            blocks: Default::default(),
            source: None,
        },
    ];
    let mut source = Page::new("Index");
    source.blocks[0].kind = BlockKind::PageLink { page: Some(ids[0]) };
    source
        .blocks
        .push(Block::of(BlockKind::ChildPage { page: ids[1] }));
    let mut inline = Block::of(BlockKind::Paragraph);
    let linked = |name, page| {
        RichText::with_marks(
            name,
            Marks {
                link: Some(Link::Page(page)),
                ..Default::default()
            },
        )
    };
    inline.text = linked("First", ids[0]);
    inline.text.append(RichText::from_plain(" and "));
    inline.text.append(linked("Second", ids[1]));
    source.blocks.push(inline);
    let db = crate::model::new_id();
    let mut database = Block::of(BlockKind::Paragraph);
    database.text = RichText::with_marks(
        "Projects",
        Marks {
            link: Some(Link::Database(db)),
            ..Default::default()
        },
    );
    source.blocks.push(database);

    for (command_name, destination) in [
        ("Open in new tab", menu::PageOpen::NewTab),
        ("Open beside", menu::PageOpen::Beside),
    ] {
        for (label, expected) in [
            ("Reference", ids[0]),
            ("Child", ids[1]),
            ("First and Second", ids[1]),
            ("Projects", db),
        ] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut page = source.clone();
            let mut editor = Editor::default();
            let mut frame = |mut events: Vec<Event>, modifiers| {
                events.insert(0, Event::ModifiersChanged(modifiers));
                let mut action = None;
                let output = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(420.0);
                        if let Some(open) = editor.show(ui, &mut page, &names, false, |_, _| {}) {
                            action = Some(open);
                        }
                    },
                );
                let mut positions = HashMap::new();
                for shape in &output.shapes {
                    if let egui::Shape::Text(text) = &shape.shape {
                        positions.insert(
                            text.galley.job.text.clone(),
                            text.pos + text.galley.size() * 0.5,
                        );
                    }
                }
                output.drop_without_applying_deltas();
                (action, positions)
            };
            let mut target = frame(vec![], Modifiers::NONE).1[label];
            let is_inline = label.starts_with("First") || expected == db;
            if label.starts_with("First") {
                target.x += 28.0;
            }
            let button = |pos: Pos2, button, pressed, modifiers| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            };
            let secondary =
                |pressed| button(target, PointerButton::Secondary, pressed, Modifiers::NONE);
            frame(
                vec![Event::PointerMoved(target), secondary(true)],
                Modifiers::NONE,
            );
            assert!(frame(vec![secondary(false)], Modifiers::NONE).0.is_none());
            let command = frame(vec![], Modifiers::NONE).1[command_name];
            let primary =
                |pos, pressed, modifiers| button(pos, PointerButton::Primary, pressed, modifiers);
            frame(
                vec![
                    Event::PointerMoved(command),
                    primary(command, true, Modifiers::NONE),
                ],
                Modifiers::NONE,
            );
            let (action, _) = frame(
                vec![primary(command, false, Modifiers::NONE)],
                Modifiers::NONE,
            );
            let check = |action: Option<EditorAction>, dest| {
                if expected == db {
                    assert!(
                        matches!(action, Some(EditorAction::OpenDatabase(id, where_to)) if id == expected && where_to == dest)
                    );
                } else {
                    assert!(
                        matches!(action, Some(EditorAction::OpenPage(id, where_to)) if id == expected && where_to == dest)
                    );
                }
            };
            check(action, Some(destination));
            assert!(!egui::Popup::is_any_open(&ctx));
            let modifiers = if is_inline {
                Modifiers::COMMAND
            } else {
                Modifiers::NONE
            };
            frame(vec![], modifiers);
            frame(
                vec![
                    Event::PointerMoved(target),
                    primary(target, true, modifiers),
                ],
                modifiers,
            );
            let (action, _) = frame(vec![primary(target, false, modifiers)], modifiers);
            let normal = is_inline.then_some(menu::PageOpen::NewTab);
            check(action, normal);
            assert_eq!(page, source);
        }
    }
}

#[test]
fn inline_link_hit_test_uses_glyphs_across_lines_and_excludes_trailing_space() {
    let id = crate::model::new_id();
    let mut rich = RichText::from_plain("Other text\n");
    rich.append(RichText::with_marks(
        "Å",
        Marks {
            link: Some(Link::Page(id)),
            ..Default::default()
        },
    ));
    rich.append(RichText::with_marks(
        "web",
        Marks {
            link: Some(Link::Url("https://example.org".into())),
            ..Default::default()
        },
    ));
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.run_ui(Default::default(), |ui| {
        let (galley, _) = layout(ui, BlockKind::Paragraph, &rich, 300.0, false, None);
        let row = &galley.rows[1];
        let hit = |x| inline_link_at(&galley, &rich, vec2(row.pos.x + x, row.rect().center().y));
        assert_eq!(hit(row.glyphs[0].max_x() - 0.1), Some(Link::Page(id)));
        assert!(matches!(
            hit(row.glyphs[1].max_x() - 0.1),
            Some(Link::Url(_))
        ));
        assert_eq!(hit(row.size.x + 12.0), None);
    })
    .drop_without_applying_deltas();
}

#[test]
fn insert_link_searches_blocks_by_content_and_by_page() {
    let block = crate::model::new_id();
    let names = [PageLink {
        id: crate::model::new_id(),
        database: false,
        mind_map: false,
        title: "Bread".into(),
        icon: None,
        blocks: vec![(block, "Mix flour and water".into())].into(),
        source: None,
    }];
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.run_ui(Default::default(), |ui| {
        for q in ["flour", "BREAD"] {
            ui.push_id(q, |ui| {
                assert_eq!(
                    picker::block_link(ui, &names, q, true),
                    Some(("Mix flour and water".to_owned(), Some(Link::Block(block))))
                )
            });
        }
        assert!(picker::block_link(ui, &names, "Soup", true).is_none());
    })
    .drop_without_applying_deltas();
}

#[test]
fn gallery_in_a_tab_inside_a_column_claims_only_drops_on_its_own_card() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor::default();
    let mut page = Page::new("Photos");
    let gallery = Block::of(BlockKind::Widget(Kind::Gallery));
    let id = gallery.id;
    page.blocks = vec![Block::in_layout(vec![gallery])];
    let layout = page.blocks[0].id;
    editor.reveal_block(&mut page, id);
    let mut render = |pointer: Option<egui::Pos2>| {
        editor.file_drag = pointer.map(|pos| (Some(pos), vec!["sky.png".into()]));
        let mut center = None;
        let mut action = None;
        ctx.run_ui(Default::default(), |ui| {
            ui.set_width(800.);
            let result = editor.document(ui, &mut page, &[], false, &mut |ui, slot| {
                if let Embedded::Widget(block, ..) = slot
                    && block.id == id
                {
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 96.));
                    center = Some(rect.center());
                }
                None
            });
            if result.is_some() {
                action = result;
            }
        })
        .drop_without_applying_deltas();
        (center.unwrap(), action)
    };
    let (gallery, _) = render(None);
    assert!(matches!(
        render(Some(gallery)).1,
        Some(EditorAction::Attachment(Request::Drop(
            Placement::Widget(target, crate::widgets::FileSlot::Gallery), paths
        ))) if target == id && paths.len() == 1
    ));
    let other_column = egui::pos2(100., gallery.y);
    assert!(matches!(
        render(Some(other_column)).1,
        Some(EditorAction::Attachment(Request::Drop(
            Placement::Before(target) | Placement::After(target), _
        ))) if target == layout
    ));
}

#[test]
fn slash_embed_blocks_commits_only_checked_rows_and_hides_unavailable_sources() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut page = Page::new("Weekly notes");
    let mut editor = Editor::default();
    let first = crate::model::new_id();
    let second = crate::model::new_id();
    let third = crate::model::new_id();
    let target = crate::model::new_id();
    let names = [PageLink {
        id: target,
        database: false,
        mind_map: false,
        title: "Project plan".into(),
        icon: None,
        blocks: vec![
            (first, "First task".into()),
            (second, "Internal only".into()),
            (third, "Travel budget".into()),
        ]
        .into(),
        source: None,
    }];
    editor.focus_block(page.blocks[0].id);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            Event::Text("/".into()),
            Event::Text("embed blocks".into()),
            key(Key::Enter, Modifiers::NONE),
            Event::Text("project".into()),
        ],
    );
    let render = |editor: &mut Editor, page: &mut Page, names: &[PageLink], events| {
        let mut previews = vec![];
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                previews.clear();
                ui.set_width(240.);
                editor.document(ui, page, names, true, &mut |ui, slot| {
                    if let Embedded::Page(id, ids) = slot {
                        previews.push((id, ids.to_vec()));
                        ui.label("Preview");
                    }
                    None
                });
                assert!(ui.min_rect().width() <= 241.);
            },
        )
        .drop_without_applying_deltas();
        previews
    };
    let enter = || key(Key::Enter, Modifiers::NONE);
    render(&mut editor, &mut page, &names, vec![]);
    render(&mut editor, &mut page, &names, vec![]);
    assert!(render(&mut editor, &mut page, &names, vec![enter()]).is_empty());
    assert!(editor.embed_prompt.is_some());
    assert_eq!(page.blocks[0].kind, BlockKind::PageEmbed { page: None });
    render(&mut editor, &mut page, &names, vec![]);
    render(&mut editor, &mut page, &names, vec![enter()]);
    render(
        &mut editor,
        &mut page,
        &names,
        vec![Event::Text("travel".into())],
    );
    assert!(render(&mut editor, &mut page, &names, vec![enter()]).is_empty());
    render(
        &mut editor,
        &mut page,
        &names,
        vec![key(Key::Enter, Modifiers::COMMAND)],
    );
    assert_eq!(
        page.blocks[0].kind,
        BlockKind::PageEmbed { page: Some(target) }
    );
    assert_eq!(page.blocks[0].embedded_blocks, [first, third]);
    assert_eq!(
        render(&mut editor, &mut page, &names, vec![]),
        [(target, vec![first, third])]
    );
    assert!(render(&mut editor, &mut page, &[], vec![]).is_empty());
    let before = page.blocks[0].clone();
    editor.embed_prompt = Some(embed::Prompt::new(before.id, target, &[first]));
    render(&mut editor, &mut page, &names, vec![]);
    render(
        &mut editor,
        &mut page,
        &names,
        vec![key(Key::Escape, Modifiers::NONE)],
    );
    assert!(editor.embed_prompt.is_none());
    assert_eq!(page.blocks[0], before);
    page.locked = true;
    assert_eq!(
        render(&mut editor, &mut page, &names, vec![]),
        [(target, vec![first, third])]
    );
}

#[test]
fn copying_a_partial_embed_preserves_references_in_the_same_and_another_editor() {
    let source = crate::model::new_id();
    let mut embed = Block::of(BlockKind::PageEmbed { page: Some(source) });
    embed.embedded_blocks = vec![crate::model::new_id(), crate::model::new_id()];
    let parts = vec![embed.clone()];
    let url = edit::clipboard_text(&parts);
    assert_eq!(
        url,
        crate::markdown_io::embed_url(source, &embed.embedded_blocks)
    );
    for local in [true, false] {
        let mut editor = Editor::default();
        let mut target = Page::new("Receiver");
        editor.focus_block(target.blocks[0].id);
        if local {
            editor.clip = Some((url.clone(), parts.clone()));
        }
        editor.paste(&mut target, &url);
        let pasted = &target.blocks[0];
        assert_eq!(pasted.kind, embed.kind);
        assert_eq!(pasted.embedded_blocks, embed.embedded_blocks);
        assert_ne!(pasted.id, embed.id);
    }
}

#[test]
fn markdown_double_click_edits_same_block_and_can_cancel() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut editor = Editor {
        markdown_on_double_click: true,
        ..Default::default()
    };
    let mut page = Page::new("Source");
    let id = page.blocks[0].id;
    page.blocks[0].text = RichText::from_plain("sample");
    frame(&ctx, &mut editor, &mut page, vec![]);
    let pos = egui::pos2(44., 12.);
    for pressed in [true, false, true, false] {
        frame(
            &ctx,
            &mut editor,
            &mut page,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pos,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    assert!(editor.source.is_some(), "double click enters source mode");
    frame(&ctx, &mut editor, &mut page, vec![]);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![
            key(Key::A, Modifiers::COMMAND),
            Event::Text("**bold**".into()),
        ],
    );
    assert_eq!(page.blocks[0].text.plain(), "bold");
    assert!(page.blocks[0].text.runs[0].marks.bold);
    frame(
        &ctx,
        &mut editor,
        &mut page,
        vec![key(Key::Escape, Modifiers::NONE)],
    );
    assert!(editor.source.is_none());
    assert_eq!(page.blocks[0].text.plain(), "sample");
    assert_eq!(page.blocks[0].id, id);
}

#[test]
fn nested_callout_keeps_style_and_children_on_copy_then_drops_icon_on_conversion()
-> anyhow::Result<()> {
    use crate::model::{TextColor, Workspace};
    let mut w = Workspace::default();
    let owner = w.add_page("Notes", None);
    let page = w.pages.get_mut(&owner).unwrap();
    let mut header = Block::of(BlockKind::Callout {
        tone: CalloutTone::Tip,
    });
    header.callout_icon = Some("star#00aaff".into());
    header.background = Some(TextColor::Purple);
    let id = header.id;
    let mut child = Block::of(BlockKind::Widget(Kind::Table));
    child.depth = 1;
    page.blocks = vec![header, child, Block::of(BlockKind::Paragraph)];
    let copy = duplicate_block(page, id)?;
    assert_eq!(page.blocks.len(), 5);
    assert_eq!(page.blocks[2].callout_icon, page.blocks[0].callout_icon);
    assert_eq!(page.blocks[3].kind, BlockKind::Widget(Kind::Table));
    assert_ne!(page.blocks[3].id, page.blocks[1].id);
    let mut editor = Editor::default();
    editor.focus_block(copy);
    editor.command(page, filtered_commands("paragraph")[0]);
    assert!(page.blocks[2].callout_icon.is_none());
    w.validate()
}

#[test]
fn manual_progress_keeps_children_intact_and_enter_returns_to_regular_writing() {
    let mut page = Page::new("Meter");
    let mut editor = Editor::default();
    let mut goal = Block::of(BlockKind::Progress);
    goal.progress = Some(Box::new(
        parchment_core::widgets::progress::Source::Manual {
            value: 3.,
            target: 12.,
        },
    ));
    let mut child = Block::of(BlockKind::Checklist { checked: true });
    child.depth = 1;
    page.blocks = vec![goal, child.clone()];
    editor.focus_block(page.blocks[0].id);
    editor.key(&mut page, &[], Key::Enter, Modifiers::NONE);
    assert_eq!(page.blocks[1], child);
    assert_eq!(page.blocks[2].kind, BlockKind::Paragraph);
    assert_eq!(page.blocks[2].depth, 0);
}
