use super::*;
use egui::{Modifiers, PointerButton, RawInput};

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        modifiers,
        pressed: true,
        physical_key: None,
        repeat: false,
    }
}

struct Table {
    ctx: egui::Context,
    workspace: Workspace,
    database: Id,
    amount: Id,
    rows: [Id; 4],
    key: egui::Id,
    width: f32,
}

impl Table {
    fn new() -> Self {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Stock");
        db.views[0].sorts.clear();
        let database = db.id;
        let amount = db.add_property("Count", PropertyKind::Number);
        let rows = ["Tea", "Coffee", "Milk", "Cocoa"]
            .map(|name| db.add_record(&mut workspace.pages, name));
        for (i, row) in rows.iter().enumerate() {
            workspace.pages.get_mut(row).unwrap().position = i as i64;
            db.records
                .get_mut(row)
                .unwrap()
                .insert(amount, Value::Number((i + 1) as f64));
        }
        workspace.collections.insert(database, db);
        let mut table = Self {
            ctx,
            workspace,
            database,
            amount,
            rows,
            key: egui::Id::NULL,
            width: 760.0,
        };
        table.frame(vec![]);
        table
    }

    fn frame(&mut self, events: Vec<Event>) -> Option<String> {
        let ctx = self.ctx.clone();
        let targets = RelationTargets::from_workspace(&self.workspace, self.database);
        let mut computed = ComputedValues::default();
        let output = ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(self.width);
                self.key = ui.make_persistent_id("grid");
                let db = self.workspace.collections.get_mut(&self.database).unwrap();
                let view = db.views[0].clone();
                let ids = db.rows(&self.workspace.pages, &view, &computed);
                let groups = grouping::Groups::new(ui, db, &view, &ids);
                let mut record = RecordSelection::default();
                let grid = columns::table(
                    ui,
                    &view,
                    TableData {
                        groups: groups.as_ref(),
                        cache: &mut columns::Cache::default(),
                        workspace: &mut self.workspace,
                        collection: self.database,
                        computed: &mut computed,
                        relation_targets: &targets,
                        panel: &mut None,
                    },
                    &ids,
                    272.0,
                    &mut record,
                );
                assert!(record.open.is_none(), "Selecting must not open a record");
                grid.finish(
                    ui,
                    &mut self.workspace,
                    self.database,
                    &view,
                    groups.as_ref().map_or(ids.as_slice(), |g| g.ids.as_slice()),
                    &targets,
                );
                assert!(
                    ui.min_rect().width() <= self.width + 1.0,
                    "{}",
                    ui.min_rect().width()
                );
            },
        );
        let copied = output.platform_output.commands.iter().find_map(|cmd| {
            if let egui::OutputCommand::CopyText(text) = cmd {
                Some(text.clone())
            } else {
                None
            }
        });
        output.drop_without_applying_deltas();
        copied
    }

    fn state(&self) -> State {
        self.ctx
            .memory_mut(|m| m.caches.cache::<Cache>().get(&self.key).cloned().unwrap())
    }

    fn line(&self, row: Option<Id>) -> Pos2 {
        self.ctx
            .read_response(self.key.with(("select-row", row)))
            .unwrap()
            .rect
            .center()
    }

    fn pointer(&mut self, pos: Pos2, pressed: bool, modifiers: Modifiers) {
        self.frame(vec![
            Event::ModifiersChanged(modifiers),
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers,
            },
        ]);
    }

    fn click(&mut self, pos: Pos2, modifiers: Modifiers) {
        self.pointer(pos, true, modifiers);
        self.pointer(pos, false, modifiers);
    }

    fn amount(&self, row: Id) -> Option<&Value> {
        self.workspace.collections[&self.database].records[&row].get(&self.amount)
    }
}

#[test]
fn wrapped_cells_edit_multiple_lines_and_keep_spreadsheet_hits_aligned() {
    let mut t = Table::new();
    let [a, b, c, _] = t.rows;
    t.workspace
        .change_property_type(t.database, t.amount, PropertyKind::Text, None)
        .unwrap();
    let db = t.workspace.collections.get_mut(&t.database).unwrap();
    db.properties
        .iter_mut()
        .find(|p| p.id == t.amount)
        .unwrap()
        .wrap_text = true;
    t.frame(vec![]);
    t.frame(vec![]);
    let at = t.line(Some(a)) + vec2(645., 0.);
    t.click(at, Modifiers::NONE);
    t.frame(vec![
        key(Key::A, Modifiers::COMMAND),
        Event::Paste("First\nSecond".into()),
    ]);
    t.frame(vec![
        key(Key::Enter, Modifiers::SHIFT),
        Event::Text("Third".into()),
    ]);
    t.frame(vec![key(Key::Enter, Modifiers::NONE)]);
    t.frame(vec![]);
    assert_eq!(
        t.amount(a),
        Some(&Value::Text("First\nSecond\nThird".into()))
    );
    assert_eq!(t.amount(b), Some(&Value::Text("2".into())));
    assert!(t.line(Some(b)).y - t.line(Some(a)).y > ROW_HEIGHT + 10.);
    let start = t.line(Some(b)) + vec2(645., 0.);
    let end = t.line(Some(c)) + vec2(645., 0.);
    t.pointer(start, true, Modifiers::NONE);
    t.frame(vec![Event::PointerMoved(end)]);
    t.pointer(end, false, Modifiers::NONE);
    assert!(matches!(t.state().pick, Pick::Cells(r) if r.rows == [b, c]));
    assert_eq!(t.frame(vec![Event::Copy]).as_deref(), Some("2\n3"));
}

