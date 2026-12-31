//! Every paired notebook can accept connections and initiate exchanges.
//! The editor orders durable writes before publishing replies and grants.
use super::*;
use crate::{
    security::Credentials,
    sync::{self, Profile, Stop, pairing},
};
use anyhow::ensure;
use std::sync::{Arc, Weak, mpsc};
use zeroize::Zeroizing;

mod commit;
mod exchange;
mod identity;
use exchange::Inbound;
#[cfg(target_os = "android")]
mod mobile;
mod nearby;
use nearby::{Pairing, Step};
mod status;
pub(super) use status::description;
#[cfg(test)]
mod test_pair;
#[cfg(test)]
mod test_status;
#[cfg(test)]
mod typing_test;
mod ui;

const INTERVAL: Duration = Duration::from_secs(30);

fn listen(profile: &mut Profile, ctx: &egui::Context) -> Result<sync::Listener> {
    let ctx = ctx.clone();
    sync::Listener::start(profile, move || ctx.request_repaint())
}

enum Action {
    Rename,
    Invite(Id),
    Accept,
    Confirm,
    Revoke(Id),
    Forget,
    ReviewMerge,
    Join,
    Run,
    Auto(bool),
    Background(bool),
    #[cfg(target_os = "android")]
    Extended(bool),
    Resolve,
    Discard,
    Cancel,
}

struct ImportReview {
    source: Arc<Workspace>,
    source_id: Id,
    counts: crate::model::MergePreview,
    consent: bool,
}

enum Outcome {
    Accepted(Box<pairing::Accepted>),
    Preview(Box<pairing::Review>),
    Register(Box<pairing::Registration>, Box<Profile>),
    Enroll(Box<pairing::Prepared>, Box<Profile>),
    Sent(Id),
    Joined(
        Box<(sync::Joined, pairing::Receipt)>,
        PathBuf,
        Option<Credentials>,
        Option<Result<()>>,
    ),
    Prepared(Box<sync::Staged<sync::Round>>),
    Updated(Box<sync::Report>, Weak<Workspace>),
    Merged {
        staged: Box<sync::Staged<sync::Applied>>,
        report: Box<sync::Report>,
        sent: Weak<Workspace>,
    },
}
struct Task {
    stop: Stop,
    rx: mpsc::Receiver<Result<Outcome>>,
    // Targets authorized by the point-in-time grant given to this worker.
    // A new-device pairing has no dependency on the current workspace.
    targets: Vec<Id>,
}
impl Drop for Task {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[derive(Default)]
pub(super) struct Lan {
    profile: Option<Profile>,
    session: sync::Session,
    invalid_profile: bool,
    removal_notice: bool,
    editing_name: Option<String>,
    background: Option<sync::background::Lease>,
    protected: bool,
    #[cfg(not(target_os = "android"))]
    daemon_running: bool,
    #[cfg(target_os = "android")]
    mobile: mobile::State,
    resume: Option<Instant>,
    // Drop the reply sender before the listener joins its client threads.
    commit: Option<Box<commit::PendingWrite>>,
    requested: bool,
    incoming: Option<sync::Pending>,
    deferred: Option<Box<Outcome>>,
    inbound: Option<Inbound>,
    listener: Option<sync::Listener>,
    pairing: Option<Box<Pairing>>,
    pairing_notice: Option<pairing::Ended>,
    browser: Option<pairing::Browser>,
    nearby: Vec<sync::discovery::Nearby>,
    scan_error: Option<String>,
    scan_results: Option<mpsc::Receiver<Result<Vec<sync::discovery::Nearby>>>>,
    next_scan: Option<Instant>,
    beacon: Option<sync::discovery::Advertisement>,
    check_network: Option<Instant>,
    name: String,
    merge: bool,
    set_password: bool,
    import_review: Option<ImportReview>,
    password: Zeroizing<String>,
    confirm: Zeroizing<String>,
    job: Option<Task>,
    auto: bool,
    next: Option<Instant>,
    presence: status::Presence,
    review: Option<Box<sync::Review>>,
    observed: Weak<Workspace>,
    error: Option<String>,
    status: Option<String>,
    confirm_forget: bool,
    confirm_revoke: Option<Id>,
}

impl Lan {
    pub(super) fn open(store: &Store) -> Self {
        let mut state = Self {
            protected: store.credentials().is_some(),
            ..Default::default()
        };
        match store
            .lan_settings()
            .and_then(|data| data.map(Profile::read).transpose())
        {
            Ok(Some(profile)) => {
                state.name = profile.name().to_owned();
                state.profile = Some(profile);
                state.schedule_resume();
            }
            Ok(None) => {}
            Err(e) => {
                state.invalid_profile = true;
                state.error = Some(e.to_string());
            }
        }
        state
    }

