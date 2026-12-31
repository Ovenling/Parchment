//! Determine every trigger and condition from a single snapshot before applying
//! any action. A record made by an action cannot trigger another action in this pass.
use super::*;
use crate::database::{Collection, Field, matches_filter_at};
use chrono::NaiveTime;
use std::collections::BTreeSet;

const KEEP_RUNS: usize = 200;

/// Scheduled rules share one checkpoint across all records. Date fields use
/// independent checkpoints because each record has its own recurrence.
#[derive(Default)]
struct Batch {
    records: Vec<Option<Id>>,
    checkpoints: Vec<(Id, NaiveDateTime)>,
}

impl Rule {
    fn due(&self, key: Id, schedule: Schedule, now: NaiveDateTime) -> Option<NaiveDateTime> {
        if !schedule.valid() {
            return None;
        }
        let time = schedule
            .time
            .unwrap_or_else(|| NaiveTime::from_hms_opt(9, 0, 0).unwrap());
        let through = if time > now.time() {
            now.date().pred_opt()?
        } else {
            now.date()
        };
        // The start of the occurrence drives actions, independently of a
        // record's reminder offset and whether that alert was dismissed.
        let at = schedule.latest(through)?.and_time(time);
        (at >= self.since
            && self
                .last
                .get(&key)
                .is_none_or(|last| last.date() < at.date()))
        .then_some(at)
    }

    fn pending(
        &self,
        w: &Workspace,
        before: Option<&Workspace>,
        now: NaiveDateTime,
        tick: bool,
        hidden: &BTreeSet<Id>,
    ) -> Option<Batch> {
        if !self.enabled || now < self.since || self.validate_conditions(w).is_err() {
            return None;
        }
        let db = w.collections.get(&self.database)?;
        if w.is_hidden(db.id) {
            return None;
        }
        let old = before.and_then(|w| w.collections.get(&db.id));
        let mut batch = Batch::default();
        match self.trigger {
            Trigger::Scheduled(schedule) => {
                if !tick {
                    return None;
                }
                let at = self.due(self.id, schedule, now)?;
                batch.checkpoints.push((self.id, at));
                if self.conditions.is_empty() {
                    batch.records.push(None);
                    return Some(batch);
                }
            }
            Trigger::Created | Trigger::Changed(_) if old.is_none() => return None,
            Trigger::Changed(property) => {
                let field = db.property(property)?;
                let previous = old?.property(property)?;
                if field.kind.is_read_only() || field.kind != previous.kind || previous.archived {
                    return None;
                }
            }
            _ => {}
        }
        for (&record, cells) in &db.records {
            if hidden.contains(&record) {
                continue;
            }
            let previous = old.and_then(|db| db.records.get(&record));
            match self.trigger {
                Trigger::Created if previous.is_some() => continue,
                Trigger::Changed(field) => {
                    let Some(previous) = previous else { continue };
                    if !changed(previous.get(&field), cells.get(&field)) {
                        continue;
                    }
                }
                Trigger::Date(field) => {
                    if !tick && !changed(previous.and_then(|r| r.get(&field)), cells.get(&field)) {
                        continue;
                    }
                    let Some(at) = cells
                        .get(&field)
                        .and_then(Value::schedule)
                        .and_then(|s| self.due(record, s, now))
                    else {
                        continue;
                    };
                    // Even if the conditions don't match, the event occurred.
                    // Editing an unrelated field later must not replay it.
                    batch.checkpoints.push((record, at));
                }
                _ => {}
            }
            if self.matches(w, db, record, now) {
                batch.records.push(Some(record));
            }
        }
        Some(batch)
    }

    fn matches(&self, w: &Workspace, db: &Collection, record: Id, now: NaiveDateTime) -> bool {
        let Some(page) = w.pages.get(&record) else {
            return false;
        };
        self.conditions
            .iter()
            .all(|condition| match condition.field {
                Field::Title => matches_filter_at(
                    condition,
                    Some(&Value::Text(page.title.clone())),
                    &[],
                    now.date(),
                ),
                Field::Property(id) => db.property(id).is_some_and(|p| {
                    !p.archived
                        && matches_filter_at(
                            condition,
                            db.records[&record].get(&id),
                            &p.options,
                            now.date(),
                        )
                }),
            })
    }
}

fn changed(old: Option<&Value>, new: Option<&Value>) -> bool {
    match (old, new) {
        (Some(Value::Schedule(a)), Some(Value::Schedule(b))) => !a.same_value(*b),
        _ => old != new,
    }
}

