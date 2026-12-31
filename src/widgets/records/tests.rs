use super::*;
use crate::{
    database::PropertyKind,
    widgets::test_ui::{click, frame},
};

fn sample() -> (Workspace, Comparison) {
    let mut w = Workspace::default();
    let mut db = Collection::new("Book cloth");
    let price = db.add_property("Price", PropertyKind::Number);
    let finish = db.add_property("Finish", PropertyKind::Text);
    let a = db.add_record(&mut w.pages, "Moss linen");
    let b = db.add_record(&mut w.pages, "Indigo cotton");
    for (id, value) in [(a, 6.), (b, 5.)] {
        let row = db.records.get_mut(&id).unwrap();
        row.insert(price, Value::Number(value));
        row.insert(finish, Value::Text("Natural".into()));
    }
    let state = Comparison {
        database: Some(db.id),
        records: vec![b, a],
        differences_only: true,
    };
    w.collections.insert(db.id, db);
    (w, state)
}

#[test]
fn only_differences_follow_values_and_never_expose_trash() {
    let (mut w, state) = sample();
    let data = matrix(&w, &state).unwrap();
    assert_eq!(data.records, state.records);
    assert_eq!(data.rows.len(), 1);
    assert_eq!(data.rows[0].values, ["5", "6"]);
    assert_eq!(data.rows[0].minimum, Some(0));
    let db = w.collections.get_mut(&state.database.unwrap()).unwrap();
    let field = db.properties[1].id;
    db.records
        .get_mut(&state.records[0])
        .unwrap()
        .insert(field, Value::Number(6.));
    assert!(matrix(&w, &state).unwrap().rows.is_empty());
    w.pages.get_mut(&state.records[0]).unwrap().trashed = true;
    assert_eq!(matrix(&w, &state).unwrap().records, [state.records[1]]);
    w.library.trashed_databases.insert(state.database.unwrap());
    assert!(matrix(&w, &state).is_none());
}

#[test]
fn compare_controls_fit_panes_and_respect_page_locks() {
    let (w, mut state) = sample();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::configure(&ctx);
    let mut run = |events, width, locked| {
        frame(&ctx, events, |ui| {
            ui.set_width(width);
            show(ui, &mut state, &w, locked);
            assert!(
                ui.min_rect().width() <= width + 1.,
                "overflow at {width} {:?}",
                ui.min_rect()
            );
        })
    };
    for width in [145., 176., 220., 320., 430., 510., 780.] {
        let locked = run(vec![], width, true);
        assert!(!locked.contains_key("Choose records"));
        run(vec![], width, false);
    }
    let controls = run(vec![], 780., false);
    for events in click(controls["Differences only"].center()) {
        run(events, 780., false);
    }
    assert!(!state.differences_only);
}