    pub(super) fn checkout(
        path: &Path,
        credentials: Option<Credentials>,
    ) -> Result<(Store, Workspace, Option<Id>, Self)> {
        // Claim the handoff before reading the first SQLite revision.
        let lease = sync::background::Lease::acquire(path)?;
        let (mut store, mut doc, mut last) = Store::open_with_key(path, credentials)?;
        let mut lan = Self::open(&store);
        if let Some(lease) = lease {
            // Plain background sync may have already committed our removal.
            if lan.profile.as_ref().is_some_and(Profile::revoked) {
                lan.background = Some(lease);
                lan.removed();
                return Ok((store, doc, last, lan));
            }
            let reclaimed = lan
                .profile
                .as_mut()
                .context("The registered workspace is no longer paired.")
                .and_then(|profile| lease.reclaim(&mut store, profile, &mut doc, &mut last));
            match reclaimed {
                Ok(review) => {
                    // An encrypted peer can learn of a removal only when it
                    // reclaims the sealed changes. Do not schedule it again.
                    if lan.profile.as_ref().is_some_and(Profile::revoked) {
                        lan.background = Some(lease);
                        lan.removed();
                        return Ok((store, doc, last, lan));
                    }
                    lan.review = review;
                    #[cfg(target_os = "android")]
                    {
                        lan.mobile.last_check = lease.last_check();
                        if let Err(error) = crate::android_sync::schedule() {
                            lan.error = Some(format!("{error:#}"));
                        }
                    }
                    lan.background = Some(lease);
                    lan.schedule_resume();
                }
                Err(error) => {
                    let path = lease.preserve()?;
                    // Reconnecting with stale grants could also overwrite
                    // this warning before the user sees the recovery path.
                    lan.pause();
                    lan.error = Some(format!(
                        "Background sync paused. {error:#} Pending files were preserved at {}.",
                        path.display()
                    ));
                }
            }
        }
        Ok((store, doc, last, lan))
    }

    fn removed(&mut self) {
        self.pause();
        self.review = None;
        self.removal_notice = true;
        self.error = self.disable_background().err().map(|e| format!("{e:#}"));
    }

    /// A worker may be talking to a third device while a removal reaches
    /// this notebook. Shut its sockets and discard any queued reply before
    /// polling it. The next pass will use the current signed grants.
    fn reconcile_grants(&mut self) -> bool {
        let Some(profile) = self.profile.as_ref() else {
            return false;
        };
        if profile.revoked() {
            self.removed();
            return false;
        }
        let active = profile.peers();
        self.presence.retain(&active);
        if self
            .job
            .as_ref()
            .is_some_and(|task| task.targets.iter().any(|id| !active.contains_key(id)))
        {
            self.job = None;
            self.next = Some(Instant::now());
        }
        true
    }

    fn schedule_resume(&mut self) {
        self.auto = self.profile.as_ref().is_some_and(|p| !p.revoked());
        if self.auto && self.review.is_none() {
            self.resume = self.listener.is_none().then(Instant::now);
            self.next = Some(Instant::now());
        } else {
            self.resume = None;
            self.next = None;
        }
    }

    pub(super) fn handoff(&mut self, store: &Store, doc: &Workspace) -> Result<()> {
        if self.background.is_none() {
            return Ok(());
        }
        if self.profile.as_ref().is_some_and(Profile::revoked) {
            return self.disable_background();
        }
        let session = std::mem::take(&mut self.session);
        self.stop_io();
        let profile = self.profile.as_ref().context("Missing sync settings")?;
        if let Some(lease) = &self.background
            && let Err(e) = lease.handoff_cached(store, profile, doc, &session)
        {
            self.schedule_resume();
            return Err(e);
        }
        self.background = None;
        Ok(())
    }

    pub(super) fn disable_background(&mut self) -> Result<()> {
        #[cfg(target_os = "android")]
        let enabled = self.background.is_some();
        if let Some(lease) = &self.background {
            lease.disable()?;
        }
        self.background = None;
        #[cfg(target_os = "android")]
        if enabled {
            self.mobile = mobile::State::default();
            crate::android_sync::cancel_if_unused()?;
        }
        Ok(())
    }

    pub(super) fn protection_changed(&mut self, store: &Store) -> Result<()> {
        // The profile, review and auto-sync preference survive conversion.
        // Cancel work and offers tied to the previous copy's protection.
        self.stop_io();
        self.protected = store.credentials().is_some();
        if self.auto {
            self.schedule_resume();
        }
        if let Some(mut lease) = self.background.take() {
            let profile = self.profile.as_ref().context("Missing sync settings")?;
            lease.rebind_after_protection_change(store, profile)?;
            self.background = Some(lease);
        }
        Ok(())
    }

    fn announce(&mut self) {
        let Some(profile) = &self.profile else {
            return;
        };
        if self.listener.is_none() {
            return;
        }
        #[cfg(target_os = "android")]
        self.mobile.listen();
        self.beacon = sync::discovery::Advertisement::share(profile).ok();
    }

    fn stop_io(&mut self) {
        self.session = sync::Session::default();
        self.job = None;
        self.requested = false;
        self.deferred = None;
        self.incoming = None;
        self.inbound = None;
        self.beacon = None;
        self.check_network = None;
        self.listener = None;
        self.clear_join();
        #[cfg(target_os = "android")]
        self.mobile.release();
        self.resume = None;
        self.next = None;
    }

    /// On a successful lock, Drop hands the verified journal to the
    /// background relay before the editor and this checkpoint are discarded.
    pub(super) fn pause_for_lock(&mut self) {
        let session = std::mem::take(&mut self.session);
        self.pause();
        if self.background.is_some() {
            self.session = session;
        }
    }

    pub(super) fn pause(&mut self) {
        self.stop_io();
        self.auto = false;
        self.presence = Default::default();
        self.status = None;
    }

