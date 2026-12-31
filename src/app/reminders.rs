//! One pending occurrence per source, shared by the dashboard, the in-app
//! card and the desktop notifier. Dates and deadlines use local wall time.
use super::*;
use crate::database::{PropertyKind, Schedule, Value};
use chrono::{Local, NaiveDate, NaiveDateTime, TimeDelta, Timelike};

#[cfg(any(target_os = "android", test))]
pub(super) mod android;
mod card;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Alert {
    pub(super) page: Id,
    pub(super) collection: Option<Id>,
    pub(super) field: Option<Id>,
    pub(super) block: Option<Id>,
    pub(super) occurrence: NaiveDate,
    pub(super) trigger: NaiveDateTime,
    pub(super) snoozed: bool,
}

pub(super) fn alerts(w: &Workspace, now: NaiveDateTime) -> Vec<Alert> {
    let mut alerts = Vec::new();
    visit_alerts(w, now, |alert, _| alerts.push(alert));
    alerts.sort_by_key(|a| a.trigger);
    alerts
}

/// Visit both pending and future reminders with their original schedules.
/// All consumers share the same visibility and completion rules.
pub(super) fn visit_alerts(
    w: &Workspace,
    now: NaiveDateTime,
    mut visit: impl FnMut(Alert, Schedule),
) {
    let hidden = w.hidden_pages();
    let mut add = |page, collection, field, block, schedule: Schedule| {
        if let Some((occurrence, trigger)) = schedule.next_alert(now) {
            visit(
                Alert {
                    page,
                    collection,
                    field,
                    block,
                    occurrence,
                    trigger,
                    snoozed: trigger > now && schedule.snooze == Some((occurrence, trigger)),
                },
                schedule,
            );
        }
    };
    for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
        for p in db
            .properties
            .iter()
            .filter(|p| p.kind == PropertyKind::Date && !p.archived)
        {
            for (&page, cells) in &db.records {
                if let Some(Value::Schedule(s)) = cells.get(&p.id)
                    && !hidden.contains(&page)
                {
                    add(page, Some(db.id), Some(p.id), None, *s);
                }
            }
        }
    }
    for page in w.pages.values().filter(|page| !hidden.contains(&page.id)) {
        page.visit_blocks(&mut |b| {
            if matches!(b.kind, BlockKind::Checklist { checked: false })
                && let Some(s) = b.reminder
            {
                add(page.id, None, None, Some(b.id), s);
            }
        });
    }
}

pub(super) fn due(w: &Workspace, now: NaiveDateTime) -> Vec<Alert> {
    let mut pending = alerts(w, now);
    pending.truncate(pending.partition_point(|a| a.trigger <= now));
    pending
}

impl Alert {
    fn source_key(self) -> String {
        // A task can move between pages without triggering a second notification.
        match self.block {
            Some(task) => format!("task/{task}"),
            None => format!("record/{}/{}", self.page, self.field.unwrap()),
        }
    }

    pub(super) fn key(self) -> String {
        format!("{}/{}/{}", self.source_key(), self.occurrence, self.trigger)
    }

    pub(super) fn title(self, w: &Workspace) -> String {
        let Some(page) = w.pages.get(&self.page) else {
            return "Reminder".into();
        };
        if let Some(id) = self.block
            && let Some(block) = page.find_block(|b| b.id == id)
        {
            let title = block
                .text
                .plain()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            return if title.is_empty() {
                "Untitled task".into()
            } else {
                title
            };
        }
        page.display_title().to_owned()
    }

    fn source(self, w: &Workspace) -> String {
        if let Some(db) = self.collection.and_then(|id| w.collections.get(&id))
            && let Some(property) = self.field.and_then(|field| db.property(field))
        {
            format!("{} · {}", db.name, property.name)
        } else {
            w.item_name(self.page).to_owned()
        }
    }

    pub(super) fn detail(self, w: &Workspace) -> String {
        let source = self.source(w);
        let time = self
            .schedule(w)
            .and_then(|s| s.time)
            .map(|t| format!(" {}", t.format("%H:%M")))
            .unwrap_or_default();
        format!("{source} · {}{time}", self.occurrence.format("%b %-d, %Y"))
    }

    pub(super) fn schedule(self, w: &Workspace) -> Option<Schedule> {
        if let Some(id) = self.block {
            w.pages
                .get(&self.page)?
                .find_block(|b| b.id == id)?
                .reminder
        } else {
            w.collections
                .get(&self.collection?)?
                .records
                .get(&self.page)?
                .get(&self.field?)?
                .schedule()
        }
    }