#[test]
fn wrapped_summaries_expand_when_narrow_and_collapse_when_wrapping_is_off() {
    let mut t = Table::new();
    let [a, b, ..] = t.rows;
    let db = t.workspace.collections.get_mut(&t.database).unwrap();
    let field = db.add_property("Summary", PropertyKind::AiSummary);
    db.views[0].set_column_width(Field::Property(field), 128.);
    db.records.get_mut(&a).unwrap().insert(
        field,
        Value::Text("Long enough to wrap but short enough for one wide column.".into()),
    );
    db.properties.last_mut().unwrap().wrap_text = true;
    let spacing = |t: &mut Table| {
        t.frame(vec![]);
        t.frame(vec![]);
        t.line(Some(b)).y - t.line(Some(a)).y
    };
    let narrow = spacing(&mut t);
    assert!(narrow > ROW_HEIGHT);
    t.workspace.collections.get_mut(&t.database).unwrap().views[0]
        .set_column_width(Field::Property(field), 540.);
    assert!(spacing(&mut t) < narrow);
    let db = t.workspace.collections.get_mut(&t.database).unwrap();
    db.views[0].set_column_width(Field::Property(field), 128.);
    db.properties.last_mut().unwrap().wrap_text = false;
    assert_eq!(spacing(&mut t), ROW_HEIGHT);
}

#[test]
fn copy_all_includes_computed_rows_beyond_the_viewport() {
    let mut table = Table::new();
    let db = table
        .workspace
        .collections
        .get_mut(&table.database)
        .unwrap();
    db.add_property("Calculated", PropertyKind::Formula);
    db.properties.last_mut().unwrap().formula =
        Some(crate::database::formula::Formula::parse("2*3", |_| unreachable!()).unwrap());
    for i in 0..100 {
        db.add_record(&mut table.workspace.pages, format!("Item {i}"));
    }
    table.frame(vec![]);
    table.frame(vec![]);
    table.click(table.line(None), Modifiers::NONE);
    let copied = table.frame(vec![Event::Copy]).unwrap();
    assert_eq!(copied.lines().count(), 104);
    assert!(copied.lines().all(|line| line.ends_with("\t6")));
}

#[test]
fn spreadsheet_gestures_skip_group_headers_and_follow_the_displayed_order() {
    let mut t = Table::new();
    let [a, b, c, d] = t.rows;
    let db = t.workspace.collections.get_mut(&t.database).unwrap();
    let status = db.properties[0].id;
    let [first, second] = [0, 1].map(|i| db.properties[0].options[i].id);
    for (row, choice) in [(a, second), (b, first), (c, second), (d, first)] {
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(status, Value::Select(choice));
    }
    db.views[0].section_by = Some(status);
    // The first pass lays out the headers. read_response reports the
    // preceding frame's rectangles until the next interaction pass.
    t.frame(vec![]);
    t.frame(vec![]);
    let start = t.line(Some(d)) + vec2(645.0, 0.0);
    let end = t.line(Some(a)) + vec2(645.0, 0.0);
    t.pointer(start, true, Modifiers::NONE);
    assert_eq!(
        t.state().press.map(|cell| cell.row),
        Some(d),
        "{start:?} {end:?}"
    );
    t.frame(vec![Event::PointerMoved(end)]);
    assert!(
        matches!(t.state().pick,Pick::Cells(ref r) if r.rows==[d,a]),
        "drag {start:?} {end:?} now {:?}",
        t.line(Some(a))
    );
    t.pointer(end, false, Modifiers::NONE);
    assert!(
        matches!(t.state().pick,Pick::Cells(ref r) if r.rows==[d,a]),
        "release {start:?} {end:?} now {:?}",
        t.line(Some(a))
    );
    assert!(t.ctx.memory(|m| m.has_focus(t.key)), "grid lost focus");
    assert_eq!(t.frame(vec![Event::Copy]).as_deref(), Some("4\n1"));
    t.frame(vec![Event::Paste("29\n53".into())]);
    assert_eq!(t.amount(d), Some(&Value::Number(29.0)));
    assert_eq!(t.amount(a), Some(&Value::Number(53.0)));
    assert_eq!(t.amount(b), Some(&Value::Number(2.0)));
}

