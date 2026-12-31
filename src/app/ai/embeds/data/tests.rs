use super::super::{Rule, SortRule};
use super::*;
use crate::database::{Filter, Operator};
use egui::{Pos2, RawInput, Rect};

fn fixture() -> (Workspace, Id, [Id; 3]) {
    let mut w = Workspace::default();
    let mut db = Collection::new("Projects");
    let amount = db.add_property("Budget", Kind::Number);
    let due = db.add_property("Due", Kind::Date);
    let [a, b, c] = ["Trip", "Lamp", "Desk"].map(|s| db.add_record(&mut w.pages, s));
    let status = db.properties[0].id;
    for (page, n, rank) in [(a, 42., 2), (b, 9., 1), (c, 15., 1)] {
        let cells = db.records.get_mut(&page).unwrap();
        cells.insert(status, Cell::Select(db.properties[0].options[rank].id));
        cells.insert(amount, Cell::Number(n));
        cells.insert(due, Cell::Date(chrono::Local::now().date_naive()));
    }
    let id = db.id;
    w.collections.insert(id, db);
    (w, id, [a, b, c])
}

fn spec(id: Id, kind: &str) -> Spec {
    Spec {
        kind: kind.into(),
        id: Some(id),
        ..Default::default()
    }
}

#[test]
fn cache_tracks_live_edits_and_separates_frozen_cards_options_and_dates() -> Result<()> {
    let (mut w, db, [trip, _, _]) = fixture();
    let saved = w.clone();
    let mut cache = Cache::default();
    let mut s = spec(db, "database");
    let p = cache.query(&w, &s, 5, None)?.ids.as_ptr();
    assert_eq!(cache.query(&w, &s, 5, None)?.ids.as_ptr(), p);
    w.pages.get_mut(&trip).unwrap().trashed = true;
    cache.invalidate();
    assert!(!cache.query(&w, &s, 5, None)?.ids.contains(&trip));
    assert!(
        cache
            .query(&saved, &s, 5, Some(Id::new_v4()))?
            .ids
            .contains(&trip)
    );
    s.filters.push(Rule {
        property: "Budget".into(),
        op: "greater".into(),
        value: "10".into(),
    });
    assert_eq!(cache.query(&w, &s, 5, None)?.ids.len(), 1);
    cache.entries.last_mut().unwrap().day = chrono::NaiveDate::MIN;
    cache.query(&w, &s, 5, None)?;
    assert_eq!(cache.entries.len(), 4);
    for limit in 1..20 {
        cache.query(&w, &s, limit, None)?;
    }
    assert_eq!(cache.entries.len(), 8);
    let removed = cache.query(&w, &s, 5, None)?.ids[0];
    w.collections.get_mut(&db).unwrap().records.remove(&removed);
    assert!(cache.query(&w, &s, 5, None)?.ids.is_empty());
    Ok(())
}

#[test]
fn temporary_rules_narrow_saved_groups_and_do_not_mutate_the_original() -> Result<()> {
    let (mut w, id, [a, b, c]) = fixture();
    let table = &mut w.collections.get_mut(&id).unwrap().views[0];
    table.filter_mode = FilterMode::Any;
    table.filters = ["Desk", "Lamp"]
        .map(|name| Filter {
            field: Field::Title,
            op: Operator::Is,
            value: Some(Cell::Text(name.into())),
        })
        .to_vec();
    table.move_column(Field::Title, None);
    let original = w.clone();
    let mut s = spec(id, "database");
    s.view = Some("Table".into());
    s.columns = vec!["Status".into()];
    s.filters = vec![Rule {
        property: "Budget".into(),
        op: "greater".into(),
        value: "10".into(),
    }];
    assert_eq!(rows(&w, &s)?, vec![c]);
    s.filters[0] = Rule {
        property: "Status".into(),
        op: "is".into(),
        value: "In progress".into(),
    };
    s.sorts.push(SortRule {
        property: "Budget".into(),
        descending: true,
    });
    assert_eq!(rows(&w, &s)?, vec![c, b]);
    let mut preview = view(&w, &s)?;
    assert!(preview.id.is_nil());
    assert_eq!(preview.columns.len(), 1);
    assert_eq!(w, original);
    preview.id = Id::new_v4();
    w.collections.get_mut(&id).unwrap().views.push(preview);
    w.validate()?;
    // A manually duplicated name must stay ambiguous. The UUID still targets
    // the original view even when another projection shares its label.
    assert!(rows(&w, &s).is_err());
    s.view = Some(w.collections[&id].views[0].id.to_string());
    w.pages.get_mut(&c).unwrap().trashed = true;
    assert_eq!(rows(&w, &s)?, vec![b]);
    assert!(!rows(&w, &s)?.contains(&a));
    Ok(())
}

#[test]
fn filtered_aggregates_and_invalid_inputs() -> Result<()> {
    let (w, id, _) = fixture();
    let mut s = spec(id, "metric");
    s.operation = Some("average".into());
    s.property = Some("Budget".into());
    s.filters = vec![
        Rule {
            property: "Due".into(),
            op: "today".into(),
            value: String::new(),
        },
        Rule {
            property: "Status".into(),
            op: "is_not".into(),
            value: "Done".into(),
        },
    ];
    let mut cache = Cache::default();
    let data = cache.query(&w, &s, 5, None)?;
    let measure = query::measure(data.db, &s)?;
    assert_eq!(data.calculation(measure).1, "12");
    s.filters[1].value = "Missing".into();
    assert!(rows(&w, &s).is_err());
    s.filters[1].property = "Missing".into();
    assert!(rows(&w, &s).is_err());
    s.filters[1] = Rule {
        property: "Budget".into(),
        op: "less".into(),
        value: "NaN".into(),
    };
    assert!(rows(&w, &s).is_err());
    s.filters.clear();
    s.view = Some("Missing".into());
    assert!(rows(&w, &s).is_err());
    Ok(())
}

