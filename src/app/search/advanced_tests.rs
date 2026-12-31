//! Exercise the Ctrl+K result path against real saved workspaces. In
//! particular, intersecting two lists of matching page IDs is insufficient
//! to prove both terms occurred in the same block, field or PDF sheet.
use super::*;
use crate::{
    database::{PropertyKind, Value},
    model::{Attachment, Block, RichText as Body},
};
#[cfg(target_os = "linux")]
use std::process::Command;
use std::sync::Arc;

fn notebook() -> Result<(tempfile::TempDir, Notebook)> {
    let dir = tempfile::tempdir()?;
    let app = Notebook::open(&dir.path().join("search.sqlite3"), None, false)?;
    Ok((dir, app))
}

fn save(app: &mut Notebook) {
    app.mark_dirty();
    assert!(app.flush());
}

fn rows(app: &mut Notebook, raw: &str) -> Result<Vec<Row>> {
    app.search_results(&mut Search {
        query: raw.into(),
        ..Default::default()
    })
}

fn text(kind: BlockKind, value: &str) -> Block {
    let mut block = Block::of(kind);
    block.text = Body::from_plain(value);
    block
}

#[test]
fn nested_tasks_match_unicode_and_do_not_join_sibling_or_title_text() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let page = app.workspace.add_page("Fjord", None);
    let task = text(BlockKind::Checklist { checked: false }, "ВЕСНА 2026 Ember");
    let id = task.id;
    app.workspace.pages.get_mut(&page).unwrap().blocks = vec![Block::in_layout(vec![
        task,
        text(BlockKind::Checklist { checked: true }, "春 2026"),
        text(BlockKind::Paragraph, "Polar"),
    ])];
    save(&mut app);
    let found = rows(
        &mut app,
        "is:open AND type:task AND (/весна/i OR /春/) /2026/",
    )?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].key(), (page, Some(id), None, None));
    assert!(found[0].hit.preview.contains("ВЕСНА"));
    assert!(rows(&mut app, "/Fjord/ AND /Ember/")?.is_empty());
    assert!(rows(&mut app, "/Polar/ AND /Ember/")?.is_empty());
    // A positive match is constrained on its own block. Highlight the
    // actual match, even when it is buried under two negations.
    let positive = rows(&mut app, "NOT (NOT /весна/i OR /Polar/)")?;
    assert_eq!(positive.len(), 1);
    assert_eq!(positive[0].hit.block, Some(id));
    assert_eq!(positive[0].matched.as_deref(), Some("ВЕСНА"));
    Ok(())
}

#[test]
fn title_filter_finds_initials_and_typos_but_never_trashed_descendants() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let w = &mut app.workspace;
    let first = w.add_page("North Pier Bulletin", None);
    let second = w.add_page("Observatory", None);
    let parent = w.add_page("Old files", None);
    w.add_page("Observatory", Some(parent));
    w.pages.get_mut(&parent).unwrap().trashed = true;
    let body_only = w.add_page("Minutes", None);
    w.pages.get_mut(&body_only).unwrap().blocks =
        vec![text(BlockKind::Paragraph, "npb observtory")];
    save(&mut app);
    let results = rows(&mut app, "type:title AND (npb OR observtory)")?;
    assert!(
        results
            .iter()
            .all(|r| r.hit.block.is_none() && r.hit.property.is_none())
    );
    let ids: BTreeSet<_> = results.iter().map(|r| r.hit.page).collect();
    assert_eq!(ids, BTreeSet::from([first, second]));
    Ok(())
}

