use super::*;
use crate::model::{Block, RichText as Body};
use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

fn scheduled(app: &mut Notebook, now: NaiveDateTime) -> (Id, Route) {
    let w = &mut app.workspace;
    let page = w.add_page("Trip planner", None);
    let mut task = Block::of(BlockKind::Checklist { checked: false });
    task.text = Body::from_plain("Check the train schedule");
    let mut schedule = Schedule::at(now - TimeDelta::minutes(15));
    schedule.remind_minutes = Some(0);
    task.reminder = Some(schedule);
    w.pages.get_mut(&page).unwrap().blocks = vec![task];
    let mut db = Collection::new("Bookings");
    let field = db.add_property("Check in", PropertyKind::Date);
    let record = db.add_record(&mut w.pages, "Hotel ".repeat(50));
    let mut schedule = Schedule::at(now + TimeDelta::minutes(15));
    schedule.remind_minutes = Some(15);
    db.records
        .get_mut(&record)
        .unwrap()
        .insert(field, Value::Schedule(schedule));
    let route = Route::Record {
        collection: db.id,
        page: record,
    };
    w.collections.insert(db.id, db);
    app.reminders.refresh(0, due(w, now));
    (page, route)
}

#[test]
fn minimizing_preserves_the_queue_and_a_finished_snooze_brings_it_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("reminders.db"), None, false)?;
    let now = "2026-12-15T09:00:00".parse::<NaiveDateTime>()?;
    scheduled(&mut app, now);
    let row = app.reminders.pending[0];
    app.reminders.selected = 1;
    app.reminders.minimized = true;
    row.snooze(&mut app.workspace, now + TimeDelta::minutes(15));
    app.reminders.refresh(1, due(&app.workspace, now));
    assert_eq!(app.reminders.selected, 0);
    assert!(app.reminders.minimized);
    app.reminders
        .refresh(15, due(&app.workspace, now + TimeDelta::minutes(15)));
    assert!(!app.reminders.minimized);
    assert_eq!(
        app.reminders.pending[app.reminders.selected].block,
        row.block
    );
    Ok(())
}

#[test]
fn page_minimize_restore_open_snooze_and_dismiss_without_reflow() -> Result<()> {
    let now = "2026-12-15T09:00:00".parse::<NaiveDateTime>()?;
    for size in [vec2(320., 568.), vec2(740., 320.), vec2(1240., 780.)] {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("reminders.db"), None, false)?;
        let (page, record) = scheduled(&mut app, now);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let screen = Rect::from_min_size(Pos2::ZERO, size);
        let frame = |app: &mut Notebook, events: Vec<Event>, name: &str| {
            let out = ctx.run_ui(
                RawInput {
                    events,
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    if app.reminders.minute.is_none() {
                        app.reminders.refresh(1, due(&app.workspace, now));
                    }
                    let before = ui.available_rect_before_wrap();
                    app.reminder_card(ui, now);
                    assert_eq!(before, ui.available_rect_before_wrap());
                    app.topbar(ui);
                },
            );
            let rect = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    if node.label() != Some(name) {
                        return None;
                    }
                    let b = node.bounds()?;
                    Some(Rect::from_min_max(
                        pos2(b.x0 as f32, b.y0 as f32),
                        pos2(b.x1 as f32, b.y1 as f32),
                    ))
                });
            out.drop_without_applying_deltas();
            rect
        };
        let tap = |app: &mut Notebook, label: &str| {
            for _ in 0..2 {
                frame(app, vec![], "");
            }
            let rect =
                frame(app, vec![], label).unwrap_or_else(|| panic!("missing {label} on {size:?}"));
            assert!(screen.contains_rect(rect), "{label} on {size:?}: {rect:?}");
            if label != "Show reminders" && label != "15 minutes" {
                assert!(
                    rect.top() >= if theme::touch(&ctx) { 50. } else { 36. },
                    "{label}: {rect:?}"
                );
            }
            let pos = rect.center();
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            pressed,
                            modifiers: Modifiers::NONE,
                            button: PointerButton::Primary,
                        },
                    ],
                    "",
                );
            }
        };
        tap(&mut app, "Next reminder");
        assert_eq!(app.reminders.selected, 1);
        tap(&mut app, "Minimize reminder");
        assert!(app.reminders.minimized);
        tap(&mut app, "Show reminders");
        assert!(!app.reminders.minimized);
        tap(&mut app, "Open reminder");
        assert_eq!(app.route(), record);
        assert!(app.reminders.minimized);
        tap(&mut app, "Show reminders");
        tap(&mut app, "Dismiss reminder");
        assert_eq!(due(&app.workspace, now).len(), 1);
        tap(&mut app, "Open reminder");
        assert_eq!(app.route(), Route::Page(page));
        tap(&mut app, "Show reminders");
        tap(&mut app, "Snooze reminder");
        tap(&mut app, "15 minutes");
        assert!(due(&app.workspace, now).is_empty());
        assert_eq!(due(&app.workspace, now + TimeDelta::minutes(15)).len(), 1);
    }
    Ok(())
}