    fn start(&mut self, ctx: &egui::Context, store: &mut Store) -> Result<()> {
        ensure!(self.listener.is_none(), "Already listening for devices");
        let saved = self.profile.as_ref().map(|p| p.addr);
        let addr = nearby::address(self.profile.as_ref())?;
        let mut profile = self.profile.clone().context("Pair a device first.")?;
        ensure!(
            !profile.revoked(),
            "This device was removed from the workspace."
        );
        // A rename in a different workspace is signed with this workspace's
        // own key when foreground sync next starts.
        let renamed = if self.pairing.is_none()
            && let Some(name) = identity::existing(store)
            && profile.name() != name
        {
            profile.rename(name)?;
            true
        } else {
            false
        };
        profile.addr = addr;
        let server = listen(&mut profile, ctx)?;
        if renamed || Some(profile.addr) != saved {
            store.set_lan_settings(Some(&profile.bytes()?))?;
        }
        if renamed {
            self.clear_join();
        }
        self.name = profile.name().to_owned();
        self.profile = Some(profile);
        self.listener = Some(server);
        self.announce();
        self.check_network = Some(Instant::now() + Duration::from_secs(5));
        ctx.request_repaint_after(Duration::from_secs(5));
        self.resume = None;
        self.error = None;
        self.status = None;
        Ok(())
    }

    fn maintain_listener(&mut self, ctx: &egui::Context, store: &mut Store) {
        if let Some(check) = self.check_network {
            if Instant::now() >= check
                && let Some(profile) = &self.profile
            {
                if self.listener.as_ref().is_none_or(|server| !server.active())
                    || !sync::discovery::device_address(Some(profile.addr))
                        .is_ok_and(|next| next.ip() == profile.addr.ip())
                {
                    self.beacon = None;
                    self.incoming = None;
                    self.inbound = None;
                    self.listener = None;
                    self.clear_join();
                    self.resume = Some(Instant::now());
                    self.check_network = None;
                } else {
                    if self.beacon.as_ref().is_none_or(|beacon| !beacon.active()) {
                        self.beacon = None;
                        self.announce();
                    }
                    self.check_network = Some(Instant::now() + Duration::from_secs(5));
                }
            }
            if let Some(check) = self.check_network {
                ctx.request_repaint_after(check.saturating_duration_since(Instant::now()));
            }
        }
        let Some(due) = self.resume else { return };
        if self.listener.is_some() {
            self.resume = None;
            return;
        }
        if Instant::now() < due {
            ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
            return;
        }
        // Offline is normal. Wait for a suitable interface, without turning
        // each automatic retry into a new error in the settings panel.
        if sync::discovery::device_address(self.profile.as_ref().map(|p| p.addr)).is_err() {
            let retry = Duration::from_secs(5);
            self.resume = Some(Instant::now() + retry);
            ctx.request_repaint_after(retry);
            return;
        }
        match self.start(ctx, store) {
            Ok(()) => (),
            Err(e) => {
                self.resume = Some(Instant::now() + Duration::from_secs(2));
                ctx.request_repaint_after(Duration::from_secs(2));
                self.error = Some(format!("{e}. Retrying…"));
            }
        }
    }

    fn launch(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(&Stop) -> Result<Outcome> + Send + 'static,
    ) {
        let targets = self
            .profile
            .as_ref()
            .filter(|_| self.pairing.is_none())
            .map(|p| p.peers().into_keys().collect())
            .unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        let stop = Stop::new();
        let cancel = stop.clone();
        let ctx = ctx.clone();
        #[cfg(target_os = "android")]
        self.mobile.listen();
        std::thread::spawn(move || {
            let _ = tx.send(work(&cancel));
            ctx.request_repaint();
        });
        self.job = Some(Task { stop, rx, targets });
        self.error = None;
    }

    pub(super) fn is_configured(&self) -> bool {
        self.profile.is_some()
    }

    pub(super) fn linked_device_count(&self) -> usize {
        self.profile
            .as_ref()
            .map_or(0, |profile| profile.peers().len())
    }

    fn review_import(&mut self, source: &Arc<Workspace>) -> Result<()> {
        let Some(Step::Options(review)) = self.step() else {
            bail!("Review the invitation first.")
        };
        let destination = review.info();
        let source_id = source
            .library
            .workspace_id
            .context("Save the current workspace first.")?;
        let mut known = Workspace::default();
        known.library.workspace_id = Some(destination.id);
        known
            .library
            .merged_sources
            .clone_from(&destination.merged_sources);
        known.check_merge_identity(source_id, &source.library.merged_sources)?;
        source.check_merge_source(source_id)?;
        self.import_review = Some(ImportReview {
            source: source.clone(),
            source_id,
            counts: source.merge_preview(),
            consent: false,
        });
        Ok(())
    }

    fn validate_copy_password(&self) -> Result<()> {
        if self.set_password {
            ensure!(
                !self.password.trim().is_empty(),
                "Enter a non-blank password"
            );
            ensure!(self.password == self.confirm, "The passwords do not match");
        } else {
            ensure!(
                self.password.is_empty() && self.confirm.is_empty(),
                "Check the password setting for this copy."
            );
        }
        Ok(())
    }