#[test]
fn property_conjunction_uses_one_active_field_in_one_visible_record() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let w = &mut app.workspace;
    let mut db = Collection::new("Minerals");
    let stone = db.add_property("Stone", PropertyKind::Text);
    let color = db.add_property("Color", PropertyKind::Text);
    let archived = db.add_property("Former name", PropertyKind::Text);
    db.properties.last_mut().unwrap().archived = true;
    let matching = db.add_record(&mut w.pages, "Sample");
    let split = db.add_record(&mut w.pages, "Rose quartz");
    let trash = db.add_record(&mut w.pages, "Removed");
    for id in [matching, trash] {
        db.records
            .get_mut(&id)
            .unwrap()
            .insert(stone, Value::Text("Rose quartz".into()));
    }
    db.records.get_mut(&split).unwrap().extend([
        (color, Value::Text("Rose".into())),
        (stone, Value::Text("Quartz".into())),
        (archived, Value::Text("Rose quartz".into())),
    ]);
    w.pages.get_mut(&trash).unwrap().trashed = true;
    let database = db.id;
    w.collections.insert(database, db);
    save(&mut app);
    let raw = "type:record AND type:property AND rose AND /quartz/i";
    let found = rows(&mut app, raw)?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].key(), (matching, None, Some(stone), None));
    assert!(found[0].hit.preview.contains("Rose quartz"));
    assert!(rows(&mut app, "type:page AND type:property AND /quartz/i")?.is_empty());
    app.workspace.library.trashed_databases.insert(database);
    save(&mut app);
    assert!(rows(&mut app, raw)?.is_empty());
    Ok(())
}

#[test]
fn negated_property_filter_excludes_records_with_any_searchable_value() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let home = app.recent_page.unwrap();
    let w = &mut app.workspace;
    let mut db = Collection::new("Inventory");
    let name = db.add_property("Supplier", PropertyKind::Text);
    let files = db.add_property("Receipts", PropertyKind::Files);
    let old = db.add_property("Old supplier", PropertyKind::Text);
    db.properties.last_mut().unwrap().archived = true;
    let empty = db.add_record(&mut w.pages, "No values");
    let archived_only = db.add_record(&mut w.pages, "Archived value");
    let supplier = db.add_record(&mut w.pages, "Has text");
    let receipt = db.add_record(&mut w.pages, "Has file");
    for (row, field) in [(supplier, name), (archived_only, old)] {
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(field, Value::Text("Acme".into()));
    }
    db.records.get_mut(&receipt).unwrap().insert(
        files,
        Value::Files(vec![Arc::new(Attachment {
            name: "receipt.txt".into(),
            bytes: (&b"paper"[..]).into(),
        })]),
    );
    w.collections.insert(db.id, db);
    save(&mut app);
    let found = rows(&mut app, "NOT type:property")?;
    let ids: BTreeSet<_> = found.iter().map(|r| r.hit.page).collect();
    assert_eq!(ids, BTreeSet::from([home, empty, archived_only]));
    Ok(())
}

#[test]
fn exclusion_only_search_checks_the_whole_page_and_returns_each_survivor_once() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let home = app.recent_page.unwrap();
    let w = &mut app.workspace;
    let keep = w.add_page("Keep", None);
    w.pages.get_mut(&keep).unwrap().blocks = vec![
        text(BlockKind::Paragraph, "First"),
        text(BlockKind::Quote, "Second"),
    ];
    w.add_page("Redacted title", None);
    let body = w.add_page("Public title", None);
    w.pages.get_mut(&body).unwrap().blocks = vec![
        text(BlockKind::Paragraph, "Public introduction"),
        Block::in_layout(vec![text(BlockKind::Paragraph, "Redacted text")]),
    ];
    let mut db = Collection::new("Contacts");
    let field = db.add_property("Notes", PropertyKind::Text);
    let row = db.add_record(&mut w.pages, "Person");
    db.records
        .get_mut(&row)
        .unwrap()
        .insert(field, Value::Text("redacted".into()));
    w.collections.insert(db.id, db);
    save(&mut app);
    let results = rows(&mut app, "NOT /redacted/i")?;
    assert_eq!(results.len(), 2);
    let keys: BTreeSet<_> = results.iter().map(Row::key).collect();
    assert_eq!(
        keys,
        BTreeSet::from([(home, None, None, None), (keep, None, None, None)])
    );
    Ok(())
}

