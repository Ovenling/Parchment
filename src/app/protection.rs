//! The lock screen replaces the editor. A locked startup never opens the
//! workspace, and an idle lock drops the database and its derived key.
use super::*;
use crate::security::{
    self, Credentials, WorkspaceId,
    quick::{self, Method},
};
use ring::hmac;
use std::{sync::mpsc, time::SystemTime};
use workspace_dialog::{SwitchResult, Switcher};
use zeroize::Zeroizing;

mod pin;
mod settings;
#[cfg(test)]
mod switching_tests;
pub(super) use settings::Settings;

pub(super) enum Shell {
    Open(Box<Notebook>, SystemTime),
    Locked(Box<Locked>),
}

pub(super) struct Locked {
    prompt: Unlock,
    switcher: Option<Switcher>,
    locator: Option<PathBuf>,
    preferences: Preferences,
    desktop: desktop::Desktop,
    capture: Option<capture::Capture>,
    // Never discard unsaved edits on a disk failure. Keep them behind the
    // same gate until the user unlocks and can use Save a copy.
    unsaved: Option<Box<Notebook>>,
}

fn clear_editor(ctx: &egui::Context) {
    egui::Popup::close_all(ctx);
    ctx.memory_mut(|m| {
        m.stop_text_input();
        m.data.clear();
        m.caches = Default::default();
        m.reset_areas();
    });
    ctx.clear_animations();
    ctx.forget_all_images();
    ctx.input_mut(|input| input.events.clear());
    ctx.request_repaint();
}

impl Shell {
    pub(super) fn open(
        path: &Path,
        locator: Option<PathBuf>,
        example: bool,
        capture: bool,
    ) -> Result<Self> {
        if let Some(prompt) = Unlock::probe(path)? {
            let mut desktop = desktop::Desktop::default();
            desktop.compact = capture;
            let preferences = preferences::config_path()
                .and_then(|path| Preferences::read(&path).ok())
                .unwrap_or_default();
            return Ok(Self::Locked(Box::new(Locked {
                prompt,
                switcher: None,
                locator,
                preferences,
                desktop,
                capture: None,
                unsaved: None,
            })));
        }
        let mut app = Notebook::open(path, locator, example)?;
        app.load_preferences();
        if capture {
            app.desktop.compact = true;
            app.open_capture(false);
        }
        Ok(Self::Open(Box::new(app), SystemTime::now()))
    }

    pub(super) fn preferences(&self) -> &Preferences {
        match self {
            Self::Open(app, _) => &app.preferences,
            Self::Locked(screen) => &screen.preferences,
        }
    }

    pub(super) fn connect_desktop(&mut self, ctx: &egui::Context) -> Result<()> {
        match self {
            Self::Open(app, _) => app.connect_desktop(ctx),
            Self::Locked(screen) => {
                if let Err(e) = screen.desktop.connect(ctx, &screen.prompt.path) {
                    if screen.desktop.compact {
                        return Err(e);
                    }
                    screen.prompt.error = Some(format!("Desktop capture unavailable. {e}"));
                }
                Ok(())
            }
        }
    }

