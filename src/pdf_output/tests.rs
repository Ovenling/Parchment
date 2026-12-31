use super::*;
use crate::database::{Collection, PropertyKind, Value};
use std::io::Write;
use std::process::{Command, Stdio};

fn inspect(pdf: &[u8], tool: &str, args: &[&str]) -> Result<String> {
    ensure!(pdf.starts_with(b"%PDF-"));
    ensure!(pdf.ends_with(b"%%EOF\n"));
    let mut child = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(pdf)?;
    let extracted = child.wait_with_output()?;
    ensure!(extracted.status.success());
    Ok(String::from_utf8(extracted.stdout)?)
}

fn extract(pdf: &[u8]) -> Result<String> {
    inspect(pdf, "pdftotext", &["-", "-"])
}

#[test]
fn qr_prints_as_one_image_and_an_oversized_payload_falls_back_to_text() -> Result<()> {
    use crate::widgets::Kind;
    use std::sync::Arc;

    let mut w = Workspace::default();
    let page = w.add_page("Print codes", None);
    let mut block = Block::of(BlockKind::Widget(Kind::Qr));
    let Some(Widget::Qr(code)) = block.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    code.value = format!("private-payload{}", "x".repeat(241));
    assert_eq!(code.value.len(), 256);
    code.width = 320.;
    let png = code.png(None, None)?;
    let expected = image::load_from_memory(&png)?.width().to_string();
    let mut oversized = block.clone();
    let Some(Widget::Qr(code)) = oversized.widget.as_mut().map(Arc::make_mut) else {
        unreachable!()
    };
    code.value = format!("Oversized payload {}", "example ".repeat(32));
    w.pages.get_mut(&page).unwrap().blocks = vec![block, oversized];
    let pdf = render(&w, page)?;
    let images = inspect(&pdf, "pdfimages", &["-list", "-"])?;
    let dimensions: Vec<_> = images
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            if fields.nth(2)? != "image" {
                return None;
            }
            Some((fields.next()?, fields.next()?))
        })
        .collect();
    assert_eq!(
        dimensions,
        [(expected.as_str(), expected.as_str())],
        "{images}"
    );
    let text = extract(&pdf)?;
    assert!(!text.contains("private-payload"));
    assert!(text.contains("Oversized payload"));
    Ok(())
}

