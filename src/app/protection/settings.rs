use super::*;
use crate::app::settings::{group, hint};
use anyhow::ensure;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Encrypt,
    Change,
    Decrypt,
    Enable(Method),
    Remove(Method),
}

impl Edit {
    fn title(self) -> &'static str {
        match self {
            Self::Encrypt => "Set password",
            Self::Change => "Change password",
            Self::Decrypt => "Remove password",
            Self::Enable(Method::Pin) => "Set PIN",
            Self::Enable(Method::SecurityKey) => "Register security key",
            Self::Remove(Method::Pin) => "Remove PIN",
            Self::Remove(Method::SecurityKey) => "Remove security key",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Encrypt => {
                "Use a long, unique passphrase. Keep it somewhere safe. There’s no password reset. Earlier backups stay unencrypted."
            }
            Self::Change => {
                "This resets quick unlock on this device. Older backups still require their original password."
            }
            Self::Decrypt => {
                "This device’s copy and future backups will be unencrypted. Quick unlock will be removed. Other devices keep their own settings."
            }
            Self::Enable(Method::Pin) if cfg!(windows) => {
                "Choose a 6-digit PIN. Windows protects the PIN secret for your user account."
            }
            Self::Enable(Method::Pin) if cfg!(target_os = "android") => {
                "Choose a 6-digit PIN for this device. Keep your workspace password for recovery."
            }
            Self::Enable(Method::Pin) => {
                "Choose a 6-digit PIN. PIN unlock also needs this Linux account’s keyring."
            }
            Self::Enable(Method::SecurityKey) => {
                "Connect one FIDO2 key with hmac-secret support, such as a YubiKey 5. Enter the key’s own PIN if configured. Touch the key when it flashes, up to twice."
            }
            Self::Remove(_) => "You’ll still be able to unlock this workspace with its password.",
        }
    }
}

#[derive(Default)]
struct Form {
    current: Secret,
    new: Secret,
    confirm: Secret,
    focus: bool,
}

enum Change {
    Protection(Option<Credentials>),
    Quick,
}

impl Form {
    fn validate(&self, edit: Edit) -> Result<()> {
        if edit != Edit::Encrypt {
            ensure!(
                !self.current.is_empty(),
                "Enter your current workspace password."
            );
        }
        match edit {
            Edit::Change | Edit::Encrypt => {
                ensure!(!self.new.trim().is_empty(), "Enter a new password.");
                ensure!(self.new == self.confirm, "The passwords don’t match.");
                ensure!(self.current != self.new, "Choose a different password.");
            }
            Edit::Enable(Method::Pin) => {
                ensure!(quick::valid_pin(&self.new), quick::BAD_PIN);
                ensure!(self.new == self.confirm, "The PINs don’t match.");
            }
            _ => {}
        }
        Ok(())
    }

    fn pin_fields(&mut self, ui: &mut Ui) -> bool {
        let row = |ui: &mut Ui, label: &'static str, value: &mut Secret, focus| {
            if ui.available_width() >= 380. {
                ui.horizontal(|ui| {
                    ui.add_sized([108., 44.], egui::Label::new(label).halign(Align::Min));
                    pin::field(ui, label, value, focus, 44.)
                })
                .inner
            } else {
                ui.label(label);
                pin::field(ui, label, value, focus, 40.)
            }
        };
        let first = row(ui, "New PIN", &mut self.new, false);
        let advance = first.completed.is_some();
        if let Some(next) = first.completed {
            // Replacing a PIN invalidates any previously typed confirmation.
            self.confirm = next;
        }
        let second = row(ui, "Confirm PIN", &mut self.confirm, advance);
        second.enter || (!advance && first.enter)
    }

    fn apply(self, edit: Edit, credentials: Option<Credentials>) -> Result<Change> {
        self.validate(edit)?;
        if let Some((key, id)) = &credentials {
            ensure!(
                edit != Edit::Encrypt,
                "This workspace already has a password."
            );
            security::verify(&self.current, key, id)?;
        } else {
            ensure!(edit == Edit::Encrypt, "Set a password first.");
        }
        match edit {
            Edit::Change | Edit::Encrypt => {
                Ok(Change::Protection(Some(security::credentials(&self.new)?)))
            }
            Edit::Decrypt => Ok(Change::Protection(None)),
            Edit::Enable(method) | Edit::Remove(method) => {
                let (key, id) = credentials.context("Set a password first.")?;
                let dir = unlock_dir()?;
                if matches!(edit, Edit::Enable(_)) {
                    quick::enable(&dir, &id, &key, method, &self.new)?;
                } else {
                    quick::remove(&dir, &id, method)?;
                }
                Ok(Change::Quick)
            }
        }
    }
}