#[test]
fn conjunction_filters_before_the_visible_result_limit() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let all: Vec<_> = (0..SEARCH_LIMIT + 5)
        .map(|n| app.workspace.add_page(format!("Catalogue {n}"), None))
        .collect();
    save(&mut app);
    let broad = rows(&mut app, "type:title AND /^Catalogue /")?;
    assert_eq!(broad.len(), SEARCH_LIMIT);
    // Pick a real omitted title, independent of UUID order or ranking.
    let &outside = all
        .iter()
        .find(|&&id| !broad.iter().any(|r| r.hit.page == id))
        .unwrap();
    let title = &app.workspace.pages[&outside].title;
    let narrow = format!("type:title AND /^Catalogue / AND /^{title}$/");
    let found = rows(&mut app, &narrow)?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].hit.page, outside);
    Ok(())
}

#[test]
fn invalid_query_clears_stale_rows_and_only_literal_search_can_open_replace() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let ctx = egui::Context::default();
    let mut search = Search {
        query: "Home OR elsewhere".into(),
        ..Default::default()
    };
    search.refresh(&mut app, &ctx, true);
    assert_eq!(search.results.as_ref().unwrap().len(), 1);
    search.query = "/(invalid/".into();
    search.refresh(&mut app, &ctx, true);
    assert!(search.error.is_some());
    assert!(search.results.as_ref().unwrap().is_empty());
    search.query = "/Home/".into();
    search.refresh(&mut app, &ctx, true);
    assert!(search.error.is_none());
    assert_eq!(search.results.as_ref().unwrap().len(), 1);
    for raw in [
        "Home OR elsewhere",
        "Home AND NOT elsewhere",
        "/Home/",
        "Home OR",
    ] {
        assert!(app.replace_from_search(&ctx, raw).is_err(), "{raw}");
        assert!(app.replace.is_none());
    }
    app.replace_from_search(&ctx, "type:title Home")?;
    assert!(app.replace.is_some());
    Ok(())
}

#[cfg(not(target_os = "android"))]
#[test]
fn regex_conjunction_matches_a_single_pdf_sheet_after_async_extraction() -> Result<()> {
    #[cfg(target_os = "linux")]
    if Command::new("pdftotext").arg("-v").output().is_err() {
        return Ok(());
    }
    let (_dir, mut app) = notebook()?;
    let mut block = Block::of(BlockKind::File);
    let id = block.id;
    block.attachment = Some(Arc::new(Attachment {
        name: "Materials.pdf".into(),
        bytes: pdf::test_pages(&["Granite", "Brass", "Granite and brass"])?.into(),
    }));
    let owner = app.workspace.add_page("Finishes", None);
    app.workspace.pages.get_mut(&owner).unwrap().blocks = vec![block];
    save(&mut app);
    let ctx = egui::Context::default();
    let mut search = Search {
        query: "type:pdf AND /granite/i AND /brass/i".into(),
        ..Default::default()
    };
    search.refresh(&mut app, &ctx, true);
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.pdf_index.reading() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        search.refresh(&mut app, &ctx, false);
    }
    assert_eq!(app.pdf_index.status(), None);
    assert_eq!(search.error, None);
    let results = search.results.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].key(), (owner, Some(id), None, Some((id, 3))));
    let either = rows(&mut app, "type:pdf OR /brass/i")?;
    assert!(either.iter().any(|r| r.pdf == Some((id, 2))));
    assert!(either.iter().any(|r| r.pdf == Some((id, 3))));
    assert!(
        !rows(&mut app, "NOT /brass/i")?
            .iter()
            .any(|r| r.hit.page == owner)
    );
    Ok(())
}