    fn join(&mut self, ctx: &egui::Context, path: PathBuf, saved: &Arc<Workspace>) -> Result<()> {
        ensure!(
            self.job.is_none() && self.review.is_none(),
            "Finish the current sync before pairing"
        );
        let import = if self.merge {
            let review = self
                .import_review
                .as_ref()
                .filter(|r| r.consent)
                .context("Review and confirm what you want to share first.")?;
            if !Arc::ptr_eq(&review.source, saved) && review.source != *saved {
                self.import_review = None;
                bail!("Your workspace changed. Review the updated contents before sharing.");
            }
            Some((review.source.clone(), review.source_id))
        } else {
            None
        };
        ensure!(
            !path.try_exists()?,
            "Could not create a new workspace. Try joining again."
        );
        self.validate_copy_password()?;
        let Step::Options(review) = self.take_step(Step::Receiving)? else {
            bail!("Review the invitation first.")
        };
        let password = self
            .set_password
            .then(|| std::mem::take(&mut self.password));
        self.confirm = Default::default();
        self.launch(ctx, move |stop| {
            let key = password
                .as_ref()
                .map(|p| crate::security::credentials(p))
                .transpose()?;
            let origin = import
                .as_ref()
                .map(|(w, id)| (*id, w.library.merged_sources.clone()));
            let (mut joined, receipt) = review.join(stop, origin)?;
            // Preserve the linked copy if the import cannot fit.
            let merged = import.map(|(source, id)| joined.merge_source(&source, id));
            Ok(Outcome::Joined(
                Box::new((joined, receipt)),
                path,
                key,
                merged,
            ))
        });
        Ok(())
    }

    fn run(&mut self, ctx: &egui::Context, store: &Store, before: &Arc<Workspace>) -> Result<()> {
        ensure!(self.job.is_none(), "Sync is already running");
        ensure!(self.review.is_none(), "Review the pending conflicts first");
        let profile = self.profile.as_ref().context("Pair a device first")?;
        ensure!(
            !profile.revoked(),
            "This device was removed from the workspace."
        );
        let snapshot = self.session.read(profile, store, before)?;
        self.launch(ctx, move |_| {
            Ok(Outcome::Prepared(Box::new(snapshot.prepare()?)))
        });
        Ok(())
    }
}

fn valid_name(value: &str) -> bool {
    sync::valid_device_name(value.trim())
}

#[cfg(windows)]
fn start_background_sync() -> Result<()> {
    let program = env::current_exe()?.with_file_name("parchmentd.exe");
    std::process::Command::new(program).spawn().context(
        "Could not start parchmentd.exe. Reinstall Parchment to restore the sync helper.",
    )?;
    Ok(())
}

impl Notebook {
    pub(super) fn lan_settings(&mut self, ui: &mut Ui) {
        if self.lan.name.is_empty() {
            self.lan.name = identity::load(&self.store).unwrap_or_else(|error| {
                self.lan.error = Some(format!("Couldn’t load this device’s name. {error}"));
                identity::default_name()
            });
        }
        self.lan.poll_discovery(ui.ctx());
        #[cfg(not(target_os = "android"))]
        {
            self.lan.daemon_running = self.lan.background.is_some() && sync::background::running();
        }
        let (label, tint, _) = self.lan.summary(&self.saved, self.dirty.is_some(), false);
        if let Some(action) = self.lan.show(ui, (label, tint), self.workspace.name()) {
            self.lan.error = None;
            if let Err(e) = self.lan_action(ui.ctx(), action) {
                self.lan.report_failure(e);
            }
            ui.ctx().request_repaint();
        }
    }

