//! Preferences belong to this installation and never enter page history or workspace copies.
use super::*;
use crate::shortcuts::Bindings;
use serde::{Deserialize, Serialize};

#[cfg(any(target_os = "linux", windows))]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum SidebarBrand {
    #[default]
    Auto,
    Show,
    Hide,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    pub ai: ai::Preferences,
    pub appearance: theme::Appearance,
    pub markdown_on_double_click: bool,
    pub bindings: Bindings,
    pub hidden_sidebar_actions: BTreeSet<Action>,
    #[cfg(any(target_os = "linux", windows))]
    pub sidebar_brand: SidebarBrand,
    #[cfg(any(target_os = "linux", windows))]
    pub hide_tray_icon: bool,
    pub mute_locked_reminders: bool,
    pub sound: sound::Settings,
    pub lock_minutes: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum SettingsTab {
    #[default]
    Workspace,
    Sync,
    Appearance,
    #[cfg(any(target_os = "linux", windows))]
    Theme,
    Notifications,
    Ai,
    Security,
    Shortcuts,
    Licenses,
    About,
}

pub(super) fn config_path() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    let file = "settings.json";
    #[cfg(not(target_os = "android"))]
    let file = "config.toml";
    parchment_sync::paths::config_dir().map(|dir| dir.join(file))
}

impl Preferences {
    pub(super) fn read(path: &Path) -> Result<Self> {
        #[cfg(not(target_os = "android"))]
        let settings: Self = parchment_sync::config::read_preferences(path)?;
        #[cfg(target_os = "android")]
        let settings: Self = Self::read_android(path)?;
        #[cfg(target_os = "android")]
        settings.bindings.validate().map_err(anyhow::Error::msg)?;
        Ok(settings)
    }

    #[cfg(target_os = "android")]
    fn read_android(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(data) => data,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error.into()),
        };
        Ok(serde_json::from_slice(&bytes)?)
    }

    #[cfg(not(target_os = "android"))]
    fn write(&self, path: &Path) -> Result<()> {
        parchment_sync::config::write_preferences(path, self)
    }

    #[cfg(target_os = "android")]
    fn write(&self, path: &Path) -> Result<()> {
        let parent = path.parent().context("No settings directory")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }

    pub fn apply(&self, ctx: &egui::Context) {
        self.appearance.apply(ctx);
        self.bindings.install(ctx);
    }
}

impl Notebook {
    pub(super) fn load_preferences(&mut self) {
        let Some(path) = config_path() else {
            return;
        };
        match Preferences::read(&path) {
            Ok(settings) => self.preferences = settings,
            Err(error) => {
                self.status = Some(Notice::error(
                    "Using default settings",
                    format!("Couldn’t read {}. {error}", path.display()),
                ));
                return;
            }
        }
        #[cfg(not(target_os = "android"))]
        if let Some(dir) = parchment_sync::paths::state_dir() {
            match ai::Device::read(&dir) {
                Ok(device) => self.preferences.ai.device = device,
                Err(e) => {
                    self.status = Some(Notice::error(
                        "Couldn’t read local AI permissions",
                        e.to_string(),
                    ))
                }
            }
        }
        self.preferences_path = Some(path);
    }

    pub(super) fn update_preferences(
        &mut self,
        ctx: &egui::Context,
        before: &Preferences,
        close: bool,
    ) {
        #[cfg(not(target_os = "android"))]
        if self.preferences.ai.device != before.ai.device
            && let Err(e) = parchment_sync::paths::state_dir()
                .context("No local state directory")
                .and_then(|dir| {
                    self.preferences
                        .ai
                        .device
                        .save_changes(&before.ai.device, &dir)
                })
        {
            self.status = Some(Notice::error(
                "Couldn’t save local AI permissions",
                e.to_string(),
            ));
        }
        if self.preferences != *before {
            self.preferences.apply(ctx);
            self.preferences_due = Some(Instant::now() + SAVE_DELAY);
        }
        let Some(due) = self.preferences_due else {
            return;
        };
        if !close && due > Instant::now() {
            ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
            return;
        }
        self.preferences_due = None;
        let result = self
            .preferences_path
            .as_deref()
            .context("No per-user configuration directory")
            .and_then(|path| self.preferences.write(path));
        if let Err(error) = result {
            self.status = Some(Notice::error("Couldn’t save settings", error.to_string()));
        }
    }

