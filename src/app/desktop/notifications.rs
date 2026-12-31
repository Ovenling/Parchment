//! Plain workspaces can opt into a separate read-only helper. Encrypted
//! workspaces use only an in-process timer for the duration of a lock.
//! Neither mode dismisses in-app alerts.
use super::*;
use crate::database::Schedule;
use chrono::{Local, NaiveDateTime, Timelike};
#[cfg(unix)]
use std::os::unix::{fs::DirBuilderExt, process::CommandExt};
use std::process::{Command, Stdio};

mod locked;
pub(in crate::app) use locked::LockedReminders;

pub(super) struct Registration {
    path: PathBuf,
    dir: PathBuf,
    enabled: bool,
    problem: Option<String>,
    file_id: (u64, u64),
}

fn identity(path: &Path) -> Option<(u64, u64)> {
    crate::storage::file_identity(path).ok()
}

impl Registration {
    pub(super) fn active(&self) -> bool {
        self.enabled && self.problem.is_none() && matches!(self.lock(), Ok(None))
    }

    pub(super) fn load(path: &Path) -> Option<Self> {
        let dir = parchment_sync::paths::state_dir()?
            .join("notifications")
            .join(workspace_key(path));
        let file_id = identity(path)?;
        let enabled = fs::read(dir.join("enabled"))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            == Some(file_id);
        Some(Self {
            path: path.to_owned(),
            enabled,
            file_id,
            dir,
            problem: None,
        })
    }

    fn enable(&self, enabled: bool) -> Result<()> {
        let file = self.dir.join("enabled");
        if enabled {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            builder.mode(0o700);
            builder.recursive(true).create(&self.dir)?;
            anyhow::ensure!(
                identity(&self.path) == Some(self.file_id),
                "The workspace file changed. Reopen it before enabling reminders."
            );
            let mut marker = tempfile::NamedTempFile::new_in(&self.dir)?;
            serde_json::to_writer(&mut marker, &self.file_id)?;
            marker.persist(file)?;
            self.start()?;
        } else if file.exists() {
            fs::remove_file(file)?;
        }
        Ok(())
    }

    pub(super) fn resume(&mut self) {
        if self.enabled
            && let Err(e) = self.start()
        {
            self.problem = Some(e.to_string());
        }
    }