    fn lan_action(&mut self, ctx: &egui::Context, action: Action) -> Result<()> {
        if !matches!(action, Action::Run | Action::Cancel) {
            ensure!(
                self.complete_save(true),
                "Could not finish the pending save"
            );
        }
        if matches!(action, Action::ReviewMerge | Action::Confirm) {
            ensure!(
                self.workspace.library.workspace_id.is_some(),
                "Missing workspace identity"
            );
        }
        if matches!(
            action,
            Action::ReviewMerge
                | Action::Auto(true)
                | Action::Confirm
                | Action::Join
                | Action::Resolve
                | Action::Background(true)
                | Action::Rename
                | Action::Revoke(_)
        ) {
            ensure!(self.flush(), "Save this workspace before syncing");
        }
        match action {
            Action::Cancel => {
                self.lan.requested = false;
                self.lan.job = None;
                self.lan.deferred = None;
                self.lan.next = Some(Instant::now() + INTERVAL);
                if self.lan.pairing.is_some() {
                    self.lan.clear_join();
                }
            }
            Action::Discard => {
                self.lan.review = None;
                self.lan.pause();
                self.lan.status = Some("Sync paused. Choose Sync now to compare again.".into());
            }
            Action::Background(false) => self.lan.disable_background()?,
            Action::Background(true) => {
                let profile = self.lan.profile.as_ref().context("Pair a device first")?;
                let lease = sync::background::Lease::enable(&self.store, profile)?;
                #[cfg(target_os = "android")]
                if let Err(error) = crate::android_sync::schedule() {
                    lease.disable()?;
                    return Err(error);
                }
                #[cfg(windows)]
                if !sync::background::running()
                    && let Err(error) = start_background_sync()
                {
                    lease.disable()?;
                    return Err(error);
                }
                self.lan.background = Some(lease);
                self.lan.status = None;
                self.lan.schedule_resume();
            }
            #[cfg(target_os = "android")]
            Action::Extended(enabled) => {
                crate::android_sync::set_extended(enabled)?;
                self.lan.mobile.refresh();
            }
            Action::Invite(id) => self.lan.invite(ctx, id)?,
            Action::Accept => self.lan.accept(ctx)?,
            Action::Confirm => self.lan.confirm(ctx, &self.saved)?,
            Action::ReviewMerge => self.lan.review_import(&self.saved)?,
            Action::Join => self.lan.join(
                ctx,
                workspace_catalog::new_path(self.store.path()),
                &self.saved,
            )?,
            Action::Forget => {
                self.lan.disable_background()?;
                self.lan.pause();
                self.store.set_lan_settings(None)?;
                self.lan = Lan::open(&self.store);
                self.lan.status = Some("Disconnected. Your local notes are unchanged.".into());
            }
            Action::Revoke(id) => {
                let mut profile = self.lan.profile.clone().context("Missing sync settings")?;
                profile.revoke(id)?;
                self.store.set_lan_settings(Some(&profile.bytes()?))?;
                self.lan.profile = Some(profile);
                self.lan.job = None;
                self.lan.deferred = None;
                self.lan.reconcile_grants();
                self.lan.confirm_revoke = None;
                self.lan.next = Some(Instant::now());
                self.lan.status =
                    Some("Access revoked. Other devices will apply this when they sync.".into());
            }
            Action::Rename => {
                let name = self.lan.editing_name.as_deref().unwrap_or_default().trim();
                ensure!(valid_name(name), "Enter a valid device name.");
                if let Some(mut profile) = self.lan.profile.clone() {
                    profile.rename(name.to_owned())?;
                    self.store.set_lan_settings(Some(&profile.bytes()?))?;
                    self.lan.profile = Some(profile);
                    self.lan.next = Some(Instant::now());
                }
                self.lan.name = name.to_owned();
                self.lan.clear_join();
                identity::rename(&self.store, &self.lan.name)?;
                self.lan.status = Some("Device name updated.".into());
            }
            Action::Auto(true) => self.lan.schedule_resume(),
            Action::Auto(false) => self.lan.pause(),
            Action::Run => {
                if !self.lan.auto && self.lan.background.is_some() {
                    self.lan.schedule_resume();
                }
                self.lan.requested = true;
                ctx.request_repaint();
            }
            Action::Resolve => {
                let applied = sync::resolve(
                    self.lan.review.as_mut().context("No pending conflicts")?,
                    self.lan.profile.as_ref().context("Missing sync settings")?,
                    &mut self.store,
                    &self.saved,
                    self.recent_page,
                )?;
                self.lan.review = None;
                self.apply_exchange(ctx, applied, false);
                self.lan.schedule_resume();
            }
        }
        Ok(())
    }
}

impl Notebook {
    // A sync is not an edit gesture. Reconcile routes before drawing and
    // discard stale undo deltas so undo cannot revert another device's work.
    fn accept_snapshot(&mut self, ctx: &egui::Context, next: Arc<Workspace>, reopened: bool) {
        if !reopened && self.workspace == *next {
            return;
        }
        self.sync_ai(ctx);
        for tab in &mut self.tabs.items {
            let changed = match tab.route {
                Route::Page(id) | Route::Record { page: id, .. } => {
                    reopened || self.workspace.pages.get(&id) != next.pages.get(&id)
                }
                _ => false,
            };
            if changed {
                tab.editor = Default::default();
                tab.locked_preview = None;
                tab.focus_title = None;
                tab.keyboard_focus = None;
            }
        }
        let renamed = next.name() != self.workspace.name();
        self.workspace = (*next).clone();
        self.saved = next;
        if renamed {
            self.remember_workspace();
        }
        self.tabs.reconcile(&self.workspace);
        self.recent_page = first_page(&self.workspace, self.recent_page);
        self.undo.clear();
        self.redo.clear();
        self.last_typing = None;
        self.page_history = None;
        self.replace = None;
        self.pending_open = None;
        self.record_layout = None;
        self.automation_manager = None;
        self.mark_dirty();
        self.dirty = None;
        self.save_error = None;
        if let Some(search) = &mut self.search {
            search.invalidate();
        }
    }

