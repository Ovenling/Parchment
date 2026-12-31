//! Only timings cross the lock boundary. Never open the database, persist a
//! receipt, or pass a task title, path or identifier to the notification server.
use super::*;
use std::sync::{atomic::AtomicUsize, mpsc};
use std::time::SystemTime;

struct Queue {
    schedules: Vec<Schedule>,
    notified_through: NaiveDateTime,
    sounded_through: NaiveDateTime,
}

impl Queue {
    fn snapshot(w: &Workspace, since: NaiveDateTime) -> Self {
        let mut schedules = Vec::new();
        reminders::visit_alerts(w, since, |_, schedule| schedules.push(schedule));
        Self {
            schedules,
            notified_through: since,
            sounded_through: since,
        }
    }

    // Show all pending alerts on the lock screen, but only send desktop
    // notifications for new ones. A failed delivery retries on the next tick.
    fn tick(&mut self, now: NaiveDateTime, send: impl FnOnce(&str, &str) -> bool) -> (usize, bool) {
        let mut due = 0;
        let mut new = 0;
        let mut sound = false;
        for schedule in &self.schedules {
            if let Some((_, trigger)) = schedule.next_alert(now)
                && trigger <= now
            {
                due += 1;
                new += usize::from(trigger > self.notified_through);
                sound |= trigger > self.sounded_through;
            }
        }
        if new == 0 || send(&summary(new), "Unlock Parchment to see details.") {
            self.notified_through = self.notified_through.max(now);
        }
        // Retry a failed desktop message silently. No reminder details
        // are needed here, even in the presence of a broken D-Bus session.
        self.sounded_through = self.sounded_through.max(now);
        (due, sound)
    }
}

fn summary(count: usize) -> String {
    match count {
        1 => "1 reminder due".into(),
        _ => format!("{count} reminders due"),
    }
}

pub(in crate::app) struct LockedReminders {
    due: Arc<AtomicUsize>,
    // Dropping the lock prompt disconnects the channel and wakes the timer.
    _lifetime: mpsc::Sender<()>,
}

impl LockedReminders {
    pub(in crate::app) fn start(
        w: &Workspace,
        ctx: &egui::Context,
        since: SystemTime,
        sound: sound::Settings,
    ) -> Option<Self> {
        let since = chrono::DateTime::<Local>::from(since).naive_local();
        let mut queue = Queue::snapshot(w, since);
        if queue.schedules.is_empty() {
            return None;
        }
        let due = Arc::new(AtomicUsize::new(0));
        let count = due.clone();
        let ctx = ctx.clone();
        let (lifetime, stop) = mpsc::channel();
        // The window manager can suspend rendering when the window is hidden.
        // Keep wall-clock time here independently of the UI's repaint loop.
        thread::spawn(move || {
            loop {
                let now = Local::now();
                let (pending, fresh) = queue.tick(now.naive_local(), notify);
                if count.swap(pending, Ordering::Relaxed) != pending {
                    ctx.request_repaint();
                }
                if fresh {
                    sound.reminder();
                }
                let wait = Duration::from_secs(u64::from(60 - Local::now().second()));
                if stop.recv_timeout(wait) != Err(mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
            }
        });
        Some(Self {
            due,
            _lifetime: lifetime,
        })
    }

    pub(in crate::app) fn label(&self) -> Option<String> {
        let due = self.due.load(Ordering::Relaxed);
        (due > 0).then(|| summary(due))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::{Frequency, PropertyKind, Value},
        model::{Block, RichText},
    };
    use chrono::TimeDelta;

    #[test]
    fn locked_timer_uses_only_active_schedules_and_retries_without_replaying() -> Result<()> {
        let at = "2026-12-13T12:00:00".parse::<NaiveDateTime>()?;
        let before = at - TimeDelta::minutes(1);
        let later = at + TimeDelta::minutes(15);
        let mut w = Workspace::default();
        let mut s = Schedule::at(at);
        s.remind_minutes = Some(0);
        let task = |checked, schedule| {
            let mut b = Block::of(BlockKind::Checklist { checked });
            b.text = RichText::from_plain("Private task");
            b.reminder = Some(schedule);
            b
        };
        let page = w.add_page("Secret page", None);
        w.pages.get_mut(&page).unwrap().blocks = vec![
            Block::in_layout(vec![task(
                false,
                Schedule {
                    repeat: Frequency::Daily,
                    ..s
                },
            )]),
            task(
                false,
                Schedule {
                    snooze: Some((at.date(), later)),
                    ..s
                },
            ),
            task(
                false,
                Schedule {
                    dismissed: Some(at.date()),
                    ..s
                },
            ),
            task(true, s),
            task(false, Schedule::at(at)),
        ];
        let mut db = Collection::new("Private database");
        let due = db.add_property("Deadline", PropertyKind::Date);
        let record = db.add_record(&mut w.pages, "Private record");
        db.records
            .get_mut(&record)
            .unwrap()
            .insert(due, Value::Schedule(s));
        w.collections.insert(db.id, db);
        let never = |_: &str, _: &str| panic!("Unexpected notification");
        let mut queue = Queue::snapshot(&w, before);
        assert_eq!(queue.schedules.len(), 3);
        assert_eq!(queue.tick(before, never), (0, false));
        assert_eq!(queue.tick(at, |_, _| false), (2, true));
        let mut messages = vec![];
        let mut send = |title: &str, body: &str| {
            assert_eq!(body, "Unlock Parchment to see details.");
            messages.push(title.to_owned());
            true
        };
        assert_eq!(queue.tick(at, &mut send), (2, false));
        assert_eq!(queue.tick(at, never), (2, false));
        assert_eq!(queue.tick(later, &mut send), (3, true));
        // Re-locking must not send yesterday's alerts again.
        let mut next = Queue::snapshot(&w, later);
        assert_eq!(next.tick(later, never), (3, false));
        assert_eq!(next.tick(at + TimeDelta::days(1), send), (3, true));
        assert_eq!(
            messages,
            ["2 reminders due", "1 reminder due", "1 reminder due"]
        );
        assert_eq!(reminders::due(&w, later).len(), 3);
        Ok(())
    }
}