    fn lock(&self) -> Result<Option<File>> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(
                self.dir
                    .join(format!("worker-{}-{}.lock", self.file_id.0, self.file_id.1)),
            )?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn start(&self) -> Result<()> {
        if self.lock()?.is_none() {
            return Ok(());
        }
        let mut helper = Command::new(env::current_exe()?);
        #[cfg(unix)]
        helper.process_group(0);
        let mut child = helper
            .arg("--watch-reminders")
            .arg(&self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Could not start the reminder helper")?;
        thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        if settings::toggle(ui, "Notify when closed", self.enabled) {
            self.problem = self.enable(!self.enabled).err().map(|e| e.to_string());
            self.enabled = Self::load(&self.path)
                .is_some_and(|active| active.enabled && active.file_id == self.file_id);
        }
        settings::hint(
            ui,
            "Show task and record names on this desktop. Open Parchment once after each sign-in.",
        );
        if let Some(message) = &self.problem {
            ui.colored_label(theme::palette().danger, message);
        } else if self.enabled && self.dir.join("unavailable").exists() {
            ui.colored_label(theme::palette().danger,"Desktop notifications unavailable. Check your system notification settings. Pending reminders will retry.");
        }
    }
}

#[derive(Debug, PartialEq)]
struct Job {
    source: reminders::Alert,
    schedule: Schedule,
    title: String,
    description: String,
}

fn jobs(w: &Workspace, now: NaiveDateTime) -> Vec<Job> {
    let mut jobs = Vec::new();
    reminders::visit_alerts(w, now, |source, schedule| {
        jobs.push(Job {
            schedule,
            title: source.title(w).chars().take(140).collect(),
            description: source
                .field
                .and_then(|id| w.collections.get(&source.collection?)?.property(id))
                .map_or_else(
                    || w.item_name(source.page).to_owned(),
                    |p| format!("{} · {}", w.item_name(source.collection.unwrap()), p.name),
                )
                .chars()
                .take(140)
                .collect(),
            source,
        });
    });
    jobs.sort_by_key(|job| job.source.trigger);
    jobs
}

#[cfg(windows)]
use super::events::notify;

#[cfg(unix)]
fn notify(title: &str, body: &str) -> bool {
    // Use argument boundaries even for titles beginning with an option or
    // containing shell characters. Notification bodies can contain markup.
    let body = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    Command::new("notify-send")
        .args([
            "--app-name=Parchment",
            "--category=event.reminder",
            "--hint=boolean:suppress-sound:true",
            &format!("--hint=string:desktop-entry:{}", theme::APP_ID),
            "--icon",
            theme::APP_ID,
            "--",
            title,
            &body,
        ])
        .status()
        .is_ok_and(|s| s.success())
}

type Receipts = BTreeSet<String>;

/// Only successful visual deliveries are persisted. The full set of due
/// occurrences prevents desktop retries from replaying the notification cue.
#[derive(Default)]
struct Delivery {
    sent: Receipts,
    due: Receipts,
}

fn deliver(
    jobs: &[Job],
    now: NaiveDateTime,
    sent: &Receipts,
    mut send: impl FnMut(&str, &str) -> bool,
) -> Delivery {
    let mut batch = Delivery::default();
    for job in jobs {
        let Some((occurrence, trigger)) = job.schedule.next_alert(now) else {
            continue;
        };
        if trigger > now {
            continue;
        }
        let alert = reminders::Alert {
            occurrence,
            trigger,
            ..job.source
        };
        let key = format!("{:x}", Sha256::digest(alert.key().as_bytes()));
        batch.due.insert(key.clone());
        if sent.contains(&key) {
            batch.sent.insert(key);
            continue;
        }
        let time = job
            .schedule
            .time
            .map_or_else(String::new, |t| format!(" {}", t.format("%H:%M")));
        let date = if occurrence == now.date() {
            "Today".into()
        } else if Some(occurrence) == now.date().succ_opt() {
            "Tomorrow".into()
        } else {
            occurrence.format("%a, %b %-d").to_string()
        };
        let body = format!("{date}{time}  ·  {}", job.description);
        if send(&job.title, &body) {
            batch.sent.insert(key);
        }
    }
    batch
}

pub(in crate::app) fn watch(path: &Path) -> Result<()> {
    let reg = Registration::load(path).context("No local notification settings")?;
    if !reg.enabled {
        return Ok(());
    }
    let Some(_lock) = reg.lock()? else {
        return Ok(());
    };
    #[cfg(windows)]
    let stop = super::events::WatcherStop::listen()?;
    let receipts = reg.dir.join("delivered.json");
    let mut sent = match fs::read(&receipts) {
        Ok(data) => serde_json::from_slice::<Receipts>(&data)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Receipts::new(),
        Err(e) => return Err(e.into()),
    };
    let mut announced = sent.clone();
    let mut current = Vec::new();
    let mut revision = None;
    let error = reg.dir.join("unavailable");
    let active = || reg.dir.join("enabled").is_file() && identity(path) == Some(reg.file_id);
    while active() {
        let now = Local::now().naive_local();
        let ready = match Store::read_changed(path, revision, |w| jobs(w, now)) {
            Ok(Some((next, pending))) => {
                current = pending;
                revision = Some(next);
                true
            }
            Ok(None) => true,
            Err(_) => false, // A busy or replaced database must never send stale reminders.
        };
        let mut failed = !ready;
        if ready && active() {
            let batch = deliver(&current, now, &sent, notify);
            failed = batch.sent.len() != batch.due.len();
            if batch.sent != sent {
                let mut tmp = tempfile::NamedTempFile::new_in(&reg.dir)?;
                serde_json::to_writer(&mut tmp, &batch.sent)?;
                tmp.persist(&receipts)?;
                sent = batch.sent;
            }
            if !batch.due.is_subset(&announced)
                && active()
                && let Some(path) = preferences::config_path()
                && let Ok(prefs) = Preferences::read(&path)
            {
                prefs.sound.reminder();
            }
            announced = batch.due;
        }
        if failed && !error.exists() {
            File::create(&error)?;
        }
        if !failed && error.exists() {
            fs::remove_file(&error)?;
        }
        let delay = Duration::from_secs(u64::from(60 - Local::now().second()));
        #[cfg(windows)]
        if stop.wait(delay) {
            break;
        }
        #[cfg(unix)]
        thread::sleep(delay);
    }
    Ok(())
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
    fn reminder_projection_keeps_nested_tasks_and_trash_rules_without_media() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("reminders.db");
        let (mut store, mut w, _) = Store::open(&path)?;
        let now = "2026-12-13T14:20:00".parse::<NaiveDateTime>()?;
        let mut schedule = Schedule::at(now);
        schedule.remind_minutes = Some(0);
        let task = |checked| {
            let mut block = Block::of(BlockKind::Checklist { checked });
            block.text = RichText::from_plain("Nested task");
            block.reminder = Some(schedule);
            block
        };
        let file = Arc::new(crate::model::Attachment {
            name: "manual.pdf".into(),
            bytes: vec![42; 128 * 1024].into(),
        });
        let mut document = Block::of(BlockKind::File);
        document.attachment = Some(file.clone());
        let page = w.add_page("Notebook", None);
        let note = w.pages.get_mut(&page).unwrap();
        note.cover = Some(file.bytes.clone());
        note.blocks.push(document.clone());
        document.id = crate::model::new_id();
        note.blocks
            .push(Block::in_layout(vec![document, task(false), task(true)]));
        w.save_template(page, "Notebook copy", true)?;
        let mut orders = Collection::new("Orders");
        let due = orders.add_property("Due", PropertyKind::Date);
        let files = orders.add_property("Manual", PropertyKind::Files);
        let record = orders.add_record(&mut w.pages, "Delivery");
        let cells = orders.records.get_mut(&record).unwrap();
        cells.insert(due, Value::Schedule(schedule));
        cells.insert(files, Value::Files(vec![file]));
        let orders_id = orders.id;
        w.collections.insert(orders_id, orders);

        let mut trash = Collection::new("Trash");
        let parent = trash.add_record(&mut w.pages, "Hidden parent");
        w.library.trashed_databases.insert(trash.id);
        w.collections.insert(trash.id, trash);
        let archived = w.add_page("Archived", None);
        w.pages.get_mut(&archived).unwrap().trashed = true;
        for owner in [parent, archived] {
            let child = w.add_page("Hidden child", Some(owner));
            w.pages.get_mut(&child).unwrap().blocks.push(task(false));
            w.pages
                .get_mut(&owner)
                .unwrap()
                .blocks
                .push(Block::of(BlockKind::ChildPage { page: child }));
        }
        store.save(&Workspace::default(), &w, Some(page))?;
        let expected = jobs(&w, now);
        assert_eq!(expected.len(), 2);
        let project = |snapshot: &Workspace| {
            assert!(snapshot.library.templates.is_empty());
            assert!(snapshot.pages[&page].cover.is_none());
            let blocks = &snapshot.pages[&page].blocks;
            assert_eq!(blocks.len(), 1);
            assert!(blocks[0].attachment.is_none() && blocks[0].widget.is_none());
            assert!(!snapshot.collections[&orders_id].records[&record].contains_key(&files));
            jobs(snapshot, now)
        };
        assert_eq!(
            Store::read_changed(&path, None, project)?.unwrap().1,
            expected
        );
        Ok(())
    }