    fn current(self, w: &mut Workspace) -> Option<&mut Schedule> {
        let schedule = if let Some(id) = self.block {
            w.pages
                .get_mut(&self.page)?
                .containing(id)?
                .blocks
                .iter_mut()
                .find(|b| b.id == id && matches!(b.kind, BlockKind::Checklist { checked: false }))?
                .reminder
                .as_mut()?
        } else {
            let db = w.collections.get_mut(&self.collection?)?;
            let Value::Schedule(s) = db.records.get_mut(&self.page)?.get_mut(&self.field?)? else {
                return None;
            };
            s
        };
        // Ignore an action on a stale alert after its date or snooze changed.
        (schedule.next_alert(self.trigger) == Some((self.occurrence, self.trigger)))
            .then_some(schedule)
    }

    pub(super) fn dismiss(self, w: &mut Workspace) {
        if let Some(s) = self.current(w) {
            s.dismissed = Some(self.occurrence);
            s.snooze = None;
        }
    }

    pub(super) fn snooze(self, w: &mut Workspace, until: NaiveDateTime) {
        if until > self.trigger
            && let Some(s) = self.current(w)
        {
            s.snooze = Some((self.occurrence, until));
        }
    }
}

pub(super) fn snooze_button(ui: &mut Ui, now: NaiveDateTime) -> Option<NaiveDateTime> {
    let button = dialog::icon_button(ui, Icon::Glyph("alarm-clock"), "Snooze reminder", true);
    snooze_menu(&button, egui::Popup::default_response_id(&button), now)
}

fn snooze_menu(button: &egui::Response, id: egui::Id, now: NaiveDateTime) -> Option<NaiveDateTime> {
    let mut until = None;
    egui::Popup::menu(button)
        .id(id)
        .style(menu::style)
        .gap(3.)
        .show(|ui| {
            menu::prepare(ui);
            egui::ScrollArea::vertical()
                .max_height((ui.ctx().content_rect().height() - 80.).max(60.))
                .auto_shrink([true, true])
                .show(ui, |ui| {
                    let minute = now.date().and_hms_opt(now.hour(), now.minute(), 0).unwrap();
                    for (delay, label) in [
                        (5, "5 minutes"),
                        (15, "15 minutes"),
                        (30, "30 minutes"),
                        (60, "1 hour"),
                    ] {
                        if menu::action(ui, Icon::Glyph("clock"), label).clicked() {
                            until = minute.checked_add_signed(TimeDelta::minutes(delay));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if menu::action(ui, Icon::Calendar, "Tomorrow at 09:00").clicked() {
                        until = now.date().succ_opt().and_then(|d| d.and_hms_opt(9, 0, 0));
                        ui.close();
                    }
                });
        });
    until
}

#[derive(Default)]
pub(super) struct Reminders {
    pub(super) minute: Option<i64>,
    pending: Vec<Alert>,
    selected: usize,
    minimized: bool,
}

impl Reminders {
    fn refresh(&mut self, minute: i64, pending: Vec<Alert>) {
        self.minute = Some(minute);
        if pending == self.pending {
            return;
        }
        // Keep the current occurrence when another item is completed.
        // A new occurrence (including a finished snooze) reopens a
        // minimized card. Moving a task to another page does not.
        let current = self.pending.get(self.selected).map(|alert| alert.key());
        let arrived = self
            .minimized
            .then(|| {
                let old: BTreeSet<_> = self.pending.iter().map(|alert| alert.key()).collect();
                pending.iter().position(|alert| !old.contains(&alert.key()))
            })
            .flatten();
        self.selected = arrived
            .or_else(|| {
                let key = current?;
                pending.iter().position(|a| a.key() == key)
            })
            .unwrap_or_else(|| self.selected.min(pending.len().saturating_sub(1)));
        self.minimized &= arrived.is_none() && !pending.is_empty();
        self.pending = pending;
    }
}

impl Notebook {
    pub(super) fn show_reminders(&mut self, ui: &mut Ui) {
        #[cfg(target_os = "android")]
        self.refresh_android_reminders();
        let now = Local::now();
        let minute = now.timestamp().div_euclid(60);
        ui.ctx()
            .request_repaint_after(Duration::from_secs(u64::from(60 - now.second())));
        if self.reminders.minute != Some(minute) {
            let pending = due(&self.workspace, now.naive_local());
            if !pending.is_empty() && pending != self.reminders.pending && !ui.input(|i| i.focused)
            {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                        egui::UserAttentionType::Informational,
                    ));
            }
            self.play_reminders(&pending, now.naive_local());
            self.reminders.refresh(minute, pending);
        }
        self.reminder_card(ui, now.naive_local());
    }

    fn reminder_card(&mut self, ui: &mut Ui, now: NaiveDateTime) {
        let Some(&item) = self.reminders.pending.get(self.reminders.selected) else {
            return;
        };
        let count = self.reminders.pending.len();
        if self.reminders.minimized
            || self.mobile_sheet.is_some()
            || !self.room_for_reminder(ui.ctx())
        {
            return;
        }
        match card::show(
            ui,
            &self.workspace,
            item,
            self.reminders.selected,
            count,
            now,
        ) {
            None => return,
            Some(card::Action::Select(index)) => self.reminders.selected = index,
            Some(card::Action::Minimize) => self.reminders.minimized = true,
            Some(card::Action::Snooze(until)) => {
                item.snooze(&mut self.workspace, until);
                self.reminders.minute = None;
            }
            Some(card::Action::Dismiss) => {
                item.dismiss(&mut self.workspace);
                self.reminders.minute = None;
            }
            Some(card::Action::Open) => {
                self.reminders.minimized = true;
                if let Some(block) = item.block {
                    self.follow_block(block, None);
                } else if let (Some(collection), Some(field)) = (item.collection, item.field) {
                    self.navigate(Route::Record {
                        collection,
                        page: item.page,
                    });
                    self.tabs
                        .current_mut()
                        .databases
                        .reveal_property(item.page, field);
                }
            }
        }
        ui.ctx().request_repaint();
    }
}

