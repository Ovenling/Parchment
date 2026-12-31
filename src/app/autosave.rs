//! Autosave is ordered and bounded. While a write runs, edits continue to
//! accumulate in the live notebook. Only the latest state is submitted next.
use super::*;
use crate::storage::{SaveReceipt, SnapshotData};
use std::sync::{Arc, mpsc};

struct Job {
    previous: Arc<Workspace>,
    next: SnapshotData,
    revision: i64,
    session: Session,
    page: Option<Id>,
    wake: egui::Context,
}

struct Completed {
    receipt: SaveReceipt,
    next: SnapshotData,
    session: Session,
    page: Option<Id>,
}

pub(super) struct Worker {
    sender: Option<mpsc::Sender<Job>>,
    receiver: mpsc::Receiver<Result<Completed>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pending: bool,
    edited_since_submission: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

impl Worker {
    pub(super) fn edited(&mut self) {
        self.edited_since_submission = true;
    }

    fn start(store: &Store) -> Result<Self> {
        let open = store.writer();
        let (sender, jobs) = mpsc::channel::<Job>();
        let (done, receiver) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("parchment-save".into())
            .spawn(move || {
                let mut writer = open();
                for job in jobs {
                    let result = (|| {
                        let db = writer.as_mut().map_err(|e| anyhow::anyhow!("{e:#}"))?;
                        let (receipt, next) = db.write_snapshot(
                            job.revision,
                            &job.previous,
                            job.next,
                            job.page,
                            &serde_json::to_string(&job.session)?,
                        )?;
                        Ok(Completed {
                            receipt,
                            next,
                            session: job.session,
                            page: job.page,
                        })
                    })();
                    // Drop the worker reference before publishing a page patch.
                    drop(job.previous);
                    if done.send(result).is_err() {
                        break;
                    }
                    job.wake.request_repaint();
                }
            })?;
        Ok(Self {
            sender: Some(sender),
            receiver,
            thread: Some(thread),
            pending: false,
            edited_since_submission: false,
        })
    }
}

impl Notebook {
    fn enqueue_save(&mut self, ctx: &egui::Context) -> Result<()> {
        if self.dirty.is_none() || self.lan.committing() {
            return Ok(());
        }
        if self.writer.is_none() {
            self.writer = Some(Worker::start(&self.store)?);
        }
        let writer = self.writer.as_mut().unwrap();
        if writer.pending {
            return Ok(());
        }
        let next = if let Some(page) = self.dirty_note.and_then(|id| self.workspace.pages.get(&id))
        {
            SnapshotData::Note(Box::new(page.clone()))
        } else if let Some(draft) = self.draft.take().filter(|w| **w == self.workspace) {
            SnapshotData::Whole(draft)
        } else if *self.saved == self.workspace {
            SnapshotData::Whole(self.saved.clone())
        } else {
            SnapshotData::Whole(Arc::new(self.workspace.clone()))
        };
        let job = Job {
            previous: self.saved.clone(),
            next,
            revision: self.store.lan_revision(),
            session: self.tabs.session(),
            page: self.recent_page,
            wake: ctx.clone(),
        };
        writer
            .sender
            .as_ref()
            .unwrap()
            .send(job)
            .map_err(|_| anyhow::anyhow!("Save worker stopped"))?;
        writer.pending = true;
        writer.edited_since_submission = false;
        Ok(())
    }

    pub(super) fn autosave(&mut self, ctx: &egui::Context) {
        if let Err(e) = self.enqueue_save(ctx) {
            self.writer = None;
            self.save_error = Some(Notice::unsaved(format!("{e:#}")));
            ctx.request_repaint();
        }
    }

