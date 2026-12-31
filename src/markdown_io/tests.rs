use super::*;

fn roundtrip(page: Page) -> Result<Page> {
    let id = page.id;
    let mut workspace = Workspace::default();
    workspace.pages.insert(id, page);
    workspace.validate()?;
    let text = export(&workspace, id)?;
    import(&text, "fallback")
}

#[test]
fn exports_date_log_json_and_captioned_gallery_as_portable_markdown() -> Result<()> {
    use crate::widgets::{FileSlot, attach};
    let mut w = Workspace::default();
    let page = w.add_page("Reading", None);
    let mut due = Block::of(BlockKind::Widget(Kind::Countdown));
    let Some(Widget::Countdown(deadline)) = due.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    deadline.target = Some("2027-02-04T09:30:00+01:00".parse()?);
    deadline.title = "Return book".into();
    let mut journal = Block::of(BlockKind::Widget(Kind::QuickLog));
    let Some(Widget::QuickLog(log)) = journal.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    log.append("2027-01-30T11:01:02+01:00".parse()?, "Read *chapter*");
    let mut data = Block::of(BlockKind::Widget(Kind::Json));
    let Some(Widget::Json(json)) = data.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    let raw = r#"{"ticks":"```"}"#;
    json.source = raw.into();
    let mut photos = Block::of(BlockKind::Widget(Kind::Gallery));
    for name in ["First.png", "Last.png"] {
        attach(
            &mut photos,
            FileSlot::Gallery,
            Arc::new(Attachment {
                name: name.into(),
                bytes: include_bytes!("../../assets/lucide/copy.png")
                    .as_slice()
                    .into(),
            }),
        )?;
    }
    let Some(Widget::Gallery(g)) = photos.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    g.images[0].caption = "Book cover".into();
    w.pages.get_mut(&page).unwrap().blocks = vec![due, journal, data, photos];
    let text = export(&w, page)?;
    assert!(text.contains("Return book · 2027-02-04 09:30 +01:00"));
    assert!(text.contains(r"**2027-01-30 11:01:02 +01:00** · Read \*chapter\*"));
    assert!(text.contains(&format!("````json\n{raw}\n````")));
    let imported = import(&text, "Fallback")?;
    let images = imported
        .blocks
        .iter()
        .filter(|b| matches!(b.kind, BlockKind::Image { .. }))
        .collect::<Vec<_>>();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].text.plain(), "Book cover");
    assert_eq!(images[1].attachment.as_ref().unwrap().name, "Last.png");
    Ok(())
}

#[test]
fn qr_uses_the_composed_png_and_never_exports_its_design_files() -> Result<()> {
    use crate::widgets::{FileSlot, attach};
    let mut workspace = Workspace::default();
    let id = workspace.add_page("Codes", None);
    let mut block = Block::of(BlockKind::Widget(Kind::Qr));
    attach(
        &mut block,
        FileSlot::Image,
        Arc::new(Attachment {
            name: "private-cell.png".into(),
            bytes: include_bytes!("../../assets/lucide/copy.png")
                .as_slice()
                .into(),
        }),
    )?;
    attach(
        &mut block,
        FileSlot::SecondImage,
        Arc::new(Attachment {
            name: "private-logo.png".into(),
            bytes: crate::theme::WINDOW_ICON.into(),
        }),
    )?;
    let Some(Widget::Qr(code)) = block.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    code.value = "é".repeat(128);
    let expected = code.png(block.attachment.as_deref(), block.secondary.as_deref())?;
    let mut oversized = block.clone();
    let Some(Widget::Qr(code)) = oversized.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    code.value = format!("Oversized [value] {}", "example ".repeat(32));
    workspace.pages.get_mut(&id).unwrap().blocks = vec![block, oversized];
    let markdown = export(&workspace, id)?;
    assert_eq!(markdown.matches("data:image/png;base64,").count(), 1);
    assert!(!markdown.contains("private-"));
    assert!(markdown.contains(r"Oversized \[value\]"));
    let imported = import(&markdown, "Codes")?;
    let image = imported.blocks[0].attachment.as_deref().unwrap();
    assert_eq!(image.name, "qr-code.png");
    assert_eq!(&*image.bytes.load().unwrap(), expected.as_slice());
    Ok(())
}