impl Workspace {
    pub fn run_automations(
        &mut self,
        before: Option<&Workspace>,
        now: NaiveDateTime,
        tick: bool,
    ) -> usize {
        if self.library.automations.rules.is_empty() {
            return 0;
        }
        let hidden = self.hidden_pages();
        let pending: Vec<_> = self
            .library
            .automations
            .rules
            .iter()
            .enumerate()
            .filter_map(|(index, rule)| {
                Some((index, rule.pending(self, before, now, tick, &hidden)?))
            })
            .collect();
        let mut executions = 0;
        for (index, batch) in pending {
            let rule = &mut self.library.automations.rules[index];
            rule.last.extend(batch.checkpoints);
            if batch.records.is_empty() {
                continue;
            }
            let rule = rule.clone();
            for record in batch.records {
                let result = rule.execute(self, record, now);
                let run = Run {
                    rule: rule.id,
                    name: rule.name.clone(),
                    database: rule.database,
                    record,
                    at: now,
                    success: result.is_ok(),
                    message: result.unwrap_or_else(|e| format!("{e:#}")),
                };
                let history = &mut self.library.automations.history;
                history.push(run);
                history.drain(..history.len().saturating_sub(KEEP_RUNS));
                executions += 1;
            }
        }
        executions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Frequency, Operator, PropertyKind};
    use chrono::{NaiveDate, TimeDelta};