#[test]
fn overdue_occurrences_survive_reopening_skip_trash_and_disappear_when_dismissed() -> Result<()> {
    use crate::database::Schedule;
    let mut w = Workspace::default();
    let mut db = Collection::new("Records");
    let id = db.id;
    let date = db.add_property("Next", PropertyKind::Date);
    let page = db.add_record(&mut w.pages, "Follow up");
    let value = Schedule::parse("2026-12-15 08:30 · Weekly · remind 60m").unwrap();
    db.records.get_mut(&page).unwrap().insert(date, value);
    w.collections.insert(id, db);
    let at = NaiveDate::from_ymd_opt(2026, 12, 15)
        .unwrap()
        .and_hms_opt(7, 30, 0)
        .unwrap();
    assert!(due(&w, at - chrono::TimeDelta::seconds(1)).is_empty());
    let first = due(&w, at)[0];
    first.dismiss(&mut w);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("reminders");
    let (mut store, empty, _) = Store::open(&file)?;
    store.save(&empty, &w, None)?;
    let mut loaded = Store::open(&file)?.1;
    assert!(due(&loaded, at).is_empty());
    let next = at + chrono::TimeDelta::weeks(1);
    assert_eq!(due(&loaded, next).len(), 1);
    loaded.trash_records(id, &[page])?;
    assert!(due(&loaded, next).is_empty());
    Ok(())
}

#[test]
fn snoozes_survive_reopening_and_stale_actions_do_not_dismiss_a_new_trigger() -> Result<()> {
    use crate::model::{Block, RichText};
    let mut w = Workspace::default();
    let mut db = Collection::new("Orders");
    let field = db.add_property("Delivery", PropertyKind::Date);
    let row = db.add_record(&mut w.pages, "Coffee");
    let date = Schedule::parse("2027-12-15 12:00 · remind 15m").unwrap();
    let s = date.schedule().unwrap();
    let at = s.start.and_hms_opt(11, 45, 0).unwrap();
    db.records.get_mut(&row).unwrap().insert(field, date);
    w.collections.insert(db.id, db);
    let page = w.add_page("Planner", None);
    let mut task = Block::of(BlockKind::Checklist { checked: false });
    task.text = RichText::from_plain("Order beans");
    task.reminder = Some(s);
    let mut nested = task.clone();
    nested.id = crate::model::new_id();
    w.pages.get_mut(&page).unwrap().blocks = vec![task, Block::in_layout(vec![nested])];
    let pending = due(&w, at);
    assert_eq!(pending.len(), 3);
    assert_eq!(
        pending
            .iter()
            .map(|a| a.key())
            .collect::<BTreeSet<_>>()
            .len(),
        3
    );
    let later = at + TimeDelta::minutes(15);
    for &alert in &pending {
        alert.snooze(&mut w, later);
        alert.dismiss(&mut w);
    }
    assert!(due(&w, at).is_empty());
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("snoozed.sqlite3");
    Store::save_copy(&w, Some(page), &file, None)?;
    let (_, mut loaded, _) = Store::open(&file)?;
    assert_eq!(loaded, w);
    let snoozed = alerts(&loaded, at);
    assert_eq!(snoozed.len(), 3);
    assert!(snoozed.iter().all(|a| a.snoozed && a.trigger == later));
    assert!(due(&loaded, later - TimeDelta::seconds(1)).is_empty());
    let triggered = due(&loaded, later);
    assert_eq!(triggered.len(), 3);
    for (original, alert) in pending.iter().zip(triggered) {
        assert_ne!(alert.key(), original.key());
        assert!(!alert.snoozed);
        alert.dismiss(&mut loaded);
    }
    assert!(alerts(&loaded, later).is_empty());
    loaded.validate()
}
