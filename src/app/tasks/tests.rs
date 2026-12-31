use super::*;
use crate::{
    database::{PropertyKind, Value},
    model::RichText as Body,
};
use chrono::TimeDelta;

fn clock() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 8, 7)
        .unwrap()
        .and_hms_opt(9, 5, 0)
        .unwrap()
}

fn alarm(at: NaiveDateTime) -> Schedule {
    Schedule {
        remind_minutes: Some(0),
        ..Schedule::at(at)
    }
}

fn task(name: &str, checked: bool) -> Block {
    let mut b = Block::of(BlockKind::Checklist { checked });
    b.text = Body::from_plain(name);
    b
}

#[test]
fn silent_dates_survive_reopening_and_group_by_occurrence_without_notifying() -> Result<()> {
    use crate::database::Frequency;
    let now = clock();
    let mut w = Workspace::default();
    let page = w.add_page("Planner", None);
    let scheduled = |title: &str, schedule| {
        let mut b = task(title, false);
        b.reminder = Some(schedule);
        b
    };
    let mut weekly = Schedule::new(now.date() - TimeDelta::weeks(1));
    weekly.repeat = Frequency::Weekly;
    let later = now + TimeDelta::hours(3);
    w.pages.get_mut(&page).unwrap().blocks = vec![
        scheduled("Tomorrow", Schedule::at(now + TimeDelta::days(1))),
        scheduled("Afternoon", Schedule::at(later)),
        Block::in_layout(vec![scheduled("Every Friday", weekly)]),
        scheduled("Yesterday", Schedule::new(now.date() - TimeDelta::days(1))),
    ];
    w.validate()?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("tasks.sqlite3");
    Store::save_copy(&w, Some(page), &path, None)?;
    let loaded = Store::open(&path)?.1;
    let rows = entries(&loaded, now);
    assert_eq!(rows[0].group, Group::Overdue);
    assert_eq!(matching(&rows, Filter::Today, ""), [1, 2]);
    assert_eq!(rows[1].when, Some((now.date(), None)));
    assert_eq!(rows[2].when, Some((later.date(), Some(later.time()))));
    assert_eq!(rows[3].group, Group::Upcoming);
    assert!(matching(&rows, Filter::Reminders, "").is_empty());
    assert!(reminders::alerts(&loaded, now).is_empty());
    let next = entries(&loaded, now + TimeDelta::weeks(1));
    assert_eq!(
        next.iter()
            .find(|r| r.title == "Every Friday")
            .unwrap()
            .group,
        Group::Today
    );
    // Silent tasks must not make the separate notification helper reject
    // the workspace or project task details for delivery.
    Store::read_changed(&path, None, |projection| {
        assert!(projection.pages[&page].blocks.is_empty());
    })?
    .unwrap();
    Ok(())
}

#[test]
fn merges_nested_tasks_and_record_dates_and_excludes_trash() -> Result<()> {
    let now = clock();
    let mut w = Workspace::default();
    let mut db = Collection::new("Work");
    let field = db.add_property("Deadline", PropertyKind::Date);
    let record = db.add_record(&mut w.pages, "Expenses");
    db.records
        .get_mut(&record)
        .unwrap()
        .insert(field, Value::Schedule(alarm(now - TimeDelta::days(1))));
    let id = db.id;
    w.collections.insert(id, db);
    let mut nested = task("Pay\n  invoice", false);
    nested.reminder = Some(alarm(now + TimeDelta::days(1)));
    let mut completed = task("Archive", true);
    completed.reminder = Some(alarm(now));
    w.pages.get_mut(&record).unwrap().blocks = vec![Block::in_layout(vec![nested, completed])];
    let page = w.add_page("Trip", None);
    let mut today = task("", false);
    today.reminder = Some(alarm(now));
    w.pages.get_mut(&page).unwrap().blocks = vec![today, task("Pack", false), task(" ", false)];
    let child = w.add_page("Child", Some(page));
    w.pages.get_mut(&child).unwrap().blocks = vec![task("Hidden", false)];
    w.pages.get_mut(&child).unwrap().trashed = true;
    let rows = entries(&w, now);
    assert_eq!(
        rows.iter().map(|e| e.group).collect::<Vec<_>>(),
        [
            Group::Overdue,
            Group::Today,
            Group::Upcoming,
            Group::Unscheduled,
            Group::Completed
        ]
    );
    assert_eq!(matching(&rows, Filter::Reminders, "deadline expenses"), [0]);
    assert_eq!(matching(&rows, Filter::Open, "expenses invoice work"), [2]);
    assert_eq!(matching(&rows, Filter::Reminders, "DDLNE expns"), [0]);
    assert_eq!(matching(&rows, Filter::Open, "exps inovice wrk"), [2]);
    assert_eq!(rows[2].title, "Pay invoice");
    assert_eq!(rows[1].title, "Untitled task");
    assert_eq!(rows[3].title, "Pack");
    assert_eq!(matching(&rows, Filter::Today, ""), [1]);
    assert_eq!(matching(&rows, Filter::Reminders, ""), [0, 1, 2]);
    assert_eq!(matching(&rows, Filter::Completed, "archve"), [4]);
    assert!(matching(&rows, Filter::Open, "archve").is_empty());
    w.trash_records(id, &[record])?;
    assert_eq!(entries(&w, now).len(), 2);
    Ok(())
}

