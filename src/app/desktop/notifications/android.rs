//! Only schedule metadata crosses the Android bridge. Plain workspaces can
//! opt into persistence. The encrypted queue lives only in this process.
use super::*;
use crate::database::Schedule;
use chrono::{Local, Timelike};
use jni::{
    EnvUnowned,
    errors::ThrowRuntimeExAndDefault,
    objects::{JClass, JString},
};
use reminders::android::Queue;
use serde_json::{Value, json};
use std::{os::unix::fs::MetadataExt, sync::Weak, time::SystemTime};

// Called by the receiver even when there is no NativeActivity. Android
// supplies the current wall time, including changes to the device time zone.
#[unsafe(no_mangle)]
pub extern "system" fn Java_ing_ovenl_parchment_Reminders_plan<'frame>(
    mut bridge: EnvUnowned<'frame>,
    _class: JClass<'frame>,
    schedules: JString<'frame>,
    receipts: JString<'frame>,
    wall_time: JString<'frame>,
    path: JString<'frame>,
    identity: JString<'frame>,
) -> JString<'frame> {
    bridge
        .with_env(|env| {
            let encode = || -> Result<String> {
                let now = wall_time.to_string().parse()?;
                let sent = serde_json::from_str(&receipts.to_string())?;
                let path = path.to_string();
                if path.is_empty() {
                    let queue: Queue = serde_json::from_str(&schedules.to_string())?;
                    return Ok(serde_json::to_string(&queue.plan(now, &sent))?);
                }
                // Broadcasts can race background LAN imports or file replacement.
                // Refresh only an opted-in plain file, never a locked workspace.
                let path = Path::new(&path);
                if !path.try_exists()?
                    || file_identity(path)? != identity.to_string()
                    || crate::security::encrypted_id(path)?.is_some()
                {
                    return Ok(r#"{"retired":true}"#.into());
                }
                let (_, queue) = Store::read_changed(path, None, |w| Queue::snapshot(w, now))?
                    .context("Missing reminder snapshot")?;
                let mut plan = serde_json::to_value(queue.plan(now, &sent))?;
                plan["schedules"] = json!(serde_json::to_string(&queue)?);
                Ok(plan.to_string())
            };
            let result = encode()
                .map_err(|_| jni::errors::Error::ParseFailed("reminder schedule".into()))?;
            JString::from_str(env, result)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

fn file_identity(path: &Path) -> Result<String> {
    let file = fs::metadata(path)?;
    Ok(format!("{}:{}", file.dev(), file.ino()))
}

pub(super) struct Registration {
    key: String,
    plain_path: Option<PathBuf>,
    identity: String,
    encrypted: bool,
    enabled: bool,
    audible: bool,
    allowed: bool,
    problem: Option<String>,
    snapshot: Weak<Workspace>,
    digest: Option<[u8; 32]>,
    minute: Option<i64>,
    checked: Instant,
}

impl Registration {
    pub(super) fn active(&self) -> bool {
        self.enabled && self.allowed && self.problem.is_none()
    }

    fn send(&mut self, mut request: Value) -> bool {
        request["workspace"] = json!(self.key);
        request["file"] = json!(self.identity);
        request["path"] = json!(self.plain_path);
        request["encrypted"] = json!(self.encrypted);
        request["enabled"] = json!(self.enabled);
        request["audible"] = json!(self.audible);
        self.checked = Instant::now();
        let response = crate::android::call("reminders", &request.to_string())
            .and_then(|s| Ok(serde_json::from_str::<Value>(&s)?));
        match response {
            Ok(status) => {
                self.enabled = status["enabled"].as_bool().unwrap_or(false);
                self.allowed = status["allowed"].as_bool().unwrap_or(false);
                self.problem = None;
                true
            }
            Err(error) => {
                self.problem = Some(format!("Could not update Android reminders. {error}"));
                false
            }
        }
    }

    fn update(&mut self, workspace: &std::sync::Arc<Workspace>, toggle: bool) {
        let now = Local::now();
        let minute = now.timestamp().div_euclid(60);
        if !toggle && !self.enabled {
            return;
        }
        let tick = self.minute != Some(minute);
        self.minute = Some(minute);
        if toggle || self.snapshot.as_ptr() != std::sync::Arc::as_ptr(workspace) {
            let queue = self
                .enabled
                .then(|| Queue::snapshot(workspace, now.naive_local()));
            let schedules = serde_json::to_string(&queue).expect("serializable reminder queue");
            let digest = Sha256::digest(&schedules).into();
            if toggle || self.digest != Some(digest) {
                if !self.send(json!({
                    "action": "replace", "schedules": schedules, "ask": toggle && self.enabled
                })) {
                    if toggle {
                        self.enabled = !self.enabled;
                    }
                    return;
                }
                self.digest = Some(digest);
                self.snapshot = std::sync::Arc::downgrade(workspace);
                return;
            }
            self.snapshot = std::sync::Arc::downgrade(workspace);
        }
        if tick {
            self.send(json!({"action":"tick"}));
        }
    }
}

impl Notebook {
    pub(in crate::app) fn configure_reminders(&mut self) {
        let path = self.store.path();
        let encrypted = self.store.credentials().is_some();
        self.desktop.notifications = file_identity(path).ok().map(|identity| {
            let mut reg = Registration {
                key: workspace_key(path),
                plain_path: (!encrypted).then(|| path.to_owned()),
                identity,
                encrypted,
                enabled: encrypted && !self.preferences.mute_locked_reminders,
                audible: self.preferences.sound.reminder_audible(),
                allowed: false,
                problem: None,
                snapshot: Weak::new(),
                digest: None,
                minute: None,
                checked: Instant::now(),
            };
            reg.send(json!({"action": "open"}));
            reg
        });
        self.refresh_android_reminders();
    }

    pub(in crate::app) fn refresh_android_reminders(&mut self) {
        if let Some(reg) = &mut self.desktop.notifications {
            reg.update(&self.saved, false);
        }
    }

    pub(in crate::app) fn notification_settings(&mut self, ui: &mut Ui) {
        self.audio.controls(ui, &mut self.preferences.sound);
        ui.add_space(6.);
        dialog::section(ui, "Android reminders");
        settings::group(ui, |ui| {
            let Some(reg) = &mut self.desktop.notifications else {
                settings::hint(ui, "Reopen this workspace to set up Android reminders.");
                return;
            };
            let audible = self.preferences.sound.reminder_audible();
            if audible != reg.audible {
                reg.audible = audible;
                reg.send(json!({"action":"tick"}));
            }
            let label = if reg.encrypted {
                "Notify while locked"
            } else {
                "Notify when closed"
            };
            if settings::toggle(ui, label, reg.enabled) {
                reg.enabled = !reg.enabled;
                reg.update(&self.saved, true);
                if reg.encrypted {
                    self.preferences.mute_locked_reminders = !reg.enabled;
                }
            }
            settings::hint(
                ui,
                if reg.encrypted {
                    "Only counts appear. Schedules stay in memory until Parchment closes. Unlock again after a restart."
                } else {
                    "Only counts appear. Parchment saves reminder times on this device. Android may delay alerts to save battery."
                },
            );
            if reg.enabled {
                settings::hint(
                    ui,
                    "Android controls the tone and volume of system notifications.",
                );
                if reg.checked.elapsed() >= Duration::from_secs(1) {
                    let previously_allowed = reg.allowed;
                    reg.send(json!({"action":"status"}));
                    if !previously_allowed && reg.allowed {
                        // A grant in Android Settings has no permission callback.
                        reg.send(json!({"action":"tick"}));
                    }
                }
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                if !reg.allowed {
                    settings::hint(
                        ui,
                        "Allow notifications for Parchment to receive reminders outside the editor.",
                    );
                }
                if ui.button("Android notification settings").clicked() {
                    reg.send(json!({"action":"settings"}));
                }
            }
            if let Some(problem) = &reg.problem {
                ui.colored_label(theme::palette().danger, problem);
            }
        });
    }
}

// Android owns delivery and wakeups. The lock screen independently counts
// pending cards, even if the user denies the notification permission.
pub(in crate::app) struct LockedReminders {
    schedules: Vec<Schedule>,
    ctx: egui::Context,
}

impl LockedReminders {
    pub(in crate::app) fn start(
        workspace: &Workspace,
        ctx: &egui::Context,
        since: SystemTime,
        _sound: sound::Settings,
    ) -> Option<Self> {
        let mut schedules = Vec::new();
        reminders::visit_alerts(
            workspace,
            chrono::DateTime::<Local>::from(since).naive_local(),
            |_, s| schedules.push(s),
        );
        (!schedules.is_empty()).then(|| Self {
            schedules,
            ctx: ctx.clone(),
        })
    }

    pub(in crate::app) fn label(&self) -> Option<String> {
        let now = Local::now();
        self.ctx
            .request_repaint_after(Duration::from_secs(u64::from(60 - now.second())));
        let due = self
            .schedules
            .iter()
            .filter(|s| s.due(now.naive_local()).is_some())
            .count();
        match due {
            0 => None,
            1 => Some("1 reminder due".into()),
            _ => Some(format!("{due} reminders due")),
        }
    }
}
