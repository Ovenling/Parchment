//! Device preferences contain no bearer credentials or transcripts.
use super::*;
use crate::app::settings::{group, hint};
use sha2::{Digest, Sha256};

impl Preferences {
    pub(super) fn key_slot(&self) -> String {
        format!(
            "endpoint-{:x}",
            Sha256::digest(self.endpoint.trim().as_bytes())
        )
    }

    pub(super) fn config(&self) -> Result<provider::Config> {
        let mut config = provider::Config {
            chatgpt: self.chatgpt,
            endpoint: self.endpoint.trim().to_owned(),
            model: if self.chatgpt {
                self.plan_model.clone()
            } else {
                self.model.trim().to_owned()
            },
            ..Default::default()
        };
        if !self.chatgpt && self.device.keys.contains(&self.key_slot()) {
            config.key = secrets::get(&self.key_slot())?
                .context("API key unavailable. Unlock your device or save the key again.")?;
        }
        Ok(config)
    }
}

#[derive(Default)]
pub(super) struct Account {
    label: Option<String>,
    pub(super) sharing: bool,
    models: Vec<(String, String)>,
    warning: Option<String>,
    checked_connection: bool,
}

enum Task {
    Status,
    CheckConnection,
    Login,
    Logout,
    Models,
    Key(String, Option<Zeroizing<String>>),
}
enum Update {
    BrowserReturned(mpsc::Sender<()>),
    Profile(Account),
    Key(String, bool),
}
pub(super) struct AuthJob {
    result: mpsc::Receiver<Result<Update>>,
    cancel: Arc<AtomicBool>,
    step: Step,
}

#[derive(Clone, Copy)]
enum Step {
    Browser,
    Exchange,
    CheckConnection,
    Account,
    Credentials,
}

impl Step {
    fn login(self) -> bool {
        matches!(self, Self::Browser | Self::Exchange)
    }
}

// On Android the browser can leave our process with no background network
// access. Mobile resumes polling the notebook on the first frame back. Keep
// the code and verifier on the worker, and do not spend the code until then.
fn browser_returned(
    ctx: &egui::Context,
    tx: &mpsc::Sender<Result<Update>>,
    wait_for_resume: bool,
) -> Result<()> {
    let (resume, resumed) = mpsc::channel();
    tx.send(Ok(Update::BrowserReturned(resume)))
        .map_err(|_| anyhow::anyhow!("Sign-in cancelled."))?;
    ctx.request_repaint();
    if wait_for_resume {
        resumed
            .recv_timeout(std::time::Duration::from_secs(90))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Disconnected => anyhow::anyhow!("Sign-in cancelled."),
                mpsc::RecvTimeoutError::Timeout => anyhow::anyhow!(
                    "Sign-in timed out. Try again and return to Parchment after approving."
                ),
            })?;
    }
    Ok(())
}