#[test]
fn markdown_keeps_live_embeds_distinct_from_links_and_skips_trash() -> Result<()> {
    let mut w = Workspace::default();
    let page = w.add_page("Index", None);
    let mut map = Page::new_mind_map("Transit");
    let target = map.id;
    map.blocks[0].text = RichText::from_plain("Details stay on the map");
    w.pages.insert(target, map);
    let embed = BlockKind::PageEmbed { page: Some(target) };
    w.pages.get_mut(&page).unwrap().blocks = vec![
        Block::of(embed),
        Block::of(BlockKind::PageLink { page: Some(target) }),
    ];
    let text = export(&w, page)?;
    assert!(!text.contains("Details stay on the map"));
    let imported = import(&text, "Index")?;
    assert_eq!(imported.blocks[0].kind, embed);
    assert_eq!(
        imported.blocks[1].text.runs[0].marks.link,
        Some(Link::Page(target))
    );
    w.pages.get_mut(&target).unwrap().trashed = true;
    assert!(!export(&w, page)?.contains("Transit"));
    Ok(())
}

#[test]
fn selected_embeds_round_trip_ids_even_when_a_block_is_missing() -> Result<()> {
    let mut w = Workspace::default();
    let source = w.add_page("Source", None);
    let index = w.add_page("Index", None);
    let original = &mut w.pages.get_mut(&source).unwrap().blocks[0];
    original.text = RichText::from_plain("Live content");
    let selection = vec![original.id, new_id()];
    let block = &mut w.pages.get_mut(&index).unwrap().blocks[0];
    block.kind = BlockKind::PageEmbed { page: Some(source) };
    block.embedded_blocks = selection.clone();
    let text = export(&w, index)?;
    assert!(!text.contains("Live content"));
    let imported = import(&text, "Index")?;
    assert_eq!(
        imported.blocks[0].kind,
        BlockKind::PageEmbed { page: Some(source) }
    );
    assert_eq!(imported.blocks[0].embedded_blocks, selection);
    for bad in ["", "missing", "not,a,uuid"] {
        let text = format!(r#"[Source](parchment://page/{source}?blocks={bad} "Embed page")"#);
        let imported = import(&text, "Index")?;
        assert_eq!(imported.blocks[0].kind, BlockKind::Paragraph);
    }
    Ok(())
}

#[test]
fn block_links_keep_their_target_through_markdown() -> Result<()> {
    let mut page = Page::new("Links");
    let target = new_id();
    page.blocks[0].text = RichText::with_marks(
        "Details",
        Marks {
            link: Some(Link::Block(target)),
            ..Default::default()
        },
    );
    assert_eq!(
        roundtrip(page)?.blocks[0].text.runs[0].marks.link,
        Some(Link::Block(target))
    );
    Ok(())
}

#[test]
fn adjacent_formatting_and_literal_ticks_stay_separate() -> Result<()> {
    let mut page = Page::new("Inline");
    let mut text = RichText::from_plain("unbroken and `tick`");
    text.format(0..2, |m| m.bold = true);
    text.format(2..8, |m| m.italic = true);
    text.format(13..19, |m| m.code = true);
    page.blocks[0].text = text.clone();
    assert_eq!(roundtrip(page)?.blocks[0].text, text);
    Ok(())
}

#[test]
fn document_title_and_unicode_marked_text_round_trip() -> Result<()> {
    let page = import(
        "\u{feff}# Grünes 🍃\n\n## 1. Plan\n\nNow **bold** *then* ~~skip~~ `a*b` [site][ref]  \nnext\n\n[ref]: https://example.com/?a=1&b=2",
        "draft",
    )?;
    assert_eq!(page.title, "Grünes 🍃");
    assert_eq!(page.blocks[0].kind, BlockKind::Heading2);
    let prose = &page.blocks[1].text;
    assert_eq!(prose.plain(), "Now bold then skip a*b site\nnext");
    assert!(prose.runs.iter().any(|r| r.text == "bold" && r.marks.bold));
    assert!(
        prose
            .runs
            .iter()
            .any(|r| r.text == "then" && r.marks.italic)
    );
    assert!(
        prose
            .runs
            .iter()
            .any(|r| r.text == "skip" && r.marks.strike)
    );
    assert!(prose.runs.iter().any(|r| r.text == "a*b" && r.marks.code));
    assert!(prose.runs.iter().any(|r| r.text == "site"
        && r.marks.link == Some(Link::Url("https://example.com/?a=1&b=2".into()))));
    let restored = roundtrip(page.clone())?;
    assert_eq!(restored.title, page.title);
    assert_eq!(restored.blocks[1].text, *prose);
    Ok(())
}

#[test]
fn callouts_keep_nested_tasks_notes_and_the_next_sibling_when_exported() -> Result<()> {
    let page = import(
        "> [!TIP]\n> Binding\n>\n> - [x] Check the cloth\n>\n> > [!WARNING]\n> > Use a cutting mat\n> >\n> > Cover the table\n>\n> Continue inside\n\nOutside",
        "Notebook",
    )?;
    let expected = [
        (
            0,
            BlockKind::Callout {
                tone: CalloutTone::Tip,
            },
            "Binding",
        ),
        (1, BlockKind::Checklist { checked: true }, "Check the cloth"),
        (
            1,
            BlockKind::Callout {
                tone: CalloutTone::Warning,
            },
            "Use a cutting mat",
        ),
        (2, BlockKind::Paragraph, "Cover the table"),
        (1, BlockKind::Paragraph, "Continue inside"),
        (0, BlockKind::Paragraph, "Outside"),
    ];
    for p in [&page, &roundtrip(page.clone())?] {
        assert_eq!(p.blocks.len(), expected.len());
        for (b, &(depth, kind, text)) in p.blocks.iter().zip(&expected) {
            assert_eq!(
                (b.depth, b.kind, b.text.plain().as_str()),
                (depth, kind, text)
            );
        }
    }
    Ok(())
}

#[test]
fn lists_quotes_callouts_and_code_fences_round_trip() -> Result<()> {
    let page = import(
        "1. First\n   - [x] Nested\n   - [ ] Next\n2. Last\n\n> [!TIP]\n> Save now\n\n> Short quote\n\n---\n\n````rust\nlet s = \"```\";\n````",
        "Notes",
    )?;
    assert_eq!(page.title, "Notes");
    assert_eq!(page.blocks.len(), 8);
    assert_eq!(page.blocks[0].kind, BlockKind::Numbered);
    assert_eq!(page.blocks[1].kind, BlockKind::Checklist { checked: true });
    assert_eq!(page.blocks[2].kind, BlockKind::Checklist { checked: false });
    assert_eq!(page.blocks[1].depth, 1);
    assert_eq!(page.blocks[2].depth, 1);
    assert_eq!(page.blocks[3].depth, 0);
    assert_eq!(
        page.blocks[4].kind,
        BlockKind::Callout {
            tone: CalloutTone::Tip
        }
    );
    assert_eq!(page.blocks[4].text.plain(), "Save now");
    assert_eq!(page.blocks[5].kind, BlockKind::Quote);
    assert_eq!(page.blocks[6].kind, BlockKind::Divider);
    assert_eq!(
        page.blocks[7].kind,
        BlockKind::Code {
            language: Language::Rust
        }
    );
    let restored = roundtrip(page.clone())?;
    assert_eq!(restored.blocks.len(), page.blocks.len());
    for (left, right) in page.blocks.iter().zip(&restored.blocks) {
        assert_eq!(
            (left.depth, left.kind, &left.text),
            (right.depth, right.kind, &right.text)
        );
        assert_ne!(left.id, right.id);
    }
    Ok(())
}

#[test]
fn table_cells_footnotes_and_escaped_prose_survive_reimport() -> Result<()> {
    let mut page = import(
        "A note[^one]\n\n| a | b |\n| --- | --- |\n| x\\|y | 2 |\n\n[^one]: A source\n",
        "A * title",
    )?;
    let mut literal = Block::of(BlockKind::Paragraph);
    let raw = "# literal *stars* and a [link] <script> &copy;";
    literal.text = RichText::from_plain(raw);
    page.blocks.push(literal);
    let restored = roundtrip(page)?;
    assert_eq!(restored.title, "A * title");
    let id = restored.blocks[0]
        .text
        .runs
        .last()
        .unwrap()
        .marks
        .footnote
        .unwrap();
    let Some(Widget::Table(table)) = restored.blocks[1].widget.as_deref() else {
        panic!("Expected table")
    };
    assert_eq!(table.text_rows().nth(1).unwrap(), ["x|y", "2"]);
    assert_eq!(restored.blocks[2].kind, BlockKind::Paragraph);
    assert_eq!(restored.blocks[2].text.plain(), raw);
    let Some(Widget::Footnotes(section)) = restored.blocks[3].widget.as_deref() else {
        panic!("Expected notes")
    };
    assert_eq!(section.notes[&id], "A source");
    Ok(())
}

#[test]
fn local_references_never_read_files_and_only_valid_images_are_embedded() -> Result<()> {
    let page = import(
        "![Local](/missing.png)\n\n![Remote](https://example.com/f.png)\n\n[x](file:///missing)",
        "Links",
    )?;
    assert!(page.blocks.iter().all(|b| b.attachment.is_none()));
    assert!(page.blocks[0].text.plain().contains("/missing.png"));
    assert_eq!(
        page.blocks[1].text.runs[0].marks.link,
        Some(Link::Url("https://example.com/f.png".into()))
    );
    assert_eq!(page.blocks[2].text.runs[0].marks.link, None);
    assert!(import("![Invalid](data:image/png;base64,YWJj)", "Broken").is_err());
    let bytes = include_bytes!("../../assets/lucide/copy.png");
    let text = format!(
        "![Caption](data:image/png;base64,{} \"folder/icon.png\")",
        STANDARD.encode(bytes)
    );
    let page = roundtrip(import(&text, "Art")?)?;
    assert_eq!(page.blocks[0].kind, BlockKind::Image { width: None });
    let file = page.blocks[0].attachment.as_deref().unwrap();
    assert_eq!(file.name, "icon.png");
    assert_eq!(&*file.bytes.load().unwrap(), bytes);
    assert_eq!(page.blocks[0].text.plain(), "Caption");
    Ok(())
}

#[test]
fn markdown_colors_are_preserved_across_file_and_inline_edits() -> Result<()> {
    let mut page = Page::new("Colors");
    let text = parse_inline(
        r#"A <span style="color: red; background-color: yellow">**bold**</span> normal"#,
        &[],
    )
    .unwrap();
    assert_eq!(text.plain(), "A bold normal");
    assert!(text.runs[1].marks.bold);
    assert_eq!(text.runs[1].marks.highlight, Some(TextColor::Yellow));
    assert_eq!(text.runs[1].marks.color, Some(TextColor::Red));
    assert_eq!(text.runs[2].marks, Marks::default());
    let (source, notes) = inline_source(&text);
    assert_eq!(parse_inline(&source, &notes).unwrap(), text);
    page.blocks[0].text = text.clone();
    assert_eq!(roundtrip(page)?.blocks[0].text, text);
    Ok(())
}

#[test]
fn record_comparison_exports_only_visible_differences_in_selected_order() -> Result<()> {
    use crate::database::{Collection, PropertyKind, Value};
    use parchment_core::widgets::records::Comparison;
    let mut w = Workspace::default();
    let id = w.add_page("Choices", None);
    let mut db = Collection::new("Cloth");
    let finish = db.add_property("Finish", PropertyKind::Text);
    let [a, b] = ["Moss", "Rust"].map(|name| db.add_record(&mut w.pages, name));
    for (id, label) in [(a, "Natural"), (b, "Coated")] {
        db.records
            .get_mut(&id)
            .unwrap()
            .insert(finish, Value::Text(label.into()));
    }
    let mut block = Block::of(BlockKind::Widget(Kind::RecordComparison));
    block.widget = Some(Arc::new(Widget::RecordComparison(Comparison {
        database: Some(db.id),
        records: vec![b, a],
        differences_only: true,
    })));
    w.collections.insert(db.id, db);
    w.pages.get_mut(&id).unwrap().blocks.push(block);
    let out = export(&w, id)?;
    assert!(out.contains("| Property | Rust | Moss |"), "{out}");
    assert!(out.contains("| Finish | Coated | Natural |"));
    assert!(!out.contains("Status"));
    w.pages.get_mut(&b).unwrap().trashed = true;
    let out = export(&w, id)?;
    assert!(!out.contains("Rust") && !out.contains("Coated"));
    Ok(())
}