#[test]
fn previews_fit_the_chat_and_expanded_layouts() {
    let (mut w, id, [a, b, _]) = fixture();
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut cases = Vec::new();
    for layout in [
        "Table", "List", "Board", "Gallery", "Chart", "Calendar", "Timeline",
    ] {
        let mut s = spec(id, "database");
        s.layout = Some(layout.into());
        cases.push(s);
    }
    for chart in ["bars", "line", "pie"] {
        let mut s = spec(id, "chart");
        s.layout = Some(chart.into());
        s.property = Some("Budget".into());
        s.group_by = Some("Status".into());
        cases.push(s);
    }
    cases.push(spec(id, "progress"));
    cases.push(spec(id, "metric"));
    cases.push(spec(a, "record"));
    let mut cell = spec(a, "property");
    cell.property = Some("Budget".into());
    cases.push(cell);
    let other = w.add_page("A plain note", None);
    cases.push(Spec {
        kind: "comparison".into(),
        ids: vec![a, b, other],
        ..Default::default()
    });
    let before = w.clone();
    for width in [206., 326., 680.] {
        for s in &cases {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 660.))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    let mut actions = vec![];
                    show(ui, &w, s, &mut actions).unwrap();
                    assert!(actions.is_empty());
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "Preview overflow at {width} for {s:?}: {:?}",
                        ui.min_rect()
                    );
                },
            )
            .drop_without_applying_deltas();
        }
    }
    assert_eq!(w, before);
}

#[test]
fn materialized_views_round_trip_through_workspace_validation() -> Result<()> {
    use crate::model::{Block, BlockKind};
    let (mut w, id, ids) = fixture();
    let host = w.add_page("Schedule", None);
    let db = w.collections.get_mut(&id).unwrap();
    let status = db.properties[0].id;
    let budget = db.properties[1].id;
    let done = db.properties[0].options[2].id;
    let table = &mut db.views[0];
    table.move_column(Field::Title, None);
    table.set_column_width(Field::Property(status), 225.);
    let source = table.id.to_string();
    for (layout, columns) in [
        ("Table", vec!["Name"]),
        ("List", vec!["Budget", "Name", "Status"]),
        ("Gallery", vec!["Budget"]),
        ("Board", vec!["Budget", "Status"]),
        ("Calendar", vec!["Due"]),
        ("Timeline", vec!["Due"]),
        ("Chart", vec!["Budget"]),
    ] {
        let mut s = spec(id, "database");
        s.layout = Some(layout.into());
        s.view = Some(source.clone());
        s.columns = columns.into_iter().map(String::from).collect();
        s.filters.push(Rule {
            property: status.to_string(),
            op: "is".into(),
            value: done.to_string(),
        });
        s.sorts.push(SortRule {
            property: budget.to_string(),
            descending: true,
        });
        match layout {
            "Calendar" | "Timeline" => s.property = Some("Due".into()),
            "Chart" | "Table" => {
                s.property = Some("Budget".into());
                s.operation = Some("sum".into());
                s.group_by = Some("Status".into());
            }
            _ => {}
        }
        let mut saved = view(&w, &s)?;
        assert!(saved.id.is_nil());
        saved.id = Id::new_v4();
        w.pages
            .get_mut(&host)
            .unwrap()
            .blocks
            .push(Block::of(BlockKind::DatabaseView { view: saved.id }));
        let db = w.collections.get_mut(&id).unwrap();
        assert_eq!(
            db.rows(&w.pages, &saved, &ComputedValues::default()),
            vec![ids[0]]
        );
        db.views.push(saved);
        w.validate()?;
    }
    Ok(())
}

#[test]
fn wrapping_text_and_summary_properties_changes_card_height_without_overflow() {
    let (mut w, id, [page, _, _]) = fixture();
    let db = w.collections.get_mut(&id).unwrap();
    let text = db.add_property("Details", Kind::Text);
    let summary = db.add_property("Summary", Kind::AiSummary);
    let long = Cell::Text("Long content that wraps in narrow cards.\n".repeat(8));
    db.records
        .get_mut(&page)
        .unwrap()
        .insert(text, long.clone());
    db.records.get_mut(&page).unwrap().insert(summary, long);
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let render = |w: &Workspace, field: Id| {
        let mut s = spec(id, "database");
        s.columns = vec![field.to_string()];
        let mut height = 0.;
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(288., 1700.))),
                ..Default::default()
            },
            |ui| {
                ui.set_width(288.);
                show(ui, w, &s, &mut Vec::new()).unwrap();
                assert!(ui.min_rect().width() <= 289.);
                height = ui.min_rect().height();
            },
        )
        .drop_without_applying_deltas();
        height
    };
    for field in [text, summary] {
        let clipped = render(&w, field);
        w.collections
            .get_mut(&id)
            .unwrap()
            .properties
            .iter_mut()
            .find(|p| p.id == field)
            .unwrap()
            .wrap_text = true;
        let wrapped = render(&w, field);
        assert!(
            wrapped > clipped + 65.,
            "wrapped {wrapped}, clipped {clipped}"
        );
    }
    // At sidebar width the long text is outside the compact set of fields.
    // It must not make the visible table look as tall as the expanded one.
    let expanded_height = render(&w, summary);
    let mut compact_height = 0.;
    ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(288., 1700.))),
            ..Default::default()
        },
        |ui| {
            ui.set_width(288.);
            show(ui, &w, &spec(id, "database"), &mut Vec::new()).unwrap();
            compact_height = ui.min_rect().height();
        },
    )
    .drop_without_applying_deltas();
    assert!(compact_height + 40. < expanded_height);
}