#[test]
fn fuzzy_results_rank_within_time_sections_and_preserve_document_order_on_ties() {
    let now = clock();
    let mut w = Workspace::default();
    let page = w.add_page("Зимние проекты", None);
    let mut upcoming = task("Print order details", false);
    upcoming.reminder = Some(alarm(now + TimeDelta::days(1)));
    w.pages.get_mut(&page).unwrap().blocks = vec![
        task("Part of today", false),
        task("Plan of day", false),
        task("Podcast B", false),
        task("Pod", false),
        task("Podcast A", false),
        task("Позвонить маме", false),
        upcoming,
    ];
    let rows = entries(&w, now);
    assert_eq!(
        matching(&rows, Filter::Open, "   "),
        (0..7).collect::<Vec<_>>()
    );
    assert_eq!(matching(&rows, Filter::Open, "pod"), [0, 4, 3, 5, 2, 1]);
    assert_eq!(matching(&rows, Filter::Open, "podacst"), [3, 5]);
    assert_eq!(matching(&rows, Filter::Open, "ЗП  ПЗВН"), [6]);
    assert!(matching(&rows, Filter::Open, "pod missing").is_empty());
    assert!(matching(&rows, Filter::Today, "pod").is_empty());
}

#[test]
fn task_changes_reach_the_original_page_and_respect_locks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("tasks.sqlite3"), None, false)?;
    let page = app.workspace.add_page("Notes", None);
    let item = task("Call", false);
    let id = item.id;
    app.workspace.pages.get_mut(&page).unwrap().blocks = vec![Block::in_layout(vec![item])];
    let now = clock();
    let apply = |app: &mut Notebook, change| {
        let rows = entries(&app.workspace, now);
        assert_eq!(rows.len(), 1);
        app.apply_task_change(&rows[0], change);
    };
    apply(&mut app, Change::Schedule(Some(alarm(now))));
    let later = now + TimeDelta::minutes(5);
    apply(&mut app, Change::Snooze(later));
    let alert = entries(&app.workspace, now)[0].alert.unwrap();
    assert!(alert.snoozed);
    assert_eq!(alert.trigger, later);
    apply(&mut app, Change::Dismiss);
    assert!(entries(&app.workspace, now)[0].alert.is_none());
    apply(&mut app, Change::Complete(true));
    let checked = |app: &Notebook| {
        app.workspace.pages[&page]
            .find_block(|b| b.id == id)
            .unwrap()
            .kind
    };
    assert_eq!(checked(&app), BlockKind::Checklist { checked: true });
    app.workspace.pages.get_mut(&page).unwrap().locked = true;
    let before = app.workspace.clone();
    apply(&mut app, Change::Complete(false));
    apply(&mut app, Change::Schedule(None));
    assert_eq!(app.workspace, before);
    app.workspace.pages.get_mut(&page).unwrap().locked = false;
    apply(&mut app, Change::Complete(false));
    assert_eq!(checked(&app), BlockKind::Checklist { checked: false });
    app.workspace.pages.get_mut(&page).unwrap().trashed = true;
    assert!(editable(&mut app.workspace, page, id).is_none());
    Ok(())
}