impl Drop for AuthJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl State {
    fn auth(&mut self, ctx: &egui::Context, action: Task) {
        if self.auth.is_some() {
            return;
        }
        self.auth_error = None;
        let (tx, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let step = match action {
            Task::Login => Step::Browser,
            Task::CheckConnection => Step::CheckConnection,
            Task::Key(..) => Step::Credentials,
            _ => Step::Account,
        };
        let ctx = ctx.clone();
        let start = thread::Builder::new()
            .name("parchment-account".into())
            .spawn(move || {
                let run = || -> Result<Update> {
                    match &action {
                        Task::Logout => {
                            provider::logout()?;
                            return Ok(Update::Profile(Account::default()));
                        }
                        Task::Key(name, value) => {
                            secrets::set(name, value.as_ref().map(|s| s.as_str()))?;
                            return Ok(Update::Key(name.clone(), value.is_some()));
                        }
                        Task::Login => provider::login(&token, || {
                            browser_returned(&ctx, &tx, cfg!(target_os = "android"))
                        })?,
                        Task::CheckConnection => provider::check_connection()?,
                        Task::Models | Task::Status => {}
                    }
                    let (label, sharing) = provider::account()?;
                    let (models, warning) =
                        if sharing && matches!(action, Task::Models | Task::Login) {
                            match provider::models() {
                                Ok(models) => (models, None),
                                Err(e) => (vec![], Some(e.to_string())),
                            }
                        } else {
                            (vec![], None)
                        };
                    Ok(Update::Profile(Account {
                        label,
                        sharing,
                        models,
                        warning,
                        checked_connection: matches!(action, Task::CheckConnection),
                    }))
                };
                let _ = tx.send(run());
                ctx.request_repaint();
            });
        match start {
            Ok(_) => {
                self.auth = Some(AuthJob {
                    result,
                    cancel,
                    step,
                })
            }
            Err(e) => self.auth_error = Some(e.to_string()),
        }
    }
}

impl Notebook {
    pub(super) fn poll_auth(&mut self, ctx: &egui::Context) {
        if !matches!(self.workspace_dialog, Some(WorkspaceDialog::Settings))
            || self.settings_tab != SettingsTab::Ai
        {
            self.ai.api_key = Default::default();
        }
        let Some(task) = self.ai.auth.as_mut() else {
            return;
        };
        let update = match task.result.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("Account check stopped.")),
        };
        let prefs = &mut self.preferences.ai;
        match update {
            Ok(Update::BrowserReturned(resume)) => {
                task.step = Step::Exchange;
                let _ = resume.send(());
                ctx.request_repaint();
                return;
            }
            Ok(Update::Key(slot, exists)) => {
                if exists {
                    prefs.device.keys.insert(slot);
                } else {
                    prefs.device.keys.remove(&slot);
                }
            }
            Ok(Update::Profile(account)) => {
                let login = task.step.login();
                if login && account.sharing && !prefs.welcomed {
                    self.ai.welcome = true;
                }
                if (login || !account.models.is_empty())
                    && !account.models.iter().any(|(id, _)| *id == prefs.plan_model)
                {
                    prefs.plan_model.clear();
                }
                self.ai.account = Some(account);
            }
            Err(e) => {
                self.ai.auth_error = Some(e.to_string());
                self.ai.account = None;
            }
        }
        self.ai.auth = None;
        ctx.request_repaint();
    }

    pub(in crate::app) fn ai_settings(&mut self, ui: &mut Ui, open: &mut bool) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().item_spacing.y = 10.;
        group(ui, |ui| {
            let enabled = self.ai_enabled();
            if feature(
                ui,
                Icon::Glyph("sparkles"),
                "AI for this workspace",
                "Enable AI for this workspace",
                enabled,
            ) {
                if enabled {
                    self.preferences.ai.device.enabled.remove(&self.ai.key);
                    let changes = std::mem::take(&mut self.ai.changes);
                    self.reset_ai(&ctx);
                    self.ai.changes = changes;
                } else {
                    self.preferences
                        .ai
                        .device
                        .enabled
                        .insert(self.ai.key.clone());
                }
                ctx.request_repaint();
            }
            hint(
                ui,
                if self.ai_enabled() {
                    "Your provider can read relevant notes and earlier chats in this workspace. Revert edits in AI changes."
                } else {
                    "Enable chat, AI search, summaries and instruction blocks. Your provider can receive relevant notes and chat excerpts."
                },
            );
            if self.ai_enabled() {
                ui.add_space(3.);
                self.provider_settings(ui);
                #[cfg(windows)]
                hint(
                    ui,
                    "Chat asks before using the web. Bash commands are available on Linux.",
                );
            }
        });
        if self.ai_enabled() {
            group(ui, |ui| self.instruction_settings(ui, open));
        }
        #[cfg(not(target_os = "android"))]
        group(ui, |ui| self.local_tools_settings(ui));
    }

    fn provider_settings(&mut self, ui: &mut Ui) {
        let available = self.ai.job.is_none() && self.ai.auth.is_none();
        let previous = self.preferences.ai.calibration();
        let was_chatgpt = self.preferences.ai.chatgpt;
        ui.add_enabled_ui(available, |ui| {
            let endpoint = if ui.available_width() >= 340. {
                "OpenAI-compatible"
            } else {
                "Custom server"
            };
            dialog::segmented(
                ui,
                &mut self.preferences.ai.chatgpt,
                &[(true, "ChatGPT", None), (false, endpoint, None)],
            );
        });
        if self.preferences.ai.chatgpt != was_chatgpt {
            self.ai.auth_error = None;
            self.ai.api_key = Default::default();
            self.change_chat_provider(ui.ctx());
        }
        ui.add_space(3.);
        if self.preferences.ai.chatgpt {
            self.chatgpt_settings(ui);
        } else {
            self.endpoint_settings(ui, available);
        }
        if previous != self.preferences.ai.calibration() {
            self.ai.history.forget_calibration();
            self.ai.usage = None;
        }
        if let Some(step) = self.ai.auth.as_ref().map(|auth| auth.step) {
            ui.horizontal_wrapped(|ui| {
                let progress = match step {
                    Step::Browser => "Waiting for browser…",
                    Step::Exchange => "Finishing sign-in…",
                    Step::CheckConnection => "Checking connection to ChatGPT…",
                    Step::Account => "Checking account…",
                    Step::Credentials => "Updating credentials…",
                };
                #[cfg(any(target_os = "linux", windows))]
                ovenling_ui::loading(ui, progress);
                #[cfg(not(any(target_os = "linux", windows)))]
                {
                    ui.spinner();
                    hint(ui, progress);
                }
                if step.login() && ui.button("Cancel").clicked() {
                    self.ai.auth = None;
                }
            });
        }
        if let Some(e) = &self.ai.auth_error {
            error(ui, e);
        }
    }

    fn instruction_settings(&mut self, ui: &mut Ui, open: &mut bool) {
        let prompt = self.workspace.library.ai_prompt;
        let hidden = prompt.is_some_and(|id| self.workspace.is_hidden(id));
        ui.horizontal(|ui| {
            ui.add(
                theme::icon(ui, Icon::Glyph("brain-circuit"), 17.).tint(theme::palette().accent),
            );
            ui.label(RichText::new("System prompt").font(bold(14.5)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if prompt.is_none() {
                    if dialog::touch_icon_button(ui, Icon::Plus, "Create system prompt", true)
                        .clicked()
                    {
                        let id = self.workspace.add_page("AI system prompt", None);
                        self.workspace.pages.get_mut(&id).unwrap().icon =
                            Some("brain-circuit".into());
                        self.workspace.library.ai_prompt = Some(id);
                        self.navigate(Route::Page(id));
                        *open = false;
                    }
                } else if dialog::touch_icon_button(
                    ui,
                    Icon::Glyph("link-broken"),
                    "Remove prompt role and keep page",
                    true,
                )
                .clicked()
                {
                    self.workspace.library.ai_prompt = None;
                }
            });
        });
        if let Some(id) = prompt {
            if hidden {
                hint(
                    ui,
                    "Paused while the page is in Trash. Restore it or unlink it here.",
                );
            } else {
                let title = self.workspace.item_name(id);
                let button = Button::new((
                    theme::icon(ui, Icon::FileText, 15.).tint(theme::palette().muted),
                    RichText::new(title).color(theme::palette().ink),
                    egui::Atom::grow(),
                    theme::icon(ui, Icon::ChevronRight, 15.).tint(theme::palette().muted),
                ))
                .gap(6.)
                .truncate();
                if ui
                    .add_sized([ui.available_width(), 32.], button)
                    .on_hover_text("Edit instructions for every AI request")
                    .clicked()
                {
                    self.navigate(Route::Page(id));
                    *open = false;
                }
            }
        } else {
            hint(
                ui,
                "Create a page with instructions for every AI request in this workspace.",
            );
        }
    }

    #[cfg(not(target_os = "android"))]
    fn local_tools_settings(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let enabled = self.mcp_enabled();
        if feature(
            ui,
            Icon::Glyph("plug"),
            "Local MCP server",
            "Enable local MCP server",
            enabled,
        ) {
            if enabled {
                self.preferences.ai.device.local.remove(&self.ai.key);
                self.ai.server = None;
            } else {
                self.preferences.ai.device.local.insert(self.ai.key.clone());
            }
            self.ai.mcp_error = None;
            ctx.request_repaint();
        }
        hint(
            ui,
            "Local apps running as you can read and edit this unlocked workspace without prompts. Web and shell tools stay unavailable.",
        );
        if !self.mcp_enabled() {
            if !self.ai_enabled() {
                hint(ui, "Works independently of Parchment’s AI features.");
            }
            return;
        }
        ui.separator();
        if let Some(e) = &self.ai.mcp_error {
            error(ui, e);
            if ui.button("Retry").clicked() {
                self.ai.mcp_error = None;
                ctx.request_repaint();
            }
        } else {
            let listening = self.ai.server.is_some();
            status(
                ui,
                if listening {
                    "Listening on this device"
                } else {
                    "Starting server…"
                },
                listening,
            );
        }
        if action(ui, Icon::Copy, "Copy configuration").clicked() {
            let file = self.store.path().display().to_string();
            #[cfg(windows)]
            let command =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("parchment.exe"));
            #[cfg(unix)]
            let command = "parchment";
            let config = json!({"mcpServers":{"parchment":{"command":command,"args":["--mcp","--workspace",file]}}});
            ctx.copy_text(serde_json::to_string_pretty(&config).unwrap());
        }
    }

    fn chatgpt_settings(&mut self, ui: &mut Ui) {
        if self.ai.account.is_none() && self.ai.auth.is_none() && self.ai.auth_error.is_none() {
            self.ai.auth(ui.ctx(), Task::Status);
        }
        let account = self.ai.account.as_ref();
        let connected = account.is_some_and(|a| a.sharing);
        let signed = account.is_some_and(|a| a.label.is_some());
        if let Some(label) = account.and_then(|a| a.label.as_deref()) {
            let sign_out = ui
                .horizontal(|ui| {
                    ui.add(
                        theme::icon(ui, Icon::Glyph("circle-user-round"), 17.)
                            .tint(theme::palette().muted),
                    );
                    let width = (ui.available_width() - 87.).max(28.);
                    ui.add_sized([width, 28.], egui::Label::new(label).truncate())
                        .on_hover_text(label);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled(
                            self.ai.auth.is_none() && self.ai.job.is_none(),
                            Button::new("Sign out").frame_when_inactive(false),
                        )
                        .clicked()
                    })
                    .inner
                })
                .inner;
            if sign_out {
                self.change_chat_provider(ui.ctx());
                self.ai.auth(ui.ctx(), Task::Logout);
            }
        }
        if let Some(account) = self.ai.account.as_ref().filter(|_| connected) {
            ui.horizontal_wrapped(|ui| {
                status(ui, "Using ChatGPT plan", true);
                usage(ui);
            });
            if let Some(e) = &account.warning {
                error(ui, e);
            }
            let selected = &mut self.preferences.ai.plan_model;
            let label = account
                .models
                .iter()
                .find(|(id, _)| id == selected)
                .map(|(_, s)| s.as_str())
                .unwrap_or(if selected.is_empty() {
                    "Automatic"
                } else {
                    selected.as_str()
                })
                .to_owned();
            let refresh = ui
                .add_enabled_ui(self.ai.auth.is_none() && self.ai.job.is_none(), |ui| {
                    setting_row(ui, "Model", |ui| {
                        ui.horizontal(|ui| {
                            let icon_size = if theme::touch(ui.ctx()) {
                                dialog::TOUCH_SIZE
                            } else {
                                #[cfg(any(target_os = "linux", windows))]
                                {
                                    ovenling_ui::CONTROL_HEIGHT
                                }
                                #[cfg(not(any(target_os = "linux", windows)))]
                                {
                                    dialog::ICON_BUTTON_SIZE
                                }
                            };
                            let width = (ui.available_width()
                                - ui.spacing().item_spacing.x
                                - icon_size
                                - 1.)
                                .max(60.);
                            menu::combo("plan-model")
                                .width(width)
                                .selected_text(label)
                                .show_ui(ui, |ui| {
                                    menu::prepare_combo(ui);
                                    menu::choose(ui, selected, String::new(), "Automatic");
                                    for (id, name) in &account.models {
                                        menu::choose(ui, selected, id.clone(), name);
                                    }
                                });
                            dialog::touch_icon_button(ui, Icon::RefreshCw, "Refresh models", true)
                                .clicked()
                        })
                        .inner
                    })
                })
                .inner;
            if refresh {
                self.ai.auth(ui.ctx(), Task::Models);
            }
        } else if self.ai.auth.is_none() {
            if self
                .ai
                .account
                .as_ref()
                .is_some_and(|a| a.checked_connection)
            {
                status(ui, "ChatGPT sign-in server is reachable", true);
            }
            hint(
                ui,
                if signed {
                    "Reconnect and approve plan usage in your browser."
                } else {
                    "Sign in through your browser to use your eligible ChatGPT plan or credits."
                },
            );
            ui.add_enabled_ui(self.ai.job.is_none(), |ui| {
                let label = RichText::new("Continue with ChatGPT")
                    .color(egui::Color32::BLACK)
                    .font(bold(14.));
                let button = Button::new((egui::Atom::grow(), label, egui::Atom::grow()))
                    .fill(egui::Color32::WHITE)
                    .stroke(egui::Stroke::NONE)
                    .corner_radius(18)
                    .gap(0.);
                if ui
                    .add_sized([ui.available_width(), 38.], button)
                    .accessible_name("Continue with ChatGPT")
                    .clicked()
                {
                    self.ai.auth(ui.ctx(), Task::Login);
                }
                if self.ai.auth_error.is_some() && ui.button("Check connection").clicked() {
                    self.ai.auth(ui.ctx(), Task::CheckConnection);
                }
            });
        }
    }

    fn endpoint_settings(&mut self, ui: &mut Ui, available: bool) {
        let mut endpoint_changed = false;
        let prefs = &mut self.preferences.ai;
        ui.add_enabled_ui(available, |ui| {
            for (label, field, placeholder) in [
                ("Base URL", &mut prefs.endpoint, "http://localhost:11434/v1"),
                ("Model", &mut prefs.model, "Model ID"),
            ] {
                let changed = setting_row(ui, label, |ui| {
                    #[cfg(any(target_os = "linux", windows))]
                    let input = ovenling_ui::text(field, placeholder);
                    #[cfg(not(any(target_os = "linux", windows)))]
                    let input = TextEdit::singleline(field).hint_text(placeholder);
                    ui.add(input.desired_width(f32::INFINITY))
                    .accessible_name(label)
                    .changed()
                });
                if changed {
                    endpoint_changed |= label=="Base URL";
                    self.ai.api_key = Default::default();
                }
            }
            setting_row(ui, "Context", |ui| {
                #[cfg(any(target_os = "linux", windows))]
                let field = {
                    let default = Preferences::default().context_limit;
                    let (number, reset) = ovenling_ui::reset_row(
                        ui, prefs.context_limit != default, &format!("{default} tokens"),
                        |ui| ovenling_ui::number(
                            ui, ui.available_width().min(180.), "Context", &mut prefs.context_limit,
                            1_024..=4_194_304, 256., " tokens",
                        ),
                    );
                    if reset.clicked() {
                        prefs.context_limit = default;
                    }
                    number.field
                };
                #[cfg(not(any(target_os = "linux", windows)))]
                let field = ui.add(egui::DragValue::new(&mut prefs.context_limit)
                    .range(1_024..=4_194_304).speed(256).suffix(" tokens"));
                field.accessible_name("Context window in tokens")
                    .on_hover_text("Model context window when the server doesn’t report it. Click to type the limit.");
            });
            let slot = prefs.key_slot();
            let saved = prefs.device.keys.contains(&slot);
            setting_row(ui, "API key", |ui| {
                ui.add(
                    TextEdit::singleline(&mut *self.ai.api_key)
                        .password(true)
                        .hint_text(if saved && !cfg!(target_os = "linux") {
                            "Saved on this device"
                        } else if saved {
                            "Saved in desktop keyring"
                        } else {
                            "Optional for local servers"
                        })
                        .desired_width(f32::INFINITY),
                )
                .accessible_name("API key");
            });
            if saved || !self.ai.api_key.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    if !self.ai.api_key.is_empty() && action(ui, Icon::Check, "Save key").clicked()
                    {
                        let key = std::mem::take(&mut self.ai.api_key);
                        self.ai.auth(ui.ctx(), Task::Key(slot.clone(), Some(key)));
                    }
                    if saved && ui.button("Forget key").clicked() {
                        self.ai.auth(ui.ctx(), Task::Key(slot, None));
                    }
                });
            }
        });
        if endpoint_changed {
            self.change_chat_provider(ui.ctx());
        }
        hint(
            ui,
            if cfg!(target_os = "android") {
                "Use an OpenAI-compatible HTTPS endpoint or a local server. Android Keystore protects each endpoint’s saved key."
            } else if cfg!(windows) {
                "Use an OpenAI-compatible HTTPS endpoint or a local server. Windows protects saved keys for your user account."
            } else {
                "Use an OpenAI-compatible HTTPS endpoint or a local server. Keys are saved per endpoint in your desktop keyring."
            },
        );
    }
}