    fn check_lock(&mut self, ctx: &egui::Context, now: SystemTime) {
        let Self::Open(app, last) = self else { return };
        let Some((_, id)) = app.store.credentials() else {
            *last = now;
            return;
        };
        let minutes = app.preferences.lock_minutes.unwrap_or(5);
        let timeout = Duration::from_secs(u64::from(minutes) * 60);
        // Check before processing the first input after e.g. suspend. A clock
        // adjustment backwards also errs on the side of locking.
        let elapsed = now.duration_since(*last).unwrap_or(Duration::MAX);
        if !app.protection.lock_requested && (timeout.is_zero() || elapsed < timeout) {
            if ctx.input(|i| {
                i.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { pressed: true, .. }
                            | egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::PointerButton { .. }
                            | egui::Event::PointerMoved(_)
                            | egui::Event::MouseWheel { .. }
                            | egui::Event::Touch { .. }
                    )
                })
            }) {
                *last = now;
            }
            if !timeout.is_zero() {
                ctx.request_repaint_after(
                    timeout.saturating_sub(now.duration_since(*last).unwrap_or_default()),
                );
            }
            return;
        }
        app.complete_save(true);
        app.lan.pause_for_lock();
        app.reset_ai(ctx);
        let saved = app.flush();
        app.writer = None;
        let preferences = app.preferences.clone();
        app.update_preferences(ctx, &preferences, true);
        app.protection = Default::default();
        app.workspace_dialog = None;
        let mut prompt = Unlock::new(app.store.path(), id);
        if !preferences.mute_locked_reminders {
            // If the machine slept through the idle deadline, include
            // reminders that came due after that deadline.
            let since = if !timeout.is_zero() && elapsed >= timeout {
                last.checked_add(timeout).unwrap_or(now).min(now)
            } else {
                now
            };
            prompt.reminders =
                desktop::LockedReminders::start(&app.workspace, ctx, since, preferences.sound);
        }
        if !saved {
            app.lan.pause();
            // The file may have moved or become unreadable. Authenticate against
            // the key of the held editor, never against a replacement file.
            let (key, _) = app.store.credentials().expect("encrypted workspace");
            prompt.recovery = Some(hmac::sign(
                &hmac::Key::new(hmac::HMAC_SHA256, key.as_ref()),
                &id,
            ));
            prompt.error =
                Some("Saving failed. Unlock to recover your edits before quitting.".into());
        }
        let screen = Locked {
            prompt,
            switcher: None,
            locator: app.locator.clone(),
            preferences,
            desktop: std::mem::take(&mut app.desktop),
            capture: app.capture.take(),
            unsaved: None,
        };
        let previous = std::mem::replace(self, Self::Locked(Box::new(screen)));
        if !saved
            && let Self::Open(app, _) = previous
            && let Self::Locked(screen) = self
        {
            screen.unsaved = Some(app);
        }
        clear_editor(ctx);
    }
}

impl Locked {
    fn switch_blocker(&self) -> Option<&'static str> {
        if self.unsaved.is_some() {
            Some("Unlock and save your pending edits before switching workspaces.")
        } else if self
            .capture
            .as_ref()
            .is_some_and(capture::Capture::has_draft)
        {
            Some("Unlock and finish your Quick Capture draft before switching workspaces.")
        } else {
            None
        }
    }

    fn start_switch(&mut self, ctx: &egui::Context) {
        if let Some(message) = self.switch_blocker() {
            self.prompt.error = Some(message.into());
            ctx.request_repaint();
            return;
        }
        // Discard partial credentials and release the on-screen keyboard.
        // The original lock and its reminders survive cancellation or failure.
        self.prompt.switch(Prompt::initial(self.prompt.status), ctx);
        ctx.memory_mut(|m| m.stop_text_input());
        self.switcher = Some(Switcher::for_path(&self.prompt.path));
    }

    fn open_destination(
        &self,
        ctx: &egui::Context,
        path: &Path,
        credentials: Option<Credentials>,
    ) -> Result<Box<Notebook>> {
        if let Some(message) = self.switch_blocker() {
            bail!("{message}");
        }
        anyhow::ensure!(
            path.metadata()
                .is_ok_and(|file| file.is_file() && file.len() > 0)
                && desktop::workspace_key(path) != desktop::workspace_key(&self.prompt.path),
            "This workspace is no longer available."
        );
        if self.desktop.connected_elsewhere(path) {
            bail!("This workspace is open in another Parchment window.");
        }
        // Never reopen the original editor or pass its credentials, desktop
        // listener, or capture state into a different workspace.
        let mut app = Notebook::open_keyed(path, self.locator.clone(), false, credentials)?;
        app.load_preferences();
        app.desktop.compact = self.desktop.compact;
        app.connect_window(ctx)?;
        workspace_paths::remember(self.locator.as_deref(), path)?;
        app.configure_reminders();
        if app.desktop.compact {
            app.open_capture(false);
        }
        Ok(Box::new(app))
    }

    fn show(&mut self, ctx: &egui::Context) -> Option<Box<Notebook>> {
        if let Some(mut picker) = self.switcher.take() {
            match picker.pick(ctx, None) {
                Some(SwitchResult::Close) => {
                    self.prompt.focus = true;
                    ctx.request_repaint();
                    return None;
                }
                Some(SwitchResult::Open(path, key)) => match self.open_destination(ctx, &path, key)
                {
                    Ok(app) => return Some(app),
                    Err(error) => {
                        picker.failed(error);
                        ctx.request_repaint();
                    }
                },
                None => {}
            }
            self.switcher = Some(picker);
            return None;
        }
        let mut switch = false;
        if let Some(credentials) = self.prompt.show(ctx, Footer::Switch(&mut switch)) {
            match self.reopen(credentials) {
                Ok(app) => return Some(app),
                Err(e) => self.prompt.error = Some(format!("{e:#}")),
            }
        } else if switch {
            self.start_switch(ctx);
        }
        None
    }

    fn reopen(&mut self, credentials: Credentials) -> Result<Box<Notebook>> {
        let mut app = if let Some(app) = self.unsaved.take() {
            app
        } else {
            let mut app = Notebook::open_keyed(
                &self.prompt.path,
                self.locator.clone(),
                false,
                Some(credentials),
            )?;
            app.load_preferences();
            Box::new(app)
        };
        app.desktop = std::mem::take(&mut self.desktop);
        #[cfg(target_os = "android")]
        app.configure_reminders();
        // Locked delivery is complete. A recovered, unsaved editor must
        // start with the same silent backlog as a freshly reopened one.
        app.audio = Default::default();
        app.capture = self.capture.take();
        if app.desktop.compact {
            app.open_capture(false);
        }
        Ok(app)
    }
}

