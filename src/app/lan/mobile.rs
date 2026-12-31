use super::*;
use crate::android_sync;
use std::time::SystemTime;

#[derive(Default)]
pub(super) struct State {
    multicast: Option<android_sync::Multicast>,
    handed_off: bool,
    scheduled: bool,
    extended: bool,
    check_after: Option<Instant>,
    pub(super) last_check: Option<(SystemTime, bool)>,
}

impl State {
    pub(super) fn listen(&mut self) {
        if self.multicast.is_none() {
            self.multicast = android_sync::Multicast::acquire();
        }
    }

    pub(super) fn release(&mut self) {
        self.multicast = None;
    }

    pub(super) fn refresh(&mut self) {
        self.check_after = None;
    }

    pub(super) fn status(&mut self, ui: &mut Ui) -> Option<Action> {
        let now = Instant::now();
        let delay = Duration::from_secs(1);
        if self.check_after.is_none_or(|due| now >= due) {
            self.scheduled = android_sync::scheduled();
            self.extended = android_sync::extended();
            self.check_after = Some(now + delay);
        }
        ui.ctx().request_repaint_after(delay);
        if self.scheduled {
            settings::hint(
                ui,
                "Scheduled on Wi-Fi or Ethernet. Android chooses when to run, at most once every 15 minutes.",
            );
        } else {
            ui.colored_label(theme::palette().danger, "Android sync is not scheduled.");
            settings::hint(ui, "Turn background sync off and on to try again.");
        }
        if let Some((at, success)) = self.last_check {
            let at = chrono::DateTime::<chrono::Local>::from(at);
            let label = if success {
                "Last background check"
            } else {
                "Background check failed"
            };
            settings::hint(ui, &format!("{label} · {}", at.format("%b %-d, %H:%M")));
        }
        ui.separator();
        let clicked = settings::toggle(ui, "Keep syncing for 1 hour", self.extended);
        settings::hint(
            ui,
            "Keep all workspaces with background sync reachable on Wi-Fi or Ethernet. Stop anytime from the notification.",
        );
        clicked.then_some(Action::Extended(!self.extended))
    }
}

impl Notebook {
    /// Stop foreground sockets before handing the saved revision to Android.
    /// Invitations never outlive the foreground. Conflict reviews are preserved.
    pub(in crate::app) fn suspend_lan(&mut self) -> Result<()> {
        if self.lan.mobile.handed_off {
            return Ok(());
        }
        self.lan.clear_join();
        ensure!(self.flush(), "Save this workspace before background sync.");
        let session = std::mem::take(&mut self.lan.session);
        self.lan.stop_io();
        self.writer = None;
        if self.lan.background.is_some() && self.lan.review.is_none() {
            self.lan.session = session;
            self.lan.handoff(&self.store, &self.saved)?;
            self.lan.mobile.handed_off = true;
        }
        Ok(())
    }

    /// Reclaim before the first input or save. An unprotected copy may have
    /// been merged directly into SQLite, so the old Store can be stale.
    pub(in crate::app) fn resume_lan(&mut self, ctx: &egui::Context) -> Result<()> {
        if !self.lan.mobile.handed_off {
            if self.lan.auto {
                self.lan.schedule_resume();
            }
            return Ok(());
        }
        let path = self.store.path();
        ensure!(path.is_file(), "The linked workspace is missing.");
        let credentials = self.store.credentials().map(|(key, id)| (key.clone(), id));
        let (store, workspace, last, lan) = Lan::checkout(path, credentials)?;
        self.saved_page = last;
        self.lan = lan;
        // Equal text after a background write doesn't imply the old media
        // handles are valid. Keep them only for the exact same file revision.
        if !self.store.same_snapshot(&store) {
            self.store.forget_media();
            self.store = store;
            self.accept_snapshot(ctx, Arc::new(workspace), true);
        }
        Ok(())
    }
}