    fn receive_lan(&mut self, ctx: &egui::Context, outcome: Outcome) -> Result<()> {
        match outcome {
            Outcome::Accepted(accepted) => {
                self.lan.close_browser();
                self.lan.advance(Step::Confirm(*accepted))?;
            }
            Outcome::Preview(review) => self.lan.advance(Step::Options(*review))?,
            Outcome::Register(registration, provisional) => {
                ensure!(self.flush(), "Save the workspace before pairing.");
                let profile = self.lan.profile.clone().unwrap_or(*provisional);
                let snapshot = self.lan.session.read(&profile, &self.store, &self.saved)?;
                self.lan.advance(Step::Preparing)?;
                self.lan.launch(ctx, move |_| {
                    let staged = registration.prepare(snapshot)?;
                    Ok(Outcome::Enroll(Box::new(staged), Box::new(profile)))
                });
            }
            Outcome::Enroll(staged, provisional) => {
                ensure!(self.flush(), "Save the workspace before pairing.");
                let mut profile = self.lan.profile.clone().unwrap_or(*provisional);
                let transfer = staged.commit(&mut profile, &mut self.store, self.recent_page)?;
                let id = transfer.recipient();
                self.lan.profile = Some(profile);
                self.lan.advance(Step::Sending)?;
                self.lan.schedule_resume();
                self.lan.launch(ctx, move |stop| {
                    transfer.send(stop).context("Device linked, but the other device did not confirm saving its copy. Check it before reconnecting.")?;
                    Ok(Outcome::Sent(id))
                });
            }
            Outcome::Sent(id) => {
                self.lan.clear_join();
                self.lan.presence.record(&[id], &self.saved, false);
                self.lan.status = Some("Device paired.".into());
                self.lan.next = Some(Instant::now());
            }
            Outcome::Joined(join, path, key, merged) => {
                self.lan.clear_join();
                ensure!(
                    self.flush(),
                    "Save the current workspace before opening the linked copy"
                );
                let (join, receipt) = *join;
                let settings = join.profile.bytes()?;
                Store::create_synced(&path, &join.workspace, key.clone(), &settings, &join.base)?;
                // A lost acknowledgement cannot invalidate a durable copy.
                std::thread::spawn(move || {
                    let _ = receipt.saved();
                });
                let named = join.workspace.name().to_owned();
                workspace_catalog::remember(
                    &path,
                    &named,
                    self.hide_workspace_name && key.is_some(),
                )?;
                self.apply_file_action(ctx, &FileDialog::open_synced(path), key)
                    .with_context(|| {
                        format!(
                            "Linked copy of “{named}” saved. Open it in Workspaces to continue."
                        )
                    })?;
                self.status = Some(match merged {
                    None => Notice::success(
                        "Device paired",
                        format!("Opened “{named}”. Your other workspace is unchanged."),
                    ),
                    Some(Ok(())) => Notice::success(
                        "Workspaces merged",
                        format!(
                            "Copied into “{named}”. Changes will sync with linked devices. Your original is still in Workspaces."
                        ),
                    ),
                    Some(Err(e)) => Notice::error(
                        "Joined without merging",
                        format!(
                            "No local content was shared. Your original is still in Workspaces. {e}"
                        ),
                    ),
                });
            }
            Outcome::Prepared(staged) => {
                if self.store.lan_revision() != staged.revision() {
                    return self.lan.run(ctx, &self.store, &self.saved);
                }
                self.submit_lan(ctx, (*staged).into(), None, false)?;
            }
            Outcome::Updated(report, sent) => self.stage_merge(ctx, report, sent)?,
            Outcome::Merged {
                staged,
                report,
                sent,
            } => {
                // Edits can arrive during the network round AND during replay.
                // Reuse the downloaded parcels if we need a newer local base.
                if self.dirty.is_some() {
                    self.lan.deferred = Some(Box::new(Outcome::Merged {
                        staged,
                        report,
                        sent,
                    }));
                    self.autosave(ctx);
                    return Ok(());
                }
                if self.store.lan_revision() != staged.revision() {
                    return self.stage_merge(ctx, report, sent);
                }
                let stale = !sent.ptr_eq(&Arc::downgrade(&self.saved));
                self.submit_lan(ctx, (*staged).into(), None, stale)?;
            }
        }
        Ok(())
    }

    fn apply_exchange(&mut self, ctx: &egui::Context, applied: sync::Applied, stale: bool) {
        let changed = applied.workspace.is_some();
        if let Some(workspace) = applied.workspace
            && !Arc::ptr_eq(&workspace, &self.saved)
        {
            self.accept_snapshot(ctx, workspace, false);
        }
        self.lan
            .presence
            .record(&applied.contacts, &self.saved, stale);
        if !self.lan.reconcile_grants() {
            ctx.request_repaint();
            return;
        }
        if let Some(review) = applied.review {
            self.lan.stop_io();
            self.lan.review = Some(review);
            self.lan.status = None;
            if self.settings_tab != SettingsTab::Sync
                || !matches!(self.workspace_dialog, Some(WorkspaceDialog::Settings))
            {
                self.status = Some(Notice::error(
                    "Sync paused",
                    "Review conflicting edits in Settings → LAN sync.",
                ));
            }
        } else {
            if !applied.contacts.is_empty() {
                self.lan.error = None;
                self.lan.status = Some(format!(
                    "Last sync · {}",
                    chrono::Local::now().format("%H:%M:%S")
                ));
            } else if !changed {
                self.lan.status = Some("Waiting for nearby devices".into());
            }
            if self.lan.auto && (changed || stale) {
                // Forward newly received operations without waiting for the
                // next periodic poll, but do not loop on empty exchanges.
                self.lan.next = Some(Instant::now() + Duration::from_secs(1));
            }
        }
        ctx.request_repaint();
    }