    #[test]
    fn desktop_delivery_retries_failures_and_distinguishes_snoozes_and_repeats() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("notes.db");
        assert!(Store::read_changed(&path, None, |_| ()).is_err());
        assert!(!path.exists());
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let now = "2026-12-13T14:20:00".parse::<NaiveDateTime>()?;
        let mut schedule = Schedule::at(now);
        schedule.remind_minutes = Some(0);
        schedule.repeat = Frequency::Daily;
        let page = w.add_page("Today", None);
        let mut task = Block::of(BlockKind::Checklist { checked: false });
        task.reminder = Some(schedule);
        task.text = RichText::from_plain("Check the oven");
        w.pages.get_mut(&page).unwrap().blocks = vec![task];
        let mut db = Collection::new("Orders");
        let field = db.add_property("Due", PropertyKind::Date);
        let record = db.add_record(&mut w.pages, "Cakes");
        db.records
            .get_mut(&record)
            .unwrap()
            .insert(field, Value::Schedule(schedule));
        w.collections.insert(db.id, db);
        store.save(&empty, &w, Some(page))?;
        let (revision, first) = Store::read_changed(&path, None, |w| jobs(w, now))?.unwrap();
        assert_eq!(first, jobs(&w, now));
        assert!(Store::read_changed(&path, Some(revision), |_| ())?.is_none());
        assert_eq!(first.len(), 2);
        let never = |_: &str, _: &str| panic!("Unexpected notification");
        deliver(&first, now - TimeDelta::seconds(1), &Receipts::new(), never);
        let partial = deliver(&first, now, &Receipts::new(), |name, _| name == "Cakes");
        assert_eq!(partial.sent.len(), 1);
        assert_eq!(partial.due.len(), 2);
        let retry = deliver(&first, now, &partial.sent, |name, detail| {
            assert_eq!(name, "Check the oven");
            assert!(detail.contains("Today"));
            true
        });
        assert_eq!(retry.due, partial.due); // retry is silent
        let sent = retry.sent;
        assert_eq!(sent.len(), 2);
        assert_eq!(deliver(&first, now, &sent, never).sent, sent);
        let later = now + TimeDelta::minutes(15);
        let snapshot = w.clone();
        first
            .iter()
            .find(|job| job.source.block.is_some())
            .unwrap()
            .source
            .snooze(&mut w, later);
        store.save(&snapshot, &w, Some(page))?;
        let (_, snoozed) = Store::read_changed(&path, Some(revision), |w| jobs(w, now))?.unwrap();
        assert_eq!(snoozed, jobs(&w, now));
        deliver(&snoozed, now, &sent, never);
        let resumed = deliver(&snoozed, later, &sent, |name, _| name == "Check the oven");
        assert!(!resumed.due.is_subset(&sent));
        let sent = resumed.sent;
        assert_eq!(sent.len(), 2);
        let mut deliveries = 0;
        deliver(&snoozed, now + TimeDelta::days(1), &sent, |_, _| {
            deliveries += 1;
            true
        });
        assert_eq!(deliveries, 2);
        Ok(())
    }
}