    // Synchronous boundaries (lock, quit and workspace switches) wait for
    // acknowledgement. Normal repaint and keyboard input only poll.
    pub(super) fn complete_save(&mut self, wait: bool) -> bool {
        if !self.complete_lan_commit(wait) {
            return false;
        }
        let Some(writer) = &mut self.writer else {
            return true;
        };
        if !writer.pending {
            return true;
        }
        let result = if wait {
            writer.receiver.recv().ok()
        } else {
            match writer.receiver.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => None,
            }
        };
        writer.pending = false;
        let superseded = writer.edited_since_submission;
        let result = result.context("Save worker stopped").and_then(|outcome| {
            let done = outcome?;
            self.store.accept_save(done.receipt)?;
            match done.next {
                SnapshotData::Whole(next) => {
                    if self.saved.name() != next.name() {
                        self.remember_workspace();
                    }
                    self.saved = next;
                }
                SnapshotData::Note(page) => {
                    if self
                        .draft
                        .as_ref()
                        .is_some_and(|d| Arc::ptr_eq(d, &self.saved))
                    {
                        self.draft = None;
                    }
                    // Weak observers need a new identity when the revision changes.
                    Arc::make_mut(&mut self.saved).pages.insert(page.id, *page);
                }
            }
            self.saved_tabs = done.session;
            self.saved_page = done.page;
            if !superseded {
                self.dirty = None;
            }
            self.after_save();
            Ok(())
        });
        if let Err(e) = result {
            self.writer = None;
            self.save_error = Some(Notice::unsaved(format!("{e:#}")));
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RichText;

    #[test]
    fn page_receipts_preserve_unrelated_allocations_and_pinned_snapshots() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("single.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let page = app.recent_page.unwrap();
        let other = app.workspace.add_page("Unchanged", None);
        app.workspace.pages.get_mut(&other).unwrap().blocks[0].text =
            RichText::from_plain("Still here");
        app.mark_dirty();
        assert!(app.flush());
        let ctx = egui::Context::default();
        app.links = Some(Arc::new(links::Index::new(&app.workspace, &app.saved)));
        let blocks = app.saved.pages[&other].blocks.as_ptr();
        let update = |app: &mut Notebook, s: &str| -> Result<()> {
            let old = app.workspace.pages[&page].clone();
            app.workspace.pages.get_mut(&page).unwrap().blocks[0].text = RichText::from_plain(s);
            app.record_typing(&ctx, app.position(), old, true);
            app.enqueue_save(&ctx)?;
            assert!(app.complete_save(true));
            Ok(())
        };
        update(&mut app, "first")?;
        assert_eq!(blocks, app.saved.pages[&other].blocks.as_ptr());
        let pinned = app.saved.clone();
        update(&mut app, "second")?;
        assert_eq!(pinned.pages[&page].blocks[0].text.plain(), "first");
        let index = app.links.as_ref().unwrap();
        assert_eq!(
            index.names[index.slots[&other]].captions()[0].1,
            "Still here"
        );
        assert_eq!(index.names[index.slots[&page]].captions()[0].1, "second");
        assert_eq!(app.workspace, Store::open(&path)?.1);
        Ok(())
    }

    #[test]
    fn edits_during_write_are_coalesced_and_flush_preserves_the_last_one() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("queue.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let ctx = egui::Context::default();
        let id = app.recent_page.unwrap();
        let initial = app.store.lan_revision();
        for word in ["one", "two", "three"] {
            app.workspace.pages.get_mut(&id).unwrap().title = word.into();
            app.mark_dirty();
            app.enqueue_save(&ctx)?;
        }
        assert!(app.complete_save(true));
        assert_eq!(app.saved.pages[&id].title, "one");
        assert!(app.dirty.is_some());
        assert!(app.flush());
        assert_eq!(app.store.lan_revision(), initial + 2);
        assert_eq!(Store::open(&path)?.1.pages[&id].title, "three");
        Ok(())
    }

    #[test]
    fn failed_background_write_keeps_live_edits_and_does_not_overwrite_another_writer() -> Result<()>
    {
        let root = tempfile::tempdir()?;
        let path = root.path().join("conflict.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let id = app.recent_page.unwrap();
        let (mut other, before, _) = Store::open(&path)?;
        let mut next = before.clone();
        next.pages.get_mut(&id).unwrap().title = "external".into();
        other.save(&before, &next, Some(id))?;
        app.workspace.pages.get_mut(&id).unwrap().title = "mine".into();
        app.mark_dirty();
        app.enqueue_save(&egui::Context::default())?;
        assert!(!app.complete_save(true));
        assert!(app.save_error.is_some() && app.dirty.is_some());
        assert_eq!(app.workspace.pages[&id].title, "mine");
        assert_eq!(Store::open(&path)?.1, next);
        Ok(())
    }

    #[test]
    fn encrypted_note_typing_keeps_undo_and_reminders_and_persists() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("typing.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let creds = (crate::security::Key::new([9; 32]), [6; 16]);
        app.store.protect(Some(creds.clone()))?;
        let id = app.recent_page.unwrap();
        let block = app.workspace.pages[&id].blocks[0].id;
        app.tabs.current_mut().editor.focus_block(block);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, text: &str| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1120., 800.),
                    )),
                    events: if text.is_empty() {
                        vec![]
                    } else {
                        vec![egui::Event::Text(text.to_owned())]
                    },
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            )
            .drop_without_applying_deltas();
        };
        frame(&mut app, "");
        frame(&mut app, "a");
        assert_eq!(app.dirty_note, Some(id));
        assert!(app.reminders.minute.is_some());
        app.enqueue_save(&ctx)?;
        frame(&mut app, "β");
        assert!(app.flush());
        let expected = RichText::from_plain("aβ");
        assert_eq!(app.workspace.pages[&id].blocks[0].text, expected);
        assert_eq!(Store::open_with_key(&path, Some(creds))?.1, app.workspace);
        app.history(false);
        assert!(app.workspace.pages[&id].blocks[0].text.is_empty());
        app.history(true);
        assert_eq!(app.workspace.pages[&id].blocks[0].text, expected);
        Ok(())
    }
}