    fn start() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, 1)
            .unwrap()
            .and_hms_opt(9, 0, 0)
            .unwrap()
    }

    fn create_rule(database: Id, trigger: Trigger) -> Rule {
        let mut rule = Rule::new(database, start());
        rule.name = "Follow up".into();
        rule.trigger = trigger;
        rule.actions.push(Action::Create {
            database,
            title: "Follow up".into(),
        });
        rule
    }

    #[test]
    fn snoozing_or_dismissing_a_date_does_not_edit_the_record_or_trigger_rules() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Orders");
        let id = db.id;
        let date = db.add_property("Deadline", PropertyKind::Date);
        let edited = db.add_property("Changed", PropertyKind::Edited);
        let row = db.add_record(&mut w.pages, "Invoice");
        let mut schedule = Schedule::at(start());
        schedule.remind_minutes = Some(0);
        db.records
            .get_mut(&row)
            .unwrap()
            .insert(date, schedule.value());
        w.collections.insert(id, db);
        w.library
            .automations
            .rules
            .push(create_rule(id, Trigger::Changed(date)));
        let later = start() + TimeDelta::minutes(30);
        let mut apply = |s: Schedule| {
            let before = w.clone();
            w.collections
                .get_mut(&id)
                .unwrap()
                .records
                .get_mut(&row)
                .unwrap()
                .insert(date, s.value());
            w.track_edits(&before, later);
            let changes = w.run_automations(Some(&before), later, false);
            (
                changes,
                w.collections[&id].records[&row][&edited]
                    != before.collections[&id].records[&row][&edited],
            )
        };
        schedule.snooze = Some((start().date(), later));
        assert_eq!(apply(schedule), (0, false));
        schedule.snooze = None;
        schedule.dismissed = Some(start().date());
        assert_eq!(apply(schedule), (0, false));
        schedule.start = start().date().succ_opt().unwrap();
        assert_eq!(apply(schedule), (1, true));
    }

    #[test]
    fn creation_and_changes_apply_to_user_edits_only() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Notes");
        let id = db.id;
        let field = db.add_property("Checked", PropertyKind::Checkbox);
        let mut rule = create_rule(id, Trigger::Created);
        rule.actions.push(Action::Set {
            property: field,
            value: Some(Value::Checkbox(true)),
        });
        w.library.automations.rules.push(rule);
        w.library
            .automations
            .rules
            .push(create_rule(id, Trigger::Changed(field)));
        w.collections.insert(id, db);
        let before = w.clone();
        let first = w
            .collections
            .get_mut(&id)
            .unwrap()
            .add_record(&mut w.pages, "Original");
        assert_eq!(w.run_automations(Some(&before), start(), false), 1);
        assert_eq!(w.collections[&id].records.len(), 2);
        assert_eq!(
            w.collections[&id].records[&first][&field],
            Value::Checkbox(true)
        );
        assert_eq!(w.run_automations(None, start(), true), 0);
        let before = w.clone();
        w.collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&first)
            .unwrap()
            .remove(&field);
        assert_eq!(w.run_automations(Some(&before), start(), false), 1);
        assert_eq!(w.collections[&id].records.len(), 3);
        let before = w.clone();
        w.pages.get_mut(&first).unwrap().title = "Edited".into();
        assert_eq!(w.run_automations(Some(&before), start(), false), 0);
    }

    #[test]
    fn recurring_template_runs_only_latest_due_occurrence_after_reopening() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let seed = db.add_record(&mut w.pages, "Weekly review");
        w.collections.insert(id, db);
        let template = w.save_template(seed, "Review", false)?;
        let mut schedule = Schedule::at(start() - TimeDelta::weeks(8));
        schedule.repeat = Frequency::Weekly;
        let mut rule = create_rule(id, Trigger::Scheduled(schedule));
        rule.actions = vec![Action::Template(template)];
        w.library.automations.rules.push(rule);
        assert_eq!(w.run_automations(None, start(), true), 1);
        assert_eq!(w.pages.len(), 2);
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("scheduled.sqlite3");
        let (mut store, empty, _) = crate::storage::Store::open(&file)?;
        store.save(&empty, &w, None)?;
        drop(store);
        let (_, mut w, _) = crate::storage::Store::open(&file)?;
        assert_eq!(w.run_automations(None, start(), true), 0);
        let later = start() + TimeDelta::weeks(4) - TimeDelta::minutes(1);
        assert_eq!(w.run_automations(None, later, true), 1);
        assert_eq!(w.pages.len(), 3);
        assert_eq!(w.run_automations(None, later, true), 0);
        assert_eq!(
            w.run_automations(None, later + TimeDelta::minutes(1), true),
            1
        );
        assert_eq!(w.library.automations.history.len(), 3);
        assert!(
            w.library
                .automations
                .history
                .iter()
                .all(|r| r.success && r.record.is_none())
        );
        Ok(())
    }

    #[test]
    fn date_triggers_deduplicate_per_row_and_ignore_hidden_and_historical_dates() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let field = db.add_property("Due", PropertyKind::Date);
        let past = db.add_record(&mut w.pages, "Past");
        let hidden = db.add_record(&mut w.pages, "Hidden");
        let first = db.add_record(&mut w.pages, "First");
        let second = db.add_record(&mut w.pages, "Second");
        for record in [first, hidden, past] {
            let day = if record == past {
                start().date().pred_opt().unwrap()
            } else {
                start().date()
            };
            db.records
                .get_mut(&record)
                .unwrap()
                .insert(field, Value::Date(day));
        }
        w.pages.get_mut(&hidden).unwrap().trashed = true;
        w.collections.insert(id, db);
        w.library
            .automations
            .rules
            .push(create_rule(id, Trigger::Date(field)));
        assert_eq!(w.run_automations(None, start(), true), 1);
        assert_eq!(w.library.automations.history[0].record, Some(first));
        let old = w.clone();
        let later = start() + TimeDelta::hours(1);
        for record in [first, second] {
            w.collections
                .get_mut(&id)
                .unwrap()
                .records
                .get_mut(&record)
                .unwrap()
                .insert(field, Value::Schedule(Schedule::at(later)));
        }
        assert_eq!(w.run_automations(Some(&old), later, false), 1);
        assert_eq!(w.library.automations.history[1].record, Some(second));
        assert_eq!(w.run_automations(None, later, true), 0);
    }

    #[test]
    fn scheduled_conditions_are_anded_and_not_replayed_after_an_edit() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let id = db.id;
        let checked = db.add_property("Ready", PropertyKind::Checkbox);
        let row = db.add_record(&mut w.pages, "Meeting");
        let other = db.add_record(&mut w.pages, "Other");
        db.records
            .get_mut(&other)
            .unwrap()
            .insert(checked, Value::Checkbox(true));
        let mut schedule = Schedule::at(start());
        schedule.repeat = Frequency::Daily;
        let mut rule = create_rule(id, Trigger::Scheduled(schedule));
        rule.conditions = vec![
            Filter {
                field: Field::Title,
                op: Operator::Contains,
                value: Some(Value::Text("meet".into())),
            },
            Filter {
                field: Field::Property(checked),
                op: Operator::Is,
                value: Some(Value::Checkbox(true)),
            },
        ];
        w.collections.insert(id, db);
        w.library.automations.rules.push(rule);
        assert_eq!(w.run_automations(None, start(), true), 0);
        w.collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&row)
            .unwrap()
            .insert(checked, Value::Checkbox(true));
        assert_eq!(w.run_automations(None, start(), true), 0);
        assert_eq!(
            w.run_automations(None, start() + TimeDelta::days(1), true),
            1
        );
        assert_eq!(w.library.automations.history[0].record, Some(row));
        w.collections
            .get_mut(&id)
            .unwrap()
            .properties
            .iter_mut()
            .find(|p| p.id == checked)
            .unwrap()
            .archived = true;
        assert_eq!(
            w.run_automations(None, start() + TimeDelta::days(2), true),
            0
        );
    }

    #[test]
    fn failure_is_logged_once_while_other_rules_still_run() {
        let mut w = Workspace::default();
        let db = Collection::new("Tasks");
        let id = db.id;
        w.collections.insert(id, db);
        let trigger = Trigger::Scheduled(Schedule::at(start()));
        let mut bad = create_rule(id, trigger.clone());
        bad.actions.push(Action::Template(new_id()));
        w.library.automations.rules = vec![bad, create_rule(id, trigger)];
        assert_eq!(w.run_automations(None, start(), true), 2);
        assert_eq!(w.collections[&id].records.len(), 1);
        let history = &w.library.automations.history;
        assert!(!history[0].success);
        assert!(history[1].success);
        assert_eq!(w.run_automations(None, start(), true), 0);
    }
}