#[test]
fn printable_text_survives_page_breaks_and_hidden_tab_layouts() -> Result<()> {
    let mut w = Workspace::default();
    let id = w.add_page("Paper & ink", None);
    let p = w.pages.get_mut(&id).unwrap();
    p.blocks[0].text = RichText::with_marks(
        "Résumé <draft> Привет",
        Marks {
            link: Some(Link::Url("https://example.org/it's".into())),
            bold: true,
            highlight: Some(crate::model::TextColor::Yellow),
            ..Default::default()
        },
    );
    let mut code = Block::of(BlockKind::Code {
        language: crate::syntax::Language::Rust,
    });
    code.text = RichText::from_plain(
        (0..166)
            .map(|i| format!("line{i:03}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let mut end = Block::of(BlockKind::Paragraph);
    end.text = RichText::from_plain("Last note");
    p.blocks.push(code);
    p.blocks.push(Block::in_layout(vec![end]));
    let text = extract(&render(&w, id)?)?;
    assert!(
        text.contains("Paper & ink") && text.contains("Résumé <draft> Привет"),
        "{text}"
    );
    assert!(text.matches('\x0c').count() >= 3);
    for i in 0..166 {
        assert_eq!(text.matches(&format!("line{i:03}")).count(), 1);
    }
    assert!(text.contains("Last note"));
    Ok(())
}

#[test]
fn property_and_view_visibility_excludes_private_data() -> Result<()> {
    let mut w = Workspace::default();
    let mut db = Collection::new("Places");
    let region = db.add_property("Region", PropertyKind::Text);
    let private = db.add_property("Hidden", PropertyKind::Text);
    db.properties.last_mut().unwrap().hidden_in_record = true;
    db.views[0].columns.retain(|&id| id != private);
    let record = db.add_record(&mut w.pages, "Harbour");
    let other = db.add_record(&mut w.pages, "Deleted");
    w.pages.get_mut(&other).unwrap().trashed = true;
    let cells = db.records.get_mut(&record).unwrap();
    cells.insert(region, Value::Text("Waterside".into()));
    cells.insert(private, Value::Text("Secret".into()));
    let page = w.add_page("Map", None);
    w.pages
        .get_mut(&page)
        .unwrap()
        .blocks
        .push(Block::of(BlockKind::DatabaseView {
            view: db.views[0].id,
        }));
    let db_id = db.id;
    let view_id = db.views[0].id;
    w.collections.insert(db.id, db);
    let view = extract(&render_view(&w, db_id, view_id)?)?;
    assert!(view.contains("Places") && view.contains("Waterside") && view.contains("Harbour"));
    assert!(!view.contains("Secret") && !view.contains("Deleted"));
    for id in [page, record] {
        let text = extract(&render(&w, id)?)?;
        assert!(text.contains("Waterside") && text.contains("Harbour"));
        assert!(!text.contains("Secret") && !text.contains("Deleted"));
    }
    assert!(render(&w, other).is_err());
    Ok(())
}

#[test]
fn image_and_web_annotations_are_embedded_but_local_file_links_are_inert() -> Result<()> {
    use crate::model::Attachment;
    use std::sync::Arc;
    let mut w = Workspace::default();
    let id = w.add_page("Winter projects", None);
    let blocks = &mut w.pages.get_mut(&id).unwrap().blocks;
    blocks.clear();
    for (kind, text) in [
        (BlockKind::Heading1, "Workshop notes"),
        (
            BlockKind::Paragraph,
            "Sort the remaining supplies before the next workshop. Check the materials list and labels against the inventory.",
        ),
        (BlockKind::Checklist { checked: true }, "Inspect the tools"),
        (BlockKind::Checklist { checked: false }, "Order more paper"),
        (
            BlockKind::Quote,
            "Set aside a few samples for the next round.",
        ),
        (
            BlockKind::Callout {
                tone: CalloutTone::Tip,
            },
            "Attach a sample to each notebook.",
        ),
        (
            BlockKind::Code {
                language: crate::syntax::Language::Rust,
            },
            "let paper = 6;\nlet pencils = 4;",
        ),
    ] {
        let mut block = Block::of(kind);
        block.text = RichText::from_plain(text);
        blocks.push(block);
    }
    let mut table = Block::of(BlockKind::Widget(crate::widgets::Kind::Table));
    if let Some(Widget::Table(state)) = table.widget.as_mut().map(Arc::make_mut) {
        state.replace_text_rows(vec![
            vec!["Item".into(), "Count".into()],
            vec!["Paper".into(), "6".into()],
            vec!["Pencils".into(), "4".into()],
        ]);
    }
    blocks.push(table);
    let mut image = Block::of(BlockKind::Image { width: Some(100) });
    image.attachment = Some(Arc::new(Attachment {
        name: "Local image.png".into(),
        bytes: crate::theme::WINDOW_ICON.into(),
    }));
    blocks.push(image);
    let mut links = Block::of(BlockKind::Paragraph);
    for (title, url) in [
        ("Paper supplier", "https://example.org/it's"),
        ("   Local reference", "file:///private/data"),
    ] {
        links.text.append(RichText::with_marks(
            title,
            Marks {
                link: Some(Link::Url(url.into())),
                ..Default::default()
            },
        ));
    }
    blocks.push(links);
    let pdf = render(&w, id)?;
    let urls = inspect(&pdf, "pdfinfo", &["-url", "-"])?;
    assert!(urls.contains("https://example.org/it%27s"), "{urls}");
    assert!(!urls.contains("file:"));
    assert!(inspect(&pdf, "pdfimages", &["-list", "-"])?.contains(" image "));
    let text = extract(&pdf)?;
    assert!(text.contains("Pencils") && text.contains("Local reference"));
    Ok(())
}