    fn process_lan(&mut self, ctx: &egui::Context) -> Result<()> {
        self.lan.check_pairing(ctx)?;
        if !self.complete_save(false) || self.lan.review.is_some() || self.save_error.is_some() {
            return Ok(());
        }
        self.lan.maintain_listener(ctx, &mut self.store);
        // A file chooser may still deliver a replacement to a block or a page
        // by ID. Let it finish before comparing or applying a remote snapshot.
        if (self.lan.listener.is_some() || self.lan.busy() || self.lan.auto)
            && (self.transfers.busy()
                || self.image_picker.busy()
                || self.documents.is_some()
                || self.protection.busy())
        {
            ctx.request_repaint_after(Duration::from_millis(250));
            return Ok(());
        }
        if let Some(outcome) = self.lan.deferred.take() {
            self.receive_lan(ctx, *outcome)?;
            ctx.request_repaint();
            return Ok(());
        }
        if self.lan.requested {
            if self.dirty.is_some() {
                self.autosave(ctx);
            } else {
                self.lan.requested = false;
                self.lan.run(ctx, &self.store, &self.saved)?;
            }
            return Ok(());
        }
        self.poll_inbound(ctx)?;
        if self.lan.committing() || self.lan.incoming.is_some() {
            return Ok(());
        }
        if let Some(job) = &self.lan.job {
            let result = match job.rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Sync interrupted. Try again."))
                }
            };
            self.lan.job = None;
            self.lan.next = Some(Instant::now() + INTERVAL);
            let result = result.and_then(|outcome| self.receive_lan(ctx, outcome));
            if result.is_err() && self.lan.pairing.is_some() {
                self.lan.clear_join();
            }
            result?;
            ctx.request_repaint();
            return Ok(());
        }
        if self.lan.auto
            && self.lan.pairing.is_none()
            && self.lan.job.is_none()
            && self.lan.listener.is_some()
            && self.lan.review.is_none()
        {
            // Send local edits promptly, even if no peer asks us first.
            // Coalesce repeated saves while typing instead of running a round
            // for every keystroke. An unchanged workspace polls less often.
            let saved = Arc::downgrade(&self.saved);
            if !self.lan.observed.ptr_eq(&saved) {
                self.lan.observed = saved;
                if let Some(next) = &mut self.lan.next {
                    *next = (*next).min(Instant::now() + Duration::from_secs(2));
                }
            }
            let due = self.lan.next.unwrap_or_else(Instant::now);
            if due <= Instant::now() {
                self.lan.next = Some(Instant::now() + INTERVAL);
                if self
                    .lan
                    .profile
                    .as_ref()
                    .is_some_and(|p| !p.peers().is_empty())
                {
                    if self.dirty.is_some() {
                        self.lan.next = Some(Instant::now());
                        self.autosave(ctx);
                    } else {
                        self.lan.run(ctx, &self.store, &self.saved)?;
                    }
                } else {
                    ctx.request_repaint_after(INTERVAL);
                }
            } else {
                ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
            }
        }
        Ok(())
    }

    pub(super) fn poll_lan(&mut self, ctx: &egui::Context) {
        if (self.lan.browser.is_some() || self.lan.pairing.is_some())
            && (self.settings_tab != SettingsTab::Sync
                || !matches!(self.workspace_dialog, Some(WorkspaceDialog::Settings)))
        {
            self.lan.clear_join();
        }
        #[cfg(target_os = "android")]
        if self.lan.listener.is_none()
            && self.lan.browser.is_none()
            && self.lan.job.is_none()
            && self.lan.scan_results.is_none()
        {
            self.lan.mobile.release();
        }
        self.notify_connections(ctx);
        if let Err(e) = self.process_lan(ctx) {
            self.lan.report_failure(e);
            if self.lan.auto {
                self.lan.next = Some(Instant::now() + INTERVAL);
                ctx.request_repaint_after(INTERVAL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_local_protection_preserves_paused_sync_and_cancels_old_invitations() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut store, _, _) = Store::open(&dir.path().join("local.sqlite3"))?;
        let profile = Profile::new("127.0.0.1:0".parse()?, "Phone".into())?;
        store.set_lan_settings(Some(&profile.bytes()?))?;
        let mut lan = Lan::open(&store);
        lan.pause();
        store.protect(Some((Zeroizing::new([8; 32]), [9; 16])))?;
        lan.protection_changed(&store)?;
        assert!(lan.protected && !lan.auto && lan.resume.is_none());
        assert_eq!(lan.profile.as_ref().unwrap().id(), profile.id());
        lan.schedule_resume();
        lan.browser = Some(pairing::Browser::open(
            nearby::address(Some(&profile))?,
            "Phone".into(),
            Some(&profile),
            || {},
        )?);
        store.protect(None)?;
        lan.protection_changed(&store)?;
        assert!(!lan.protected && lan.auto && lan.resume.is_some());
        assert!(lan.browser.is_none());
        Ok(())
    }

    #[test]
    fn merge_consent_is_specific_to_the_reviewed_copy_and_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let mut app = Notebook::open(&dir.path().join("original.sqlite3"), None, false)?;
        let mut host = Notebook::open(&dir.path().join("host.sqlite3"), None, false)?;
        test_pair::request(&ctx, &mut host, &mut app)?;
        test_pair::approve(&ctx, &mut host, &mut app)?;
        assert!(!app.lan.merge);
        app.lan.merge = true;
        assert!(app.lan_action(&ctx, Action::Join).is_err());
        app.lan_action(&ctx, Action::ReviewMerge)?;
        let preview = app.lan.import_review.as_ref().unwrap();
        assert!(!preview.consent);
        assert!(app.lan_action(&ctx, Action::Join).is_err());
        app.lan.import_review.as_mut().unwrap().consent = true;
        app.workspace.add_page("Not in preview", None);
        app.mark_dirty();
        let err = app.lan_action(&ctx, Action::Join).unwrap_err();
        assert!(err.to_string().contains("changed"));
        assert!(app.lan.job.is_none() && app.lan.import_review.is_none());
        app.lan_action(&ctx, Action::ReviewMerge)?;
        assert_eq!(app.lan.import_review.as_ref().unwrap().counts.pages, 2);
        app.lan.clear_join();
        assert!(!app.lan.merge && app.lan.import_review.is_none() && app.lan.pairing.is_none());
        Ok(())
    }

    #[test]
    fn edits_during_an_outgoing_exchange_survive_and_are_sent_next_time() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let (mut phone, mut tablet) = test_pair::paired(&ctx, dir.path())?;
        let path = tablet.store.path().to_owned();
        let deadline = Instant::now() + Duration::from_secs(20);
        let remote = phone.workspace.add_page("From phone", None);
        phone.mark_dirty();
        assert!(phone.flush());
        let mut late = None;
        for pass in 0..2 {
            tablet.lan.run(&ctx, &tablet.store, &tablet.saved)?;
            if pass == 0 {
                late = Some(tablet.workspace.add_page("Typed while syncing", None));
                tablet.mark_dirty();
            }
            while tablet.lan.busy() {
                ensure!(Instant::now() < deadline, "Timed out syncing tablet");
                phone.process_lan(&ctx)?;
                tablet.process_lan(&ctx)?;
                std::thread::sleep(Duration::from_millis(3));
            }
            assert!(tablet.lan.review.is_none());
            assert!(tablet.workspace.pages.contains_key(&late.unwrap()));
            assert!(tablet.workspace.pages.contains_key(&remote));
        }
        assert!(phone.workspace.pages.contains_key(&late.unwrap()));
        assert_eq!(Store::open(&path)?.1, tablet.workspace);
        Ok(())
    }

    #[test]
    fn an_incoming_removal_cancels_an_outgoing_round_and_discards_its_reply() -> Result<()> {
        let mut lan = Lan {
            profile: Some(Profile::new("127.0.0.1:0".parse()?, "Phone".into())?),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let removed = crate::model::new_id();
        lan.job = Some(Task {
            stop: Stop::new(),
            rx,
            targets: vec![removed],
        });
        lan.presence
            .record(&[removed], &Arc::new(Workspace::default()), false);
        assert!(lan.reconcile_grants());
        assert!(lan.job.is_none() && lan.next.is_some());
        assert!(!lan.presence.recent(removed));
        assert!(tx.send(Err(anyhow::anyhow!("stale"))).is_err());
        Ok(())
    }

    #[test]
    fn invalid_pairing_can_be_forgotten_without_erasing_notes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("local.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        app.workspace
            .pages
            .get_mut(&app.recent_page.unwrap())
            .unwrap()
            .title = "My notes".into();
        app.mark_dirty();
        assert!(app.flush());
        app.store.set_lan_settings(Some(b"invalid settings"))?;
        app.lan = Lan::open(&app.store);
        assert!(app.lan.invalid_profile && !app.lan.auto);
        app.lan_action(&egui::Context::default(), Action::Forget)?;
        assert!(!app.lan.invalid_profile);
        assert_eq!(app.store.lan_settings()?, None);
        assert_eq!(Store::open(&path)?.1, app.workspace);
        Ok(())
    }

    #[test]
    fn reopened_peer_resumes_automatically_and_renames_locally() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("phone.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let profile = Profile::new("127.0.0.1:0".parse()?, "Phone".into())?;
        app.store.set_lan_settings(Some(&profile.bytes()?))?;
        app.lan = Lan::open(&app.store);
        assert!(app.lan.auto && app.lan.resume.is_some());
        let ctx = egui::Context::default();
        app.lan.editing_name = Some("Kitchen".into());
        app.lan_action(&ctx, Action::Rename)?;
        let restored = Profile::read(app.store.lan_settings()?.unwrap())?;
        assert_eq!(restored.id(), profile.id());
        assert_eq!(restored.name(), "Kitchen");
        assert_eq!(identity::load(&app.store)?, "Kitchen");
        identity::rename(&app.store, "Dining room")?;
        app.lan_action(&ctx, Action::Auto(false))?;
        assert!(!app.lan.auto && app.lan.resume.is_none());
        app.lan_action(&ctx, Action::Auto(true))?;
        app.poll_lan(&ctx);
        assert!(app.lan.listener.is_some());
        assert_eq!(
            Profile::read(app.store.lan_settings()?.unwrap())?.name(),
            "Dining room"
        );
        Ok(())
    }

    #[test]
    fn saved_temporary_port_is_replaced_with_the_shared_port() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut store, _, _) = Store::open(&dir.path().join("host.sqlite3"))?;
        let occupied = std::net::TcpListener::bind("127.0.0.1:0")?;
        let mut peer = Profile::new(occupied.local_addr()?, "Phone".into())?;
        peer.addr = occupied.local_addr()?;
        let mut lan = Lan {
            profile: Some(peer),
            ..Default::default()
        };
        lan.schedule_resume();
        lan.maintain_listener(&egui::Context::default(), &mut store);
        assert!(lan.listener.is_some() && lan.error.is_none());
        let saved = Profile::read(store.lan_settings()?.unwrap())?;
        assert_ne!(saved.addr, occupied.local_addr()?);
        assert!(saved.addr.ip().is_loopback());
        assert_eq!(saved.addr.port(), sync::PORT);
        assert!(std::net::TcpListener::bind(saved.addr).is_err());
        lan.pause();
        Ok(())
    }

    #[test]
    fn pausing_stops_the_listener_and_forgets_temporary_secrets() -> Result<()> {
        let ctx = egui::Context::default();
        let mut peer = Profile::new("127.0.0.1:0".parse()?, "Phone".into())?;
        let server = listen(&mut peer, &ctx)?;
        let mut lan = Lan {
            listener: Some(server),
            browser: Some(pairing::Browser::open(
                peer.addr,
                "Phone".into(),
                Some(&peer),
                || {},
            )?),
            auto: true,
            password: Zeroizing::new("temporary".into()),
            ..Default::default()
        };
        lan.pause();
        assert!(lan.password.is_empty() && !lan.auto && lan.browser.is_none());
        assert!(lan.listener.is_none());
        Ok(())
    }
}