impl App for Shell {
    #[cfg(not(windows))]
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        theme::shutdown_renderer(gl);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Hidden windows can still receive logic ticks with stale input.
        if ctx
            .input(|i| i.viewport().minimized == Some(true) || i.viewport().occluded == Some(true))
        {
            ctx.input_mut(|i| i.events.clear());
            self.check_lock(ctx, SystemTime::now());
            if let Self::Open(app, _) = self {
                app.poll_lan(ctx);
                if !app.desktop.compact {
                    let previous = app.preferences.clone();
                    app.poll_ai(ctx);
                    app.update_preferences(ctx, &previous, false);
                    app.poll_hidden_reminders(ctx);
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.check_lock(&ctx, SystemTime::now());
        theme::with_palette(
            self.preferences().appearance.theme.palette(),
            || match self {
                Self::Open(app, _) => app.ui(ui, frame),
                Self::Locked(screen) => {
                    if screen.unsaved.is_some() && ctx.input(|i| i.viewport().close_requested()) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                        screen.prompt.error =
                            Some("Unlock and save your pending edits before quitting.".into());
                    }
                    screen.desktop.focus_requested(&ctx);
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().fill(theme::palette().paper))
                        .show(ui, |_| {});
                    if let Some(app) = screen.show(&ctx) {
                        clear_editor(&ctx);
                        app.preferences.apply(&ctx);
                        *self = Self::Open(app, SystemTime::now());
                    }
                }
            },
        )
    }
}

fn unlock_dir() -> Result<PathBuf> {
    parchment_sync::paths::state_dir().context("Quick unlock needs a local state directory.")
}

fn methods(id: &WorkspaceId) -> quick::Status {
    unlock_dir()
        .map(|dir| quick::status(&dir, id))
        .unwrap_or_default()
}

struct Worker<T>(mpsc::Receiver<Result<T>>);
impl<T: Send + 'static> Worker<T> {
    fn start(ctx: &egui::Context, job: impl FnOnce() -> Result<T> + Send + 'static) -> Self {
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
        Self(rx)
    }

    fn poll(&self) -> Option<Result<T>> {
        match self.0.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!(
                "The unlock service stopped unexpectedly."
            ))),
        }
    }
}

type Secret = Zeroizing<String>;

fn field(ui: &mut Ui, label: &'static str, secret: &mut Secret, focus: bool) -> bool {
    let id = egui::Id::unique(("workspace-secret", label));
    let response = ui
        .add(theme::search_field(secret, label).id(id).password(true))
        .accessible_name(label);
    finish_field(ui, &response, focus)
}