#[test]
fn searching_and_pressing_enter_reveals_the_task_in_its_folded_section() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("tasks.sqlite3"), None, false)?;
    let page = app.workspace.add_page("Trip", None);
    let mut heading = Block::of(BlockKind::Heading1);
    heading.folded = true;
    let target = task("Passport", false);
    let id = target.id;
    app.workspace.pages.get_mut(&page).unwrap().blocks = vec![
        heading,
        task("Tickets", false),
        target,
        task("PSPRT checklist", false),
    ];
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    app.tasks = Some(Dashboard::default());
    for events in [
        vec![],
        vec![],
        vec![egui::Event::Text("PSPRT".into())],
        vec![egui::Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }],
    ] {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |_| app.show_tasks(&ctx),
        )
        .drop_without_applying_deltas();
    }
    assert!(app.tasks.is_none());
    assert_eq!(app.tabs.items.len(), 2);
    assert_eq!(app.route(), Route::Page(page));
    assert!(!app.workspace.pages[&page].blocks[0].folded);
    assert_eq!(
        app.tabs.current().editor.selection().unwrap().focus.block,
        id
    );
    Ok(())
}

#[test]
fn empty_dashboard_fits_compact_windows_and_keeps_the_search_box_stable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("dashboard.sqlite3"), None, false)?;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    app.tasks = Some(Dashboard::default());
    for size in [
        vec2(1200., 800.),
        vec2(360., 320.),
        vec2(320., 568.),
        vec2(640., 320.),
    ] {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
        let frame = |app: &mut Notebook| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |_| app.show_tasks(&ctx),
            )
            .drop_without_applying_deltas();
        };
        let mut base = None;
        for (filter, query) in [
            (Filter::Open, ""),
            (Filter::Today, ""),
            (Filter::Reminders, ""),
            (Filter::Completed, ""),
            (Filter::Open, "not found"),
        ] {
            let tasks = app.tasks.as_mut().unwrap();
            tasks.filter = filter;
            tasks.query = query.to_owned();
            tasks.invalidate();
            for _ in 0..3 {
                frame(&mut app);
            }
            let area = ctx
                .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
                .unwrap();
            assert!(screen.contains_rect(area), "{area:?}");
            assert!(area.height() < 360., "{area:?}");
            let top = base.get_or_insert(area.top());
            assert!((area.top() - *top).abs() <= 1.);
        }
    }
    Ok(())
}

#[test]
fn dashboard_checkbox_changes_the_nested_block_without_following_the_link() -> Result<()> {
    use egui::{Event, PointerButton, RawInput};
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("tasks.sqlite3"), None, false)?;
    let initial = app.route();
    let page = app.workspace.add_page("Travel", None);
    let item = task("Book train", false);
    let id = item.id;
    app.workspace.pages.get_mut(&page).unwrap().blocks = vec![Block::in_layout(vec![item])];
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    ctx.enable_accesskit();
    app.tasks = Some(Dashboard::default());
    let frame = |app: &mut Notebook, events| {
        let out = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(480., 430.))),
                events,
                ..Default::default()
            },
            |_| app.show_tasks(&ctx),
        );
        let checkbox = out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, n)| {
                if n.label() == Some("Complete Book train") {
                    let bounds = n.bounds()?;
                    return Some(egui::pos2(
                        (bounds.x0 + bounds.x1) as f32 / 2.,
                        (bounds.y0 + bounds.y1) as f32 / 2.,
                    ));
                }
                None
            });
        out.drop_without_applying_deltas();
        checkbox
    };
    frame(&mut app, vec![]);
    let pos = frame(&mut app, vec![]).unwrap();
    for pressed in [true, false] {
        frame(
            &mut app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    assert_eq!(app.route(), initial);
    assert!(app.tasks.is_some());
    assert_eq!(
        app.workspace.pages[&page]
            .find_block(|b| b.id == id)
            .unwrap()
            .kind,
        BlockKind::Checklist { checked: true }
    );
    assert!(frame(&mut app, vec![]).is_none());
    Ok(())
}