    pub(super) fn show_settings(&mut self, tab: SettingsTab) {
        self.settings_tab = tab;
        self.settings_directory = settings::Directory::new(tab);
        self.recorder = Default::default();
        self.workspace_dialog = Some(WorkspaceDialog::Settings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::{Action, Chord};

    #[cfg(not(target_os = "android"))]
    #[test]
    fn preferences_and_global_shortcuts_share_one_document() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        let shortcut = "# keep this\n[global_shortcuts]\nquick_capture = ['Ctrl+Alt+J']\n";
        fs::write(&path, shortcut)?;
        let mut prefs = Preferences::read(&path)?;
        prefs.appearance.zoom_in();
        prefs.bindings.set(Action::NewTab, None).unwrap();
        prefs.write(&path)?;
        let saved = fs::read_to_string(&path)?;
        assert!(saved.contains(shortcut));
        assert!(saved.contains("[preferences.appearance]"));
        assert_eq!(Preferences::read(&path)?, prefs);
        prefs.bindings = Bindings::default();
        prefs.write(&path)?;
        assert_eq!(Preferences::read(&path)?, prefs);
        assert!(fs::read_to_string(&path)?.contains(shortcut));
        Ok(())
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn invalid_user_config_is_never_overwritten() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        for bad in [
            "[broken",
            "[preferences.appearance]\nsize = 'large'",
            r#"[preferences.bindings]
search = { key = "A", ctrl = true, shift = false, alt = false }"#,
        ] {
            fs::write(&path, bad)?;
            assert!(Preferences::read(&path).is_err());
            assert!(Preferences::default().write(&path).is_err());
            assert_eq!(fs::read_to_string(&path)?, bad);
        }
        Ok(())
    }

    #[test]
    fn sidebar_visibility_defaults_to_visible_and_round_trips_independently_of_shortcuts()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        let mut prefs: Preferences = serde_json::from_str("{}")?;
        assert!(prefs.hidden_sidebar_actions.is_empty());
        prefs
            .hidden_sidebar_actions
            .extend([Action::Search, Action::Today, Action::AiChat]);
        prefs.write(&path)?;
        let saved = Preferences::read(&path)?;
        assert_eq!(saved, prefs);
        assert_eq!(saved.bindings, Bindings::default());
        Ok(())
    }

    #[test]
    fn notification_preferences_round_trip_without_workspace_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        let mut prefs: Preferences = serde_json::from_str("{}")?;
        assert_eq!(prefs.sound, sound::Settings::default());
        prefs.sound = serde_json::from_str(
            r#"{"tone":"marimba","volume":28,"muted":true,"errors":false,"confirmations":true}"#,
        )?;
        prefs.write(&path)?;
        assert_eq!(Preferences::read(&path)?, prefs);
        Ok(())
    }

    #[test]
    fn preferences_store_display_and_binding_changes_independently_of_notes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("ing.ovenl.parchment/config.toml");
        let mut settings = Preferences::read(&path)?;
        assert!(!path.exists());
        #[cfg(any(target_os = "linux", windows))]
        {
            assert!(!settings.hide_tray_icon);
            settings.hide_tray_icon = true;
        }
        settings.appearance.zoom_in();
        settings
            .bindings
            .set(Action::Search, Some(Chord::new(Key::F3, Modifiers::NONE)))
            .unwrap();
        settings.bindings.set(Action::NewTab, None).unwrap();
        settings.write(&path)?;
        assert_eq!(Preferences::read(&path)?, settings);
        #[cfg(any(target_os = "linux", windows))]
        {
            settings.hide_tray_icon = false;
        }
        settings.appearance.reset_zoom();
        settings.bindings = Bindings::default();
        settings.write(&path)?;
        assert_eq!(Preferences::read(&path)?, Preferences::default());
        Ok(())
    }
}