#[derive(Default)]
pub(in crate::app) struct Settings {
    pub(super) lock_requested: bool,
    edit: Option<Edit>,
    form: Form,
    worker: Option<Worker<Change>>,
    error: Option<String>,
    status: Option<quick::Status>,
}

impl Settings {
    pub(in crate::app) fn request_lock(&mut self, ctx: &egui::Context) {
        self.lock_requested = true;
        ctx.request_repaint();
    }
    pub(in crate::app) fn busy(&self) -> bool {
        self.worker.is_some()
    }
    pub(in crate::app) fn clear_form(&mut self, ctx: &egui::Context) {
        if !self.busy() {
            self.edit = None;
            self.form = Form::default();
            self.error = None;
            self.status = None;
            ctx.request_repaint();
        }
    }

    fn start(&mut self, edit: Edit) {
        self.edit = Some(edit);
        self.form.focus = true;
    }

    fn method(&mut self, ui: &mut Ui, method: Method, enabled: bool) {
        let (icon, title) = match method {
            Method::Pin => ("grip", "PIN"),
            Method::SecurityKey => ("key-round", "Security key"),
        };
        ui.horizontal(|ui| {
            ui.add(theme::icon(ui, Icon::Glyph(icon), 16.).tint(if enabled {
                theme::palette().accent
            } else {
                theme::palette().muted
            }));
            ui.label(title);
            if enabled {
                ui.colored_label(theme::palette().accent, "On");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if enabled
                    && dialog::icon_button(ui, Icon::Trash2, Edit::Remove(method).title(), true)
                        .clicked()
                {
                    self.start(Edit::Remove(method));
                }
                if ui
                    .button(if enabled { "Change…" } else { "Set up…" })
                    .clicked()
                {
                    self.start(Edit::Enable(method));
                }
            });
        });
    }

    fn editor(&mut self, ui: &mut Ui, edit: Edit, store: &Store) {
        dialog::section(ui, edit.title());
        ui.weak(edit.hint());
        ui.add_space(3.);
        if self.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match edit {
                    Edit::Enable(Method::SecurityKey) => "Touch the key when it flashes…",
                    Edit::Enable(Method::Pin) => "Setting up PIN unlock…",
                    _ => "Applying changes…",
                });
            });
            return;
        }
        let mut focus = std::mem::take(&mut self.form.focus);
        let mut enter = false;
        if edit != Edit::Encrypt {
            enter |= field(
                ui,
                "Current workspace password",
                &mut self.form.current,
                focus,
            );
            focus = false;
        }
        match edit {
            Edit::Encrypt | Edit::Change => {
                enter |= field(ui, "New password", &mut self.form.new, focus);
                enter |= field(ui, "Confirm password", &mut self.form.confirm, false);
            }
            Edit::Enable(Method::Pin) => enter |= self.form.pin_fields(ui),
            Edit::Enable(Method::SecurityKey) => {
                enter |= field(ui, "Security key PIN (if set)", &mut self.form.new, false);
            }
            _ => {}
        }
        if let Some(message) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        ui.add_space(4.);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let submit = if matches!(edit, Edit::Decrypt | Edit::Remove(_)) {
                    dialog::danger(ui, edit.title()).clicked()
                } else {
                    dialog::primary(ui, edit.title()).clicked()
                };
                if ui.button("Cancel").clicked() {
                    self.clear_form(ui.ctx());
                } else if submit || enter {
                    if let Err(e) = self.form.validate(edit) {
                        self.error = Some(e.to_string());
                        return;
                    }
                    self.error = None;
                    let current = store.credentials().map(|(key, id)| (key.clone(), id));
                    let form = std::mem::take(&mut self.form);
                    self.worker = Some(Worker::start(ui.ctx(), move || form.apply(edit, current)));
                }
            });
        });
    }
}