#[test]
fn query_block_reuses_workspace_search_and_reacts_to_saved_search_changes() -> Result<()> {
    use crate::model::{SavedSearch, new_id};
    use parchment_core::widgets::connected::{Filter, Query};
    let (_dir, mut app) = notebook()?;
    let page = app.workspace.add_page("Recipes", None);
    let task = text(BlockKind::Checklist { checked: false }, "Test a new cover");
    let target = task.id;
    app.workspace.pages.get_mut(&page).unwrap().blocks = vec![Block::in_layout(vec![task])];
    let saved = new_id();
    app.workspace.library.searches.insert(
        saved,
        SavedSearch {
            name: "Materials".into(),
            query: "type:task AND /COVER/i".into(),
        },
    );
    save(&mut app);
    let ctx = egui::Context::default();
    let id = new_id();
    let query = Query {
        filter: Filter::Saved(saved),
        search: "unrelated old filter".into(),
    };
    let run = |app: &mut Notebook| -> Result<Vec<_>> {
        let raw = query
            .expression(&app.workspace)
            .expect("saved mode")
            .expect("existing search");
        let mut host = block::Inline {
            store: &app.store,
            cache: &mut app.search_cache,
        };
        let results = host.results(&ctx, &app.workspace, id, raw);
        assert!(results.error.is_none());
        Ok(results.rows.iter().map(Row::key).collect())
    };
    assert_eq!(run(&mut app)?, [(page, Some(target), None, None)]);
    app.search_cache.finish_queries(&ctx);
    assert!(app.search_cache.blocks.contains_key(&id));
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .drop_without_applying_deltas();
    app.search_cache.finish_queries(&ctx);
    assert!(app.search_cache.blocks.is_empty());
    assert_eq!(run(&mut app)?, [(page, Some(target), None, None)]);
    app.workspace
        .library
        .searches
        .get_mut(&saved)
        .unwrap()
        .query = "type:code".into();
    assert!(run(&mut app)?.is_empty());
    app.workspace.library.searches.remove(&saved);
    assert!(query.expression(&app.workspace).unwrap().is_err());
    Ok(())
}

#[test]
fn new_blocks_match_workspace_type_filters_without_indexing_a_linked_pdf_twice() -> Result<()> {
    use crate::widgets::{Kind, Widget};
    use parchment_core::widgets::pdf::Excerpt;
    let (_dir, mut app) = notebook()?;
    let page = app.workspace.add_page("Materials", None);
    let mut viewer = Block::of(BlockKind::Widget(Kind::Pdf));
    let file = Arc::new(Attachment {
        name: "Book.pdf".into(),
        bytes: (&b"%PDF-test"[..]).into(),
    });
    viewer.attachment = Some(file.clone());
    let mut local = Block::of(BlockKind::Widget(Kind::PdfExcerpt));
    local.attachment = Some(file);
    let mut linked = Block::of(BlockKind::Widget(Kind::PdfExcerpt));
    linked.widget = Some(Arc::new(Widget::PdfExcerpt(Excerpt {
        source: Some(viewer.id),
        ..Default::default()
    })));
    let table = Block::of(BlockKind::Widget(Kind::RecordComparison));
    let ids = [viewer.id, local.id, linked.id, table.id];
    app.workspace.pages.get_mut(&page).unwrap().blocks = vec![viewer, local, linked, table];
    save(&mut app);
    for (filter, expected) in [
        ("type:pdf", &ids[..3]),
        ("type:file", &ids[..2]),
        ("type:table", &ids[3..]),
    ] {
        let hits = rows(&mut app, filter)?;
        for id in ids {
            assert_eq!(
                hits.iter().any(|r| r.hit.block == Some(id)),
                expected.contains(&id),
                "{filter}"
            );
        }
    }
    Ok(())
}

#[test]
fn inline_task_checkbox_aligns_with_the_result_title() -> Result<()> {
    let (_dir, mut app) = notebook()?;
    let page = app.workspace.add_page("Recipe notebook", None);
    app.workspace.pages.get_mut(&page).unwrap().blocks = vec![text(
        BlockKind::Checklist { checked: false },
        "Order linen thread",
    )];
    save(&mut app);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut host = block::Inline {
        store: &app.store,
        cache: &mut app.search_cache,
    };
    let id = crate::model::new_id();
    for width in [300., 756.] {
        let output = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(width);
            host.show(ui, &app.workspace, id, "type:task AND /linen/", false);
        });
        let mut checkbox = None;
        let mut title = None;
        for shape in &output.shapes {
            match &shape.shape {
                egui::Shape::Rect(r) if r.stroke.color == theme::palette().control_outline => {
                    checkbox = Some(r.rect.center().y);
                }
                egui::Shape::Text(t) if t.galley.text() == "Recipe notebook" => {
                    title = Some(t.pos.y + t.galley.rows[0].rect().center().y);
                }
                _ => {}
            }
        }
        assert!((checkbox.unwrap() - title.unwrap()).abs() <= 1.);
        output.drop_without_applying_deltas();
    }
    Ok(())
}