#[test]
fn row_selection_ranges_follow_visible_records_and_confirm_before_trash() {
    let mut t = Table::new();
    let [a, b, c, d] = t.rows;
    t.click(t.line(Some(a)), Modifiers::NONE);
    t.click(t.line(Some(c)), Modifiers::SHIFT);
    assert!(matches!(t.state().pick, Pick::Rows{ids,..} if ids == BTreeSet::from([a,b,c])));
    t.workspace.pages.get_mut(&b).unwrap().trashed = true;
    t.frame(vec![]);
    assert!(matches!(t.state().pick, Pick::Rows{ids,..} if ids == BTreeSet::from([a,c])));
    t.click(t.line(None), Modifiers::NONE);
    assert!(matches!(t.state().pick, Pick::Rows{ids,..} if ids == BTreeSet::from([a,c,d])));
    t.frame(vec![key(Key::Delete, Modifiers::NONE)]);
    assert!(t.state().confirming);
    t.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(!t.state().confirming);
    assert!(!t.workspace.pages[&a].trashed);
    t.width = 235.0;
    t.frame(vec![]);
    t.click(t.line(None), Modifiers::NONE);
    assert!(matches!(t.state().pick, Pick::None));
}

#[test]
fn drag_across_editors_copy_paste_extend_fill_and_escape() {
    let mut t = Table::new();
    let [a, b, c, d] = t.rows;
    let start = t.line(Some(a)) + vec2(88.0, 0.0);
    let end = t.line(Some(b)) + vec2(365.0, 0.0);
    t.pointer(start, true, Modifiers::NONE);
    t.frame(vec![Event::PointerMoved(end)]);
    t.pointer(end, false, Modifiers::NONE);
    assert!(matches!(t.state().pick, Pick::Cells(r) if r.rows == [a,b] && r.fields.len() == 2));
    let before = t.workspace.clone();
    t.frame(vec![Event::Paste("A\tDone\nB\tunknown".into())]);
    assert_eq!(t.workspace, before);
    assert!(t.state().error.is_some());
    t.frame(vec![Event::Paste("A\tDone\nB\tTo do".into())]);
    assert_eq!(
        t.frame(vec![Event::Copy]).as_deref(),
        Some("A\tDone\nB\tTo do")
    );
    t.frame(vec![key(Key::ArrowDown, Modifiers::SHIFT)]);
    t.frame(vec![key(Key::D, Modifiers::COMMAND)]);
    assert_eq!(t.workspace.pages[&c].title, "A");
    assert_eq!(t.workspace.pages[&d].title, "Cocoa");
    t.frame(vec![key(Key::Escape, Modifiers::NONE)]);
    assert!(matches!(t.state().pick, Pick::None));
}

#[test]
fn inline_paste_of_a_column_routes_to_grid_but_normal_text_keeps_its_editor() {
    let mut t = Table::new();
    let [a, b, c, _] = t.rows;
    let at = t.line(Some(a)) + vec2(645.0, 0.0);
    t.click(at, Modifiers::NONE);
    t.frame(vec![
        key(Key::A, Modifiers::COMMAND),
        Event::Paste("19".into()),
    ]);
    assert_eq!(t.amount(a), Some(&Value::Number(19.0)));
    assert!(matches!(t.state().pick, Pick::None));
    t.frame(vec![Event::Paste("50\r\n90\r\n".into())]);
    assert_eq!(t.amount(a), Some(&Value::Number(50.0)));
    assert_eq!(t.amount(b), Some(&Value::Number(90.0)));
    assert_eq!(t.amount(c), Some(&Value::Number(3.0)));
    t.click(t.line(Some(c)) + vec2(645.0, 0.0), Modifiers::SHIFT);
    t.frame(vec![key(Key::Delete, Modifiers::NONE)]);
    assert_eq!((t.amount(a), t.amount(b), t.amount(c)), (None, None, None));
}

#[test]
fn a_range_cannot_expand_over_newly_visible_or_reordered_rows() {
    let mut t = Table::new();
    let [a, b, c, _] = t.rows;
    t.workspace.pages.get_mut(&b).unwrap().trashed = true;
    t.frame(vec![]);
    t.click(t.line(Some(a)) + vec2(94.0, 0.0), Modifiers::SHIFT);
    t.click(t.line(Some(c)) + vec2(94.0, 0.0), Modifiers::SHIFT);
    assert!(matches!(t.state().pick, Pick::Cells(r) if r.rows == [a,c]));
    t.workspace.pages.get_mut(&b).unwrap().trashed = false;
    t.frame(vec![key(Key::Delete, Modifiers::NONE)]);
    assert!(matches!(t.state().pick, Pick::None));
    assert_eq!(t.workspace.pages[&b].title, "Coffee");
}