fn feature(ui: &mut Ui, icon: Icon, title: &str, switch: &str, on: bool) -> bool {
    ui.horizontal(|ui| {
        let color = if on {
            theme::palette().accent
        } else {
            theme::palette().muted
        };
        let width = (ui.available_width() - ui.spacing().item_spacing.x - 34.).max(1.);
        let label = Button::new((
            theme::icon(ui, icon, 17.).tint(color),
            RichText::new(title)
                .font(bold(14.5))
                .color(theme::palette().ink),
            egui::Atom::grow(),
        ))
        .frame(false)
        .gap(8.)
        .wrap();
        let hit = ui.add_sized([width, 30.], label);
        let toggle = dialog::switch(ui, switch, on).accessible_name(switch);
        hit.clicked() || toggle.clicked()
    })
    .inner
}

fn setting_row<T>(ui: &mut Ui, label: &str, field: impl FnOnce(&mut Ui) -> T) -> T {
    if ui.available_width() < 310. {
        hint(ui, label);
        field(ui)
    } else {
        ui.horizontal(|ui| {
            ui.add_sized(
                [72., 28.],
                egui::Label::new(
                    RichText::new(label)
                        .size(13.5)
                        .color(theme::palette().muted),
                ),
            );
            field(ui)
        })
        .inner
    }
}

