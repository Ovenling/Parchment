use super::*;
use crate::database::Collection;
use crate::{
    database::PropertyKind,
    model::{Attachment, RichText as Body},
};
use std::sync::Arc;

#[test]
fn operator_ranges_preserve_spaces_quotes_case_and_utf8() -> Result<()> {
    let raw = r#"🐝 In:  "Café \"Été\" \\ 茶" TYPE: Task   hello is:open"#;
    let ops = operators(raw);
    assert_eq!(ops.len(), 3);
    let location = &ops[0];
    assert_eq!(location.name, "in");
    assert_eq!(location.value, r#"Café "Été" \ 茶"#);
    assert_eq!(&raw[location.range.start..location.colon], "In:");
    assert_eq!(&raw[location.colon..location.value_start], "  ");
    assert_eq!(
        &raw[location.value_start..location.range.end],
        r#""Café \"Été\" \\ 茶""#
    );
    assert!(location.quoted);
    assert_eq!(&raw[ops[1].range.clone()], "TYPE: Task");
    assert_eq!(&raw[ops[2].range.clone()], "is:open");
    assert!(!ops[1].quoted);
    assert!(ops.iter().all(|op| op.valid));
    let query = Query::parse(raw)?;
    assert_eq!(query.text, "🐝 hello");
    assert!(query.open && query.locations[0].exact);
    assert!(query.locations[0].named(r#"Café "Été" \ 茶"#));
    assert!(query.sources == [Source::Task]);
    Ok(())
}

#[test]
fn editing_incomplete_operators_retains_surrounding_tokens() {
    let raw = "entry type:  is:open before: 2025-02-29 in:\u{2003}";
    let ops = operators(raw);
    assert_eq!(ops.len(), 4);
    assert_eq!(&raw[ops[0].range.clone()], "type:  ");
    assert_eq!(ops[0].value_start, ops[0].range.end);
    assert_eq!(ops[0].range.end, ops[1].range.start);
    assert_eq!(ops[3].value_start, raw.len());
    assert_eq!(ops[3].colon, raw.len() - '\u{2003}'.len_utf8());
    assert_eq!(
        ops.iter().map(|op| op.valid).collect::<Vec<_>>(),
        [false, true, false, false]
    );
    assert!(Query::parse(raw).is_err());
    let partial = operators(r#"type:ta in: "Winter pr"#);
    assert_eq!(partial.len(), 2);
    assert!(!partial[0].valid && !partial[1].valid);
    assert!(partial[1].quoted);
    assert_eq!(partial[1].value, "Winter pr");
}

#[test]
fn quoted_literals_urls_and_unknown_prefixes_do_not_trigger_completion() -> Result<()> {
    let raw = r#""in:Journal type:task" 18:15 https://site/path a:foo from: el foo:"on:today""#;
    assert!(operators(raw).is_empty());
    assert!(!Query::parse(raw)?.filtered());
    let raw = r#"before: today after: 2024-02-29 on: yesterday in: "type:task" text"#;
    assert!(operators(raw).iter().all(|op| op.valid));
    let query = Query::parse(raw)?;
    assert_eq!(query.text, "text");
    assert!(query.locations[0].named("type:task"));
    Ok(())
}

#[test]
fn operators_are_separate_from_literal_search_terms() -> Result<()> {
    let query = Query::parse(
        r#"In:"Winter projects" Fresh TYPE:task before:2026-12-18 "type:code" https://example.org"#,
    )?;
    assert_eq!(query.locations[0].name, "winter projects");
    assert!(query.locations[0].exact);
    assert_eq!(query.text, "Fresh type:code https://example.org");
    assert!(query.filtered());
    assert_eq!(query.before.unwrap().to_string(), "2026-12-18");
    assert_eq!(
        Query::parse(r#"in:"An \"idea\"" orange"#)?.locations[0].name,
        "an \"idea\""
    );
    assert!(!Query::parse("time 18:15")?.filtered());
    for invalid in [
        "in:",
        "type:nonsense",
        "is:",
        "after:2025-02-29",
        "before:",
        "in:\"oops",
    ] {
        assert!(Query::parse(invalid).is_err(), "{invalid}");
    }
    Ok(())
}

#[test]
fn hierarchy_and_kind_constraints_precede_limits_and_reach_hidden_panels() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut store, empty, _) = Store::open(&dir.path().join("notes"))?;
    let mut w = empty.clone();
    let root = w.add_page("Winter projects", None);
    let note = w.add_page("Something else", Some(root));
    w.add_page("Winter projects archive", None);
    let mut db = Collection::new("Orders");
    db.parent = Some(root);
    let id = db.add_record(&mut w.pages, "Winter stock");
    let child = w.add_page("Shopping notes", Some(id));
    let mut task = Block::of(BlockKind::Checklist { checked: false });
    task.text = Body::from_plain("Buy café supplies");
    let task_id = task.id;
    let mut quote = Block::of(BlockKind::Quote);
    quote.text = Body::from_plain("Afternoon tea");
    w.pages.get_mut(&child).unwrap().blocks = vec![Block::in_layout(vec![task, quote])];
    w.library.favorites.insert(child);
    w.collections.insert(db.id, db);
    for _ in 0..SEARCH_LIMIT + 10 {
        let other = w.add_page("Winter stock", None);
        w.pages.get_mut(&other).unwrap().blocks[0].text = Body::from_plain("Afternoon");
    }
    store.save(&empty, &w, None)?;
    let hits = |q: &str| Query::parse(q)?.scope(&w, &store)?.results(&store);
    assert_eq!(hits(r#"in:"winter projects""#)?.len(), 4);
    assert_eq!(hits("in:winter pro")?.len(), 2);
    assert_eq!(hits(&format!("in:{root}"))?.len(), 4);
    assert_eq!(hits("type:record Winter stock")?[0].page, id);
    assert_eq!(hits("type:record in:Orders")?.len(), 1);
    assert_eq!(hits("in:Orders type:page")?[0].page, child);
    assert_eq!(hits("is:favorite is:open")?[0].block, Some(task_id));
    assert_eq!(
        hits("type:checklist in:orders cafe")?[0].block,
        Some(task_id)
    );
    assert!(hits("type:task Afternoon")?.is_empty());
    assert!(hits("is:done")?.is_empty());
    assert_eq!(hits("type:quote afterN")?[0].page, child);
    assert_eq!(hits("in:winter type:title Something")?[0].page, note);
    assert_eq!(
        Query::parse("type:page")?
            .scope(&w, &store)?
            .replace_pages()
            .len(),
        w.pages.len() - 1
    );
    let mut hidden = w.clone();
    hidden.pages.get_mut(&root).unwrap().trashed = true;
    assert!(
        !Query::parse("in:winter")?
            .scope(&hidden, &store)?
            .replace_pages()
            .contains(&note)
    );
    Ok(())
}

#[test]
fn documents_and_file_properties_can_be_found_without_reading_pdf_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut store, empty, _) = Store::open(&dir.path().join("notes"))?;
    let mut w = empty.clone();
    let mut db = Collection::new("Orders");
    let property = db.add_property("Receipts", PropertyKind::Files);
    let record = db.add_record(&mut w.pages, "Stock");
    let file = |name: &str| {
        Arc::new(Attachment {
            name: name.to_owned(),
            bytes: b"File".as_slice().into(),
        })
    };
    db.records.get_mut(&record).unwrap().insert(
        property,
        Value::Files(vec![file("invoice.PDF"), file("manual.txt")]),
    );
    w.collections.insert(db.id, db);
    let id = w.add_page("Home", None);
    let mut block = Block::of(BlockKind::File);
    block.attachment = Some(file("book.PDF"));
    w.pages.get_mut(&id).unwrap().blocks = vec![block];
    store.save(&empty, &w, None)?;
    let hits = |q: &str| Query::parse(q)?.scope(&w, &store)?.results(&store);
    assert_eq!(hits("type:pdf")?.len(), 2);
    assert!(hits("type:property")?[0].preview.contains("manual.txt"));
    assert!(hits("type:pdf manual")?.is_empty());
    assert_eq!(hits("type:pdf invoice")?[0].property, Some(property));
    assert_eq!(hits("type:pdf book")?[0].page, id);
    assert_eq!(hits("type:file manual")?[0].page, record);
    Ok(())
}

#[test]
fn date_filters_use_persisted_content_edits_in_local_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes");
    let (mut store, empty, _) = Store::open(&path)?;
    let mut w = empty.clone();
    let note = w.add_page("Home", None);
    let mut db = Collection::new("Orders");
    let record = db.add_record(&mut w.pages, "Stock");
    w.collections.insert(db.id, db);
    store.save(&empty, &w, None)?;
    let mut updated = w.clone();
    updated.pages.get_mut(&record).unwrap().title = "New stock".into();
    updated.track_edits(&w, "2023-03-05T18:00:00".parse()?);
    store.save(&w, &updated, None)?;
    let (store, w, _) = Store::open(&path)?;
    let hits = |q: &str| Query::parse(q)?.scope(&w, &store)?.results(&store);
    let day = store.page_edit_dates()?[&note];
    assert_eq!(hits(&format!("type:page on:{day}"))?[0].page, note);
    assert!(hits(&format!("type:page after:{day}"))?.is_empty());
    assert!(hits(&format!("type:page before:{day}"))?.is_empty());
    assert_eq!(
        hits("type:record after:2023-03-04 before:2023-03-06")?[0].page,
        record
    );
    assert!(hits("type:record before:2023-03-05")?.is_empty());
    Ok(())
}