fn finish_field(ui: &Ui, response: &egui::Response, focus: bool) -> bool {
    // egui stores undo history independently of the widget. Don't retain
    // copies of passwords there, even after the field is removed.
    let mut state = egui::text_edit::TextEditState::load(ui.ctx(), response.id).unwrap_or_default();
    state.clear_undoer();
    state.store(ui.ctx(), response.id);
    if focus {
        response.request_focus();
    }
    response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prompt {
    Password,
    Pin,
    Key,
    DevicePin,
}

impl Prompt {
    fn initial(status: quick::Status) -> Self {
        if status.pin {
            Self::Pin
        } else if status.security_key {
            Self::Key
        } else {
            Self::Password
        }
    }

    fn field(self) -> Option<&'static str> {
        match self {
            Self::Password => Some("Workspace password"),
            Self::Pin => Some("Enter PIN"),
            Self::Key => None,
            Self::DevicePin => Some("Security key PIN"),
        }
    }

    fn target(self, status: quick::Status, input: &str) -> Self {
        let wants_key =
            self == Self::Key || (self == Self::Pin && input.is_empty() && status.security_key);
        if wants_key && status.fido_pin {
            Self::DevicePin
        } else if wants_key {
            Self::Key
        } else {
            self
        }
    }
}

pub(super) enum Footer<'a> {
    Switch(&'a mut bool),
    Cancel(&'a mut bool),
}

pub(super) struct Unlock {
    path: PathBuf,
    label: String,
    id: WorkspaceId,
    status: quick::Status,
    mode: Prompt,
    input: Secret,
    focus: bool,
    error: Option<String>,
    recovery: Option<hmac::Tag>,
    waiting: Option<(Prompt, Worker<Credentials>)>,
    reminders: Option<desktop::LockedReminders>,
}

impl Unlock {
    pub(super) fn probe(path: &Path) -> Result<Option<Self>> {
        Ok(security::encrypted_id(path)?.map(|id| Self::new(path, id)))
    }

    fn new(path: &Path, id: WorkspaceId) -> Self {
        let status = methods(&id);
        Self {
            path: path.to_path_buf(),
            label: workspace_catalog::label(path),
            id,
            status,
            mode: Prompt::initial(status),
            input: Secret::default(),
            focus: true,
            error: None,
            recovery: None,
            waiting: None,
            reminders: None,
        }
    }

    fn switch(&mut self, mode: Prompt, ctx: &egui::Context) {
        self.mode = mode;
        self.waiting = None;
        self.error = None;
        self.input = Secret::default();
        self.focus = true;
        ctx.request_repaint();
    }

    fn submit(&mut self, ctx: &egui::Context) {
        let target = self.mode.target(self.status, &self.input);
        if target == Prompt::Pin && !quick::valid_pin(&self.input) {
            self.error = Some(
                if self.input.len() == 4 {
                    "Have a 4-digit PIN? Use your password, then set a 6-digit PIN in Settings."
                } else {
                    quick::BAD_PIN
                }
                .into(),
            );
            self.focus = true;
            ctx.request_repaint();
            return;
        }
        // A FIDO2 authenticator can require its own PIN. Only request it
        // after the user explicitly opts into a security-key attempt.
        if target == Prompt::DevicePin && self.mode != Prompt::DevicePin {
            self.switch(Prompt::DevicePin, ctx);
            return;
        }
        let method = match target {
            Prompt::Password => None,
            Prompt::Pin => Some(Method::Pin),
            Prompt::Key | Prompt::DevicePin => Some(Method::SecurityKey),
        };
        let input = std::mem::take(&mut self.input);
        let path = self.path.clone();
        let id = self.id;
        let recovery = self.recovery;
        self.error = None;
        self.waiting = Some((
            target,
            Worker::start(ctx, move || {
                let key = match method {
                    None => security::derive(&input, &id)?,
                    Some(method) => quick::unlock(&unlock_dir()?, &id, method, &input)?,
                };
                if let Some(tag) = recovery {
                    hmac::verify(
                        &hmac::Key::new(hmac::HMAC_SHA256, key.as_ref()),
                        &id,
                        tag.as_ref(),
                    )
                    .map_err(|_| {
                        anyhow::anyhow!("Incorrect credentials for the unsaved workspace.")
                    })?;
                } else {
                    security::authenticate(&path, &key, &id)?;
                }
                Ok((key, id))
            }),
        ));
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        mut footer: Footer<'_>,
    ) -> Option<Credentials> {
        if let Some(result) = self.waiting.as_ref().and_then(|(_, worker)| worker.poll()) {
            self.waiting = None;
            self.focus = true;
            match result {
                Ok(key) => return Some(key),
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        let shade = if matches!(footer, Footer::Cancel(_)) {
            152
        } else {
            24
        };
        let modal = egui::Modal::new(egui::Id::unique("unlock-workspace"))
            .frame(
                dialog::frame().inner_margin(if ctx.content_rect().height() < 380. {
                    egui::Margin::symmetric(16, 12)
                } else {
                    egui::Margin::symmetric(27, 24)
                }),
            )
            .backdrop_color(egui::Color32::from_black_alpha(shade))
            .show(ctx, |ui| {
                dialog::form_style(ui);
                ui.set_width((ctx.content_rect().width() - 78.).clamp(180., 354.));
                // Recompute the cap from the window. The previous modal height
                // can be smaller while the keyring is responding.
                ui.set_max_height((ctx.content_rect().height() - 70.).max(100.));
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, |ui| self.controls(ui, &mut footer));
            });
        if modal.should_close()
            && let Footer::Cancel(cancel) = footer
        {
            *cancel = true;
        }
        None
    }

    fn controls(&mut self, ui: &mut Ui, footer: &mut Footer<'_>) {
        let compact = ui.ctx().content_rect().height() < 380.;
        let label = &self.label;
        let pending = self
            .reminders
            .as_ref()
            .and_then(desktop::LockedReminders::label);
        let subtitle = if let Some(pending) = pending {
            RichText::new(format!("{pending}  ·  {label}")).color(theme::palette().accent)
        } else {
            RichText::new(label).color(theme::palette().muted)
        };
        let name = egui::Label::new(subtitle.size(13.5)).truncate();
        let title = match self.mode {
            Prompt::DevicePin => "Security key PIN",
            Prompt::Pin => "Enter your 6-digit PIN",
            _ => "Unlock workspace",
        };
        if compact {
            ui.horizontal(|ui| {
                ui.add(theme::logo(ui, 28.));
                ui.label(RichText::new(title).font(bold(16.)));
                ui.add(name);
            });
        } else {
            ui.vertical_centered(|ui| {
                ui.add(theme::logo(ui, 52.));
                ui.add_space(3.);
                ui.label(
                    RichText::new(title)
                        .font(bold(21.))
                        .color(theme::palette().ink),
                );
                ui.add(name);
            });
            ui.add_space(9.);
        }

        let busy = self.waiting.is_some();
        let key_only = self.mode == Prompt::Key;
        let mut submit = false;
        if let Some(label) = self.mode.field() {
            ui.add_enabled_ui(!busy, |ui| {
                ui.spacing_mut().interact_size.y = if compact { 32. } else { 40. };
                ui.spacing_mut().button_padding.x = 11.;
                let focus = std::mem::take(&mut self.focus);
                submit = if self.mode == Prompt::Pin {
                    pin::field(
                        ui,
                        label,
                        &mut self.input,
                        focus,
                        if compact { 35. } else { 52. },
                    )
                    .unlock()
                } else {
                    field(ui, label, &mut self.input, focus)
                };
            });
        }
        let hint = match self.mode {
            Prompt::Pin if self.status.security_key => {
                Some("Leave the PIN blank to use your security key.")
            }
            Prompt::Key => Some("Connect your security key and touch it when it flashes."),
            Prompt::DevicePin => Some("Enter the PIN set on your physical key."),
            _ => None,
        };
        if let Some(message) = self.error.as_deref().or(hint) {
            let color = if self.error.is_some() {
                theme::palette().danger
            } else {
                theme::palette().muted
            };
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(message).color(color).size(13.));
            });
        }
        if !compact {
            ui.add_space(6.);
        }
        let initial = Prompt::initial(self.status);
        let alternative = match (self.mode, initial) {
            (Prompt::Password, Prompt::Pin) => Some(("Use PIN", Prompt::Pin)),
            (Prompt::Password, Prompt::Key) => Some(("Use security key", Prompt::Key)),
            (Prompt::Password, _) => None,
            _ => Some(("Use password", Prompt::Password)),
        };
        let mut switch = None;
        let label = match self.waiting.as_ref().map(|(target, _)| target) {
            Some(Prompt::Key | Prompt::DevicePin) => "Touch your security key…",
            Some(_) => "Unlocking…",
            None => "Unlock",
        };
        let icon = Icon::Glyph(if busy { "loader" } else { "lock-keyhole-open" });
        let unlock = Button::new((
            egui::Atom::grow(),
            theme::icon(ui, icon, 16.).tint(theme::palette().on_primary),
            RichText::new(label)
                .color(theme::palette().on_primary)
                .font(bold(14.)),
            egui::Atom::grow(),
        ))
        .fill(theme::palette().primary)
        .stroke(egui::Stroke::NONE)
        .min_size(egui::vec2(
            ui.available_width(),
            if compact { 32. } else { 38. },
        ));
        let button = ui.add_enabled(!busy, unlock);
        if key_only && std::mem::take(&mut self.focus) {
            button.request_focus();
        }
        submit |= button.clicked();
        let back = self.mode == Prompt::DevicePin && self.status.pin;
        let count = usize::from(alternative.is_some())
            + usize::from(back)
            + usize::from(matches!(footer, Footer::Cancel(_)));
        if count > 0 {
            let width = (ui.available_width() - ui.spacing().item_spacing.x * (count - 1) as f32)
                / count as f32;
            ui.horizontal(|ui| {
                let action = |ui: &mut Ui, label: &str| {
                    ui.add(
                        Button::new(
                            RichText::new(label)
                                .color(theme::palette().accent)
                                .size(13.5),
                        )
                        .min_size(egui::vec2(width, 28.))
                        .frame_when_inactive(false),
                    )
                    .clicked()
                };
                if let Some((label, mode)) = alternative
                    && action(ui, label)
                {
                    switch = Some(mode);
                }
                if back && action(ui, "Use PIN") {
                    switch = Some(Prompt::Pin);
                }
                if let Footer::Cancel(cancel) = footer
                    && action(ui, "Cancel")
                {
                    **cancel = true;
                }
            });
        }
        if let Footer::Switch(requested) = footer {
            let action = Button::new((
                egui::Atom::grow(),
                theme::icon(ui, Icon::Glyph("folders"), 16.).tint(theme::palette().muted),
                RichText::new("Switch workspace")
                    .size(13.5)
                    .color(theme::palette().ink),
                egui::Atom::grow(),
            ))
            .min_size(egui::vec2(
                ui.available_width(),
                if theme::touch(ui.ctx()) {
                    dialog::TOUCH_SIZE
                } else {
                    32.
                },
            ))
            .frame_when_inactive(false);
            if ui
                .add_enabled(!busy, action)
                .accessible_name("Switch workspace")
                .clicked()
            {
                **requested = true;
                return;
            }
        }
        if let Some(mode) = switch {
            self.switch(mode, ui.ctx());
        } else if submit && !busy {
            self.submit(ui.ctx());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_start_and_capture_require_unlock_and_expired_input_cannot_bypass_lock()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("private.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let credentials = security::credentials("a long workspace password")?;
        app.store.protect(Some(credentials.clone()))?;
        let page = app.recent_page.unwrap();
        app.workspace.pages.get_mut(&page).unwrap().title = "Unsaved edits".into();
        let mut task = crate::model::Block::of(BlockKind::Checklist { checked: false });
        let mut later =
            crate::database::Schedule::new(chrono::Local::now().date_naive().succ_opt().unwrap());
        later.remind_minutes = Some(0);
        task.reminder = Some(later);
        app.workspace
            .pages
            .get_mut(&page)
            .unwrap()
            .blocks
            .push(task);
        app.mark_dirty();
        let start = SystemTime::now();
        let mut shell = Shell::Open(Box::new(app), start);
        let ctx = egui::Context::default();
        shell.check_lock(&ctx, start + Duration::from_secs(299));
        assert!(matches!(shell, Shell::Open(..)));
        ctx.input_mut(|input| input.events.push(egui::Event::Text("wakeup".into())));
        shell.check_lock(&ctx, start + Duration::from_secs(300));
        let Shell::Locked(screen) = &mut shell else {
            panic!("Idle timeout did not lock")
        };
        assert!(ctx.input(|i| i.events.is_empty()));
        assert!(screen.unsaved.is_none());
        assert_eq!(screen.prompt.id, credentials.1);
        assert!(screen.prompt.reminders.is_some());
        drop(shell);
        let mut shell = Shell::open(&path, None, false, true)?;
        let Shell::Locked(screen) = &mut shell else {
            panic!("Capture bypassed startup lock")
        };
        assert!(screen.desktop.compact);
        assert!(screen.capture.is_none());
        assert!(screen.prompt.reminders.is_none());
        let app = screen.reopen(credentials)?;
        assert!(app.capture.is_some());
        assert_eq!(app.workspace.pages[&page].title, "Unsaved edits");
        let mut shell = Shell::Open(app, start);
        if let Shell::Open(app, _) = &mut shell {
            app.preferences.mute_locked_reminders = true;
            app.protection.request_lock(&ctx);
        }
        shell.check_lock(&ctx, start);
        assert!(matches!(shell, Shell::Locked(screen) if screen.prompt.reminders.is_none()));
        Ok(())
    }

    #[test]
    fn input_renews_timeout_and_manual_lock_works_even_when_idle_lock_disabled() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("private.sqlite3");
        let ctx = egui::Context::default();
        let start = SystemTime::now();
        let mut shell = Shell::Open(Box::new(Notebook::open(&path, None, false)?), start);
        shell.check_lock(&ctx, start + Duration::from_secs(700));
        let Shell::Open(app, _) = &mut shell else {
            panic!("Plain workspace locked")
        };
        app.preferences.lock_minutes = Some(1);
        app.store
            .protect(Some((security::Key::new([1; 32]), [2; 16])))?;
        ctx.input_mut(|i| i.events.push(egui::Event::Text("typing".into())));
        shell.check_lock(&ctx, start + Duration::from_secs(740));
        ctx.input_mut(|i| i.events.clear());
        shell.check_lock(&ctx, start + Duration::from_secs(781));
        let Shell::Open(app, _) = &mut shell else {
            panic!("Recent activity was ignored")
        };
        app.preferences.lock_minutes = Some(0);
        shell.check_lock(&ctx, start + Duration::from_secs(9000));
        let Shell::Open(app, _) = &mut shell else {
            panic!("Disabled timeout locked workspace")
        };
        app.protection.request_lock(&ctx);
        shell.check_lock(&ctx, start + Duration::from_secs(9000));
        assert!(matches!(shell, Shell::Locked(_)));
        Ok(())
    }

    #[test]
    fn conflicting_save_remains_locked_but_recoverable_even_if_file_moves() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("moving.sqlite3");
        let mut app = Notebook::open(&path, None, false)?;
        let credentials = security::credentials("first password")?;
        app.store.protect(Some(credentials.clone()))?;
        let (mut other, snapshot, page) = Store::open_with_key(&path, Some(credentials))?;
        let mut changed = snapshot.clone();
        changed.add_page("Another writer", None);
        other.save(&snapshot, &changed, page)?;
        drop(other);
        let pending = app.workspace.add_page("Pending edits", None);
        app.mark_dirty();
        let ctx = egui::Context::default();
        app.protection.request_lock(&ctx);
        let mut shell = Shell::Open(Box::new(app), SystemTime::now());
        shell.check_lock(&ctx, SystemTime::now());
        let Shell::Locked(screen) = &mut shell else {
            panic!("Save failure bypassed lock")
        };
        assert!(screen.unsaved.is_some());
        screen.start_switch(&ctx);
        assert!(screen.switcher.is_none());
        let moved = dir.path().join("moved.sqlite3");
        #[cfg(unix)]
        fs::rename(&path, moved)?;
        #[cfg(windows)]
        {
            // Win32 SQLite denies renaming an open database. Exercise the
            // same unavailable-path recovery against the held editor.
            assert_eq!(
                fs::rename(&path, &moved).unwrap_err().raw_os_error(),
                Some(32)
            );
            screen.prompt.path = moved;
        }
        let mut unlock = |password: &str| {
            screen.prompt.input = Secret::new(password.to_owned());
            screen.prompt.submit(&ctx);
            screen
                .prompt
                .waiting
                .take()
                .unwrap()
                .1
                .0
                .recv_timeout(Duration::from_secs(30))
                .unwrap()
        };
        assert!(unlock("other password").is_err());
        let credentials = unlock("first password")?;
        let recovered = screen.reopen(credentials)?;
        assert!(recovered.workspace.pages.contains_key(&pending));
        assert!(recovered.save_error.is_some());
        Ok(())
    }

    #[test]
    fn unlocking_prefers_pin_and_only_routes_an_empty_pin_to_an_enrolled_key() {
        for (pin, security_key, mode, on_empty) in [
            (false, false, Prompt::Password, Prompt::Password),
            (true, false, Prompt::Pin, Prompt::Pin),
            (false, true, Prompt::Key, Prompt::Key),
            (true, true, Prompt::Pin, Prompt::Key),
        ] {
            let status = quick::Status {
                pin,
                security_key,
                fido_pin: false,
            };
            assert_eq!(Prompt::initial(status), mode);
            assert_eq!(mode.target(status, ""), on_empty);
            assert_eq!(mode.target(status, "0123"), mode);
            assert_eq!(Prompt::Password.target(status, ""), Prompt::Password);
            assert_eq!(mode.field().is_none(), mode == Prompt::Key);
        }
    }

    #[test]
    fn incomplete_pin_never_starts_a_worker_and_a_failed_attempt_stays_idle() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut prompt = Unlock::new(Path::new("notes.sqlite3"), [0; 16]);
        prompt.status = quick::Status {
            pin: true,
            security_key: true,
            fido_pin: true,
        };
        prompt.mode = Prompt::Pin;
        prompt.input.push_str("1234");
        prompt.submit(&ctx);
        assert!(prompt.waiting.is_none());
        assert!(prompt.error.as_deref().unwrap().contains("password"));
        assert_eq!(prompt.mode, Prompt::Pin);

        // A submission takes the PIN out of the field. Simulate an in-flight
        // keyring lookup and its failure without accessing a user's keyring.
        prompt.input = Secret::default();
        let (tx, rx) = mpsc::channel();
        prompt.waiting = Some((Prompt::Pin, Worker(rx)));
        let frame = |prompt: &mut Unlock, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| assert!(prompt.show(ui.ctx(), Footer::Switch(&mut false)).is_none()),
            )
            .drop_without_applying_deltas();
        };
        frame(&mut prompt, vec![]);
        frame(&mut prompt, vec![egui::Event::Paste("001234".into())]);
        assert!(prompt.input.is_empty());
        tx.send(Err(anyhow::anyhow!("Incorrect PIN"))).unwrap();
        for _ in 0..3 {
            frame(&mut prompt, vec![]);
            assert_eq!(prompt.mode, Prompt::Pin);
            assert!(prompt.waiting.is_none());
            assert!(prompt.input.is_empty());
            assert_eq!(prompt.error.as_deref(), Some("Incorrect PIN"));
        }
    }

    #[test]
    fn empty_pin_enter_requests_the_device_pin_only_after_choosing_a_protected_key() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut prompt = Unlock::new(Path::new("notes.sqlite3"), [0; 16]);
        prompt.status = quick::Status {
            pin: true,
            security_key: true,
            fido_pin: true,
        };
        prompt.mode = Prompt::initial(prompt.status);
        for frame in 0..4 {
            let mut input = egui::RawInput::default();
            if frame == 3 {
                input.events.push(egui::Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            ctx.run_ui(input, |ui| {
                assert!(prompt.show(ui.ctx(), Footer::Switch(&mut false)).is_none());
            })
            .drop_without_applying_deltas();
        }
        assert_eq!(prompt.mode, Prompt::DevicePin);
        assert!(prompt.waiting.is_none());
        prompt.input.push_str("never reuse this");
        prompt.switch(Prompt::Password, &ctx);
        assert!(prompt.input.is_empty());
        assert!(prompt.focus);
    }

    #[test]
    fn quick_methods_and_error_states_fit_and_cannot_dismiss_the_lock_screen() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut prompt = Unlock::new(Path::new("personal.sqlite3"), [0; 16]);
        prompt.status = quick::Status {
            pin: true,
            security_key: true,
            fido_pin: true,
        };
        let size = egui::vec2(540., 252.);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for mode in [
            Prompt::Password,
            Prompt::Pin,
            Prompt::Key,
            Prompt::DevicePin,
        ] {
            prompt.mode = mode;
            prompt.error = Some("Incorrect password. Please try again.".into());
            for _ in 0..3 {
                let event = egui::Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                };
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(rect),
                        events: vec![event],
                        ..Default::default()
                    },
                    |ui| {
                        assert!(prompt.show(ui.ctx(), Footer::Switch(&mut false)).is_none());
                    },
                )
                .drop_without_applying_deltas();
            }
            let modal = ctx
                .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
                .unwrap();
            assert!(rect.contains_rect(modal));
            assert!(modal.height() >= 120., "Footer or error clipped: {modal:?}");
        }
    }
}
