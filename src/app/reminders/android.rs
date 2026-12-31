//! Android can wake just the broadcast receiver, without an activity or
//! editor. Keep recurrence calculations in the shared model.
use super::*;
use sha2::{Digest, Sha256};

#[derive(serde::Serialize, serde::Deserialize)]
pub(in crate::app) struct Queue(Vec<(String, Schedule)>);

#[derive(serde::Serialize)]
pub(in crate::app) struct Plan {
    next: Option<NaiveDateTime>,
    due: BTreeSet<String>,
    fresh: usize,
}

impl Queue {
    pub(in crate::app) fn snapshot(workspace: &Workspace, now: NaiveDateTime) -> Self {
        let mut entries = Vec::new();
        visit_alerts(workspace, now, |alert, schedule| {
            // A stable, opaque source distinguishes simultaneous reminders.
            // Never include titles, page paths or raw task/record identifiers.
            let key = format!("{:x}", Sha256::digest(alert.source_key()));
            entries.push((key, schedule));
        });
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Self(entries)
    }

    pub(in crate::app) fn plan(&self, now: NaiveDateTime, sent: &BTreeSet<String>) -> Plan {
        let mut due = BTreeSet::new();
        let mut next = None;
        for (key, schedule) in &self.0 {
            let Some((occurrence, trigger)) = schedule.next_alert(now) else {
                continue;
            };
            let future = if trigger > now {
                trigger
            } else {
                due.insert(format!("{key}/{occurrence}/{trigger}"));
                // Look past this occurrence on a copy. A system notification
                // must never dismiss a card or write to the user's workspace.
                let later = Schedule {
                    dismissed: Some(occurrence),
                    ..*schedule
                };
                let Some((_, future)) = later.next_alert(now) else {
                    continue;
                };
                future
            };
            next = Some(next.map_or(future, |at: NaiveDateTime| at.min(future)));
        }
        let fresh = due.difference(sent).count();
        Plan { next, due, fresh }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::Frequency, model::Block};

    #[test]
    fn android_queue_is_private_filters_inactive_tasks_and_advances_repeats() -> Result<()> {
        let at: NaiveDateTime = "2028-01-31T08:30:00".parse()?;
        let mut w = Workspace::default();
        let page = w.add_page("Private page", None);
        let mut active = Block::of(BlockKind::Checklist { checked: false });
        active.text = crate::model::RichText::from_plain("Private task");
        let schedule = Schedule {
            repeat: Frequency::Monthly,
            remind_minutes: Some(30),
            ..Schedule::new(at.date())
        };
        active.reminder = Some(schedule);
        let mut silent = Block::of(BlockKind::Checklist { checked: false });
        silent.reminder = Some(Schedule::at(at));
        let mut done = Block::of(BlockKind::Checklist { checked: true });
        done.reminder = Some(schedule);
        let task = active.id;
        w.pages.get_mut(&page).unwrap().blocks = vec![Block::in_layout(vec![active, silent, done])];
        let before = at - TimeDelta::minutes(1);
        let encoded = serde_json::to_string(&Queue::snapshot(&w, before))?;
        assert!(!encoded.contains("Private"));
        assert!(!encoded.contains(&page.to_string()));
        assert!(!encoded.contains(&task.to_string()));
        let queue: Queue = serde_json::from_str(&encoded)?;
        assert_eq!(queue.0.len(), 1);
        let empty = BTreeSet::new();
        assert_eq!(queue.plan(before, &empty).next, Some(at));
        let first = queue.plan(at, &empty);
        assert_eq!(first.fresh, 1);
        assert_eq!(first.next, Some("2028-02-29T08:30:00".parse()?));
        assert_eq!(queue.plan(at, &first.due).fresh, 0);
        let march = queue.plan("2028-03-31T10:00:00".parse()?, &first.due);
        assert_eq!(march.fresh, 1);
        assert_eq!(march.next, Some("2028-04-30T08:30:00".parse()?));
        let later = at + TimeDelta::minutes(15);
        due(&w, at)[0].snooze(&mut w, later);
        let deferred = Queue::snapshot(&w, at);
        let pending = deferred.plan(at, &first.due);
        assert!(pending.due.is_empty());
        assert_eq!(pending.next, Some(later));
        assert_eq!(deferred.plan(later, &first.due).fresh, 1);
        Ok(())
    }
}