fn action(ui: &mut Ui, icon: Icon, title: &str) -> egui::Response {
    ui.add(
        Button::new((
            theme::icon(ui, icon, 15.).tint(theme::palette().nav_text),
            title,
        ))
        .gap(6.),
    )
}

fn status(ui: &mut Ui, text: &str, active: bool) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(8.), egui::Sense::hover());
        ui.painter().circle_filled(
            rect.center(),
            3.5,
            if active {
                theme::palette().success
            } else {
                theme::palette().muted
            },
        );
        ui.label(
            RichText::new(text)
                .size(13.)
                .color(theme::palette().nav_text),
        );
    });
}

fn error(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(13.5)
                .color(theme::palette().danger),
        )
        .wrap(),
    );
}

pub(super) fn usage(ui: &mut Ui) {
    ui.hyperlink_to("Manage usage", "https://chatgpt.com/settings/usage");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_browser_handoff_waits_for_notebook_resume_or_cancellation() -> Result<()> {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("mobile.sqlite3"), None, false)?;
        for cancel in [false, true] {
            let (tx, rx) = mpsc::channel();
            let context = ctx.clone();
            let worker = thread::spawn(move || browser_returned(&context, &tx, true));
            let update = rx.recv_timeout(std::time::Duration::from_secs(3))??;
            assert!(matches!(update, Update::BrowserReturned(_)));
            assert!(!worker.is_finished());

            // Deliver the queued handoff to the same poll hook that runs
            // when the Android notebook is visible again.
            let (send, result) = mpsc::channel();
            send.send(Ok(update)).unwrap();
            app.ai.auth = Some(AuthJob {
                result,
                cancel: Arc::new(AtomicBool::new(false)),
                step: Step::Browser,
            });
            if cancel {
                app.ai.auth = None;
                assert!(worker.join().unwrap().is_err());
            } else {
                app.poll_auth(&ctx);
                worker.join().unwrap()?;
                assert!(matches!(app.ai.auth.as_ref().unwrap().step, Step::Exchange));
                send.send(Ok(Update::Profile(Account::default()))).unwrap();
                app.poll_auth(&ctx);
                assert!(app.ai.auth.is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn desktop_browser_handoff_does_not_need_a_visible_window() -> Result<()> {
        let (tx, rx) = mpsc::channel();
        browser_returned(&egui::Context::default(), &tx, false)?;
        assert!(matches!(rx.try_recv()??, Update::BrowserReturned(_)));
        Ok(())
    }

    #[test]
    fn workspace_and_server_controls_fit_phone_and_desktop_profiles() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("config.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        for (screen, width) in [(320., 246.), (1280., 514.)] {
            for mode in ["off", "signed out", "connected", "custom", "local only"] {
                app.preferences.ai = Default::default();
                if !matches!(mode, "off" | "local only") {
                    app.preferences.ai.device.enabled.insert(app.ai.key.clone());
                }
                if mode == "local only" {
                    app.preferences.ai.device.local.insert(app.ai.key.clone());
                }
                app.preferences.ai.chatgpt = mode != "custom";
                // Inject a local profile so drawing never opens a keyring.
                app.ai.account = Some(if mode == "connected" {
                    Account {
                        label: Some("a-very-long-user-name-for-testing@example.invalid".into()),
                        sharing: true,
                        ..Default::default()
                    }
                } else {
                    Account::default()
                });
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(screen, 1200.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        dialog::adaptive_form_style(ui);
                        ui.set_width(width);
                        app.ai_settings(ui, &mut true);
                        assert!(
                            ui.min_rect().width() <= width + 2.,
                            "{mode}: {:?} exceeds {width}",
                            ui.min_rect()
                        );
                    },
                );
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let shown = |name: &str| {
                    tree.nodes
                        .iter()
                        .any(|(_, node)| node.label() == Some(name))
                };
                assert!(shown("Enable local MCP server") && shown("Enable AI for this workspace"));
                assert_eq!(shown("Continue with ChatGPT"), mode == "signed out");
                assert_eq!(shown("API key"), mode == "custom");
                assert!(!shown("View changes"));
                assert_eq!(shown("Copy configuration"), mode == "local only");
                assert_eq!(shown("Context window in tokens"), mode == "custom");
                assert_eq!(shown("Refresh models"), mode == "connected");
                assert!(app.ai.auth.is_none());
                output.drop_without_applying_deltas();
            }
        }
        Ok(())
    }
}