impl Notebook {
    fn apply_protection(&mut self, change: Change) -> Result<()> {
        if let Change::Protection(next) = change {
            ensure!(
                self.flush(),
                "Save the current workspace before changing encryption."
            );
            let previous = self.store.credentials().map(|(_, id)| id);
            self.writer = None;
            self.store.protect(next)?;
            self.hide_workspace_name &= self.store.credentials().is_some();
            self.remember_workspace();
            if let Err(error) = self.lan.protection_changed(&self.store) {
                self.status = Some(Notice::error(
                    "Background sync paused",
                    format!(
                        "Password settings saved. Turn background sync back on in LAN sync. {error:#}"
                    ),
                ));
            }
            self.configure_reminders();
            // Only retire local methods after the new file is safely in place.
            if let Some(id) = previous
                && let Ok(dir) = unlock_dir()
            {
                std::thread::spawn(move || {
                    let _ = quick::remove(&dir, &id, Method::SecurityKey);
                    let _ = quick::remove(&dir, &id, Method::Pin);
                });
            }
        }
        Ok(())
    }

    pub(in crate::app) fn security_settings(&mut self, ui: &mut Ui) {
        if let Some(result) = self.protection.worker.as_ref().and_then(Worker::poll) {
            self.protection.worker = None;
            self.protection.status = None;
            match result.and_then(|change| self.apply_protection(change)) {
                Ok(()) => self.protection.clear_form(ui.ctx()),
                Err(e) => {
                    self.protection.form.focus = true;
                    self.protection.error = Some(format!("{e:#}"));
                }
            }
        }
        let settings = &mut self.protection;
        if let Some(edit) = settings.edit {
            settings.editor(ui, edit, &self.store);
            return;
        }
        let Some((_, id)) = self.store.credentials() else {
            group(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        theme::icon(ui, Icon::Glyph("shield"), 18.).tint(theme::palette().accent),
                    );
                    dialog::section(ui, "Workspace password");
                });
                hint(
                    ui,
                    "This copy is unencrypted. Set a password to encrypt it on this device. Other devices keep their own settings.",
                );
                ui.add_space(6.);
                if dialog::primary(ui, "Set password…").clicked() {
                    settings.start(Edit::Encrypt);
                }
            });
            ui.add_space(12.);
            dialog::section(ui, "Quick unlock");
            hint(
                ui,
                if !cfg!(target_os = "linux") {
                    "Set a password first. Then you can add a PIN on this device and choose when Parchment locks."
                } else {
                    "Set a password first. Then you can add a PIN or a security key on this device and choose when Parchment locks."
                },
            );
            return;
        };
        group(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    theme::icon(ui, Icon::Glyph("shield-check"), 18.).tint(theme::palette().accent),
                );
                dialog::section(ui, "Encrypted on this device");
            });
            hint(
                ui,
                "Changing or removing this password affects only this device.",
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button("Change password…").clicked() {
                    settings.start(Edit::Change);
                }
                if dialog::danger(ui, "Remove password…").clicked() {
                    settings.start(Edit::Decrypt);
                }
            });
        });
        ui.add_space(5.);
        ui.horizontal(|ui| {
            ui.label("Lock when idle");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let choices = [
                    (1, "1 minute"),
                    (5, "5 minutes"),
                    (15, "15 minutes"),
                    (30, "30 minutes"),
                    (60, "1 hour"),
                    (0, "Never"),
                ];
                let label = choices
                    .iter()
                    .find(|(minutes, _)| *minutes == self.preferences.lock_minutes.unwrap_or(5))
                    .map_or("5 minutes", |(_, label)| *label);
                menu::combo("idle-lock")
                    .width(140.)
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        menu::prepare_combo(ui);
                        for (minutes, label) in choices {
                            menu::choose(
                                ui,
                                &mut self.preferences.lock_minutes,
                                Some(minutes),
                                label,
                            );
                        }
                    });
            });
        });
        ui.add_space(12.);
        dialog::section(ui, "Quick unlock");
        hint(
            ui,
            if cfg!(windows) {
                "Your PIN works on this device. Security key unlock is available on Linux."
            } else {
                "Optional on this device. Your password always works."
            },
        );
        let status = *settings.status.get_or_insert_with(|| methods(&id));
        group(ui, |ui| {
            settings.method(ui, Method::Pin, status.pin);
            #[cfg(target_os = "linux")]
            settings.method(ui, Method::SecurityKey, status.security_key);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_parchment_pin_setup_requires_six_matching_digits() {
        let mut form = Form {
            current: Secret::new("password".into()),
            new: Secret::new("0012".into()),
            confirm: Secret::new("0012".into()),
            ..Default::default()
        };
        assert!(form.validate(Edit::Enable(Method::Pin)).is_err());
        assert!(form.validate(Edit::Enable(Method::SecurityKey)).is_ok());
        assert!(form.validate(Edit::Change).is_ok());
        form.new.push_str("34");
        assert!(form.validate(Edit::Enable(Method::Pin)).is_err());
        form.confirm.push_str("34");
        assert!(form.validate(Edit::Enable(Method::Pin)).is_ok());
    }

    #[test]
    fn new_pin_advances_focus_without_replaying_digits_or_saving() {
        use egui::{Event, RawInput};
        let new_id = egui::Id::unique(("workspace-secret", "New PIN"));
        let confirm_id = egui::Id::unique(("workspace-secret", "Confirm PIN"));
        for (width, paste) in [(330., true), (490., false)] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut form = Form::default();
            let frame = |form: &mut Form, events| {
                let mut submitted = false;
                ctx.run_ui(
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        submitted |= form.pin_fields(ui);
                    },
                )
                .drop_without_applying_deltas();
                submitted
            };
            assert!(!frame(&mut form, vec![]));
            ctx.memory_mut(|m| m.request_focus(new_id));
            if paste {
                assert!(!frame(&mut form, vec![Event::Paste("001234".into())]));
            } else {
                for digit in ["0", "0", "1", "2", "3"] {
                    assert!(!frame(&mut form, vec![Event::Text(digit.into())]));
                    assert!(ctx.memory(|m| m.has_focus(new_id)));
                }
                assert!(!frame(&mut form, vec![Event::Text("4".into())]));
            }
            assert!(ctx.memory(|m| m.has_focus(confirm_id)));
            assert_eq!(&**form.new, "001234");
            assert!(form.confirm.is_empty());
            assert!(!frame(&mut form, vec![Event::Text("0".into())]));
            assert_eq!(&**form.confirm, "0");
            assert!(!frame(&mut form, vec![Event::Paste("01234".into())]));
            assert_eq!(form.confirm, form.new);
            assert!(frame(
                &mut form,
                vec![Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]
            ));

            // More than one physical key may arrive in a single frame.
            ctx.memory_mut(|m| m.request_focus(new_id));
            assert!(!frame(
                &mut form,
                vec![
                    Event::Key {
                        key: Key::A,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::COMMAND,
                    },
                    Event::Text("98765".into()),
                    Event::Text("4".into()),
                    Event::Text("9".into()),
                ]
            ));
            assert!(ctx.memory(|m| m.has_focus(confirm_id)));
            assert_eq!(&**form.new, "987654");
            assert_eq!(&**form.confirm, "9");
            assert!(!frame(&mut form, vec![Event::Text("8".into())]));
            assert_eq!(&**form.confirm, "98");
        }
    }

    #[test]
    fn quick_setup_requires_an_existing_password_and_verifies_it_before_any_device_io() -> Result<()>
    {
        let credentials = security::credentials("primary workspace password")?;
        for method in [Method::Pin, Method::SecurityKey] {
            let form = || Form {
                current: Secret::new("wrong".into()),
                new: Secret::new("001234".into()),
                confirm: Secret::new("001234".into()),
                ..Default::default()
            };
            assert!(form().apply(Edit::Enable(method), None).is_err());
            let err = form()
                .apply(Edit::Enable(method), Some(credentials.clone()))
                .err()
                .unwrap();
            assert_eq!(err.to_string(), "Incorrect workspace password.");
        }
        assert!(
            Form::default()
                .apply(Edit::Decrypt, Some(credentials))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn enabled_methods_and_all_security_controls_render() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            let mut settings = Settings::default();
            for method in [Method::Pin, Method::SecurityKey] {
                settings.method(ui, method, true);
                settings.method(ui, method, false);
            }
        })
        .drop_without_applying_deltas();
    }
}
