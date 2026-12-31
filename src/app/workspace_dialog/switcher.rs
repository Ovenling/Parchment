//! The normal open path selects a workspace. Only an explicit import opens a file picker.
use super::*;
use crate::security::Credentials;
use workspace_catalog::Entry;

enum Mode {
    List,
    Name {
        creating: bool,
        input: String,
        focus: bool,
    },
    Unlock(PathBuf, Box<protection::Unlock>),
}

pub(in crate::app) struct Switcher {
    entries: Vec<Entry>,
    mode: Mode,
    error: Option<String>,
}

pub(in crate::app) enum SwitchResult {
    Close,
    Open(PathBuf, Option<Credentials>),
}

enum Choice {
    Close,
    List,
    New,
    Rename,
    Open(PathBuf),
    Submit,
    Import,
}

impl Notebook {
    pub(in crate::app) fn rename_workspace_dialog(&mut self) {
        let mut picker = Switcher::new(self);
        picker.edit(self, false);
        self.workspace_dialog = Some(WorkspaceDialog::Switch(Box::new(picker)));
    }

    fn create_workspace(&mut self, ctx: &egui::Context, name: &str) -> Result<()> {
        let mut workspace = Workspace::default();
        workspace.rename(name)?;
        workspace.library.workspace_id = Some(crate::model::new_id());
        let home = workspace.add_page("Home", None);
        if !self.flush() {
            bail!("Save the current workspace before creating another.");
        }
        let path = workspace_catalog::new_path(self.store.path());
        Store::save_copy(&workspace, Some(home), &path, None)?;
        workspace_catalog::remember(&path, workspace.name(), false)?;
        self.apply_file_action(ctx, &FileDialog::open_synced(path), None)
    }

    fn rename_workspace(&mut self, name: &str) -> Result<()> {
        self.workspace.rename(name)?;
        self.mark_dirty();
        if !self.flush() {
            bail!("Could not save the workspace name. Retry the save.");
        }
        Ok(())
    }
}

impl Switcher {
    pub(super) fn new(app: &Notebook) -> Self {
        Self::for_path(app.store.path())
    }

    pub(in crate::app) fn for_path(active: &Path) -> Self {
        Self {
            entries: workspace_catalog::entries(active),
            mode: Mode::List,
            error: None,
        }
    }

    fn edit(&mut self, app: &Notebook, creating: bool) {
        self.mode = Mode::Name {
            creating,
            input: if creating {
                String::new()
            } else {
                app.workspace.name().to_owned()
            },
            focus: true,
        };
    }

    fn list(&self, app: Option<&Notebook>, ui: &mut Ui, choice: &mut Option<Choice>) {
        let icon = |encrypted| {
            if encrypted {
                Icon::Glyph("lock-keyhole")
            } else {
                Icon::Glyph("panels-top-left")
            }
        };
        if let Some(app) = app {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 52.).max(30.);
                ui.allocate_ui(egui::vec2(width, 38.), |ui| {
                    if ui
                        .add(
                            Button::new((
                                theme::icon(ui, icon(app.store.credentials().is_some()), 17.)
                                    .tint(theme::palette().accent),
                                RichText::new(app.workspace.name()).font(bold(15.)),
                                egui::Atom::grow(),
                                theme::icon(ui, Icon::Check, 16.).tint(theme::palette().accent),
                            ))
                            .min_size(egui::vec2(ui.available_width(), 38.))
                            .selected(true)
                            .truncate(),
                        )
                        .accessible_name(format!("{} · Current workspace", app.workspace.name()))
                        .clicked()
                    {
                        *choice = Some(Choice::Close);
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog::touch_icon_button(ui, Icon::Pencil, "Rename workspace", true)
                        .clicked()
                    {
                        *choice = Some(Choice::Rename);
                    }
                });
            });
        } else if self.entries.is_empty() {
            settings::hint(ui, "No other workspaces on this device.");
            return;
        } else {
            settings::hint(ui, "Your current workspace will stay locked.");
        }
        for entry in &self.entries {
            if dialog::row(ui, icon(entry.encrypted), &entry.name, false).clicked() {
                *choice = Some(Choice::Open(entry.path.clone()));
            }
        }
        if app.is_none() {
            return;
        }
        ui.separator();
        if dialog::row(ui, Icon::Plus, "New workspace", false).clicked() {
            *choice = Some(Choice::New);
        }
        if dialog::row(ui, Icon::Glyph("file-input"), "Import workspace…", false).clicked() {
            *choice = Some(Choice::Import);
        }
    }

    fn select(
        &mut self,
        app: Option<&mut Notebook>,
        ctx: &egui::Context,
        choice: Choice,
    ) -> Result<Option<SwitchResult>> {
        self.error = None;
        match choice {
            Choice::Close => return Ok(Some(SwitchResult::Close)),
            Choice::Open(path) => {
                if let Some(prompt) = protection::Unlock::probe(&path)? {
                    self.mode = Mode::Unlock(path, Box::new(prompt));
                } else {
                    return Ok(Some(SwitchResult::Open(path, None)));
                }
            }
            Choice::List => self.mode = Mode::List,
            Choice::New | Choice::Rename => {
                self.edit(
                    app.context("Unlock to manage workspaces.")?,
                    matches!(choice, Choice::New),
                );
            }
            Choice::Import => {
                let app = app.context("Unlock to import a workspace.")?;
                app.workspace_dialog = Some(WorkspaceDialog::File(FileDialog::new(
                    FileAction::Open,
                    app.store.path(),
                )));
                return Ok(Some(SwitchResult::Close));
            }
            Choice::Submit => {
                let app = app.context("Unlock to manage workspaces.")?;
                if let Mode::Name {
                    creating, input, ..
                } = &self.mode
                {
                    if *creating {
                        app.create_workspace(ctx, input)?;
                    } else {
                        app.rename_workspace(input)?;
                    }
                    return Ok(Some(SwitchResult::Close));
                }
            }
        }
        Ok(None)
    }

    pub(in crate::app) fn failed(&mut self, error: anyhow::Error) {
        self.mode = Mode::List;
        self.error = Some(format!("{error:#}"));
    }

    pub(super) fn show(mut self: Box<Self>, app: &mut Notebook, ctx: &egui::Context) {
        match self.pick(ctx, Some(app)) {
            Some(SwitchResult::Close) => return,
            Some(SwitchResult::Open(path, key)) => {
                match app.apply_file_action(ctx, &FileDialog::open_synced(path), key) {
                    Ok(()) => return,
                    Err(error) => self.failed(error),
                }
            }
            None => {}
        }
        app.workspace_dialog = Some(WorkspaceDialog::Switch(self));
    }

    // Without an open editor only existing destinations are available.
    pub(in crate::app) fn pick(
        &mut self,
        ctx: &egui::Context,
        app: Option<&mut Notebook>,
    ) -> Option<SwitchResult> {
        if let Mode::Unlock(path, unlock) = &mut self.mode {
            let mut cancel = false;
            if let Some(key) = unlock.show(ctx, protection::Footer::Cancel(&mut cancel)) {
                return Some(SwitchResult::Open(path.clone(), Some(key)));
            }
            if cancel {
                self.mode = Mode::List;
                ctx.request_repaint();
            }
            return None;
        }
        let (title, glyph) = match self.mode {
            Mode::Name { creating: true, .. } => ("New workspace", Icon::Plus),
            Mode::Name {
                creating: false, ..
            } => ("Rename workspace", Icon::Pencil),
            _ if app.is_none() => ("Switch workspace", Icon::Glyph("folders")),
            _ => ("Workspaces", Icon::Glyph("folders")),
        };
        let mut open = true;
        let mut choice = None;
        let modal = workspace_modal(ctx, title).show(ctx, |ui| {
            workspace_header(
                ui,
                title,
                theme::icon(ui, glyph, 18.).tint(theme::palette().accent),
                &mut open,
            );
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .min_scrolled_height(50.)
                .max_height(ui.available_height().min(445.))
                .show(ui, |ui| {
                    if let Some(message) = &self.error {
                        ui.colored_label(theme::palette().danger, message);
                    }
                    if let Mode::Name {
                        creating,
                        input,
                        focus,
                    } = &mut self.mode
                    {
                        dialog::section(ui, "Workspace name");
                        let field = ui
                            .add(theme::search_field(input, "e.g. Personal or Work").char_limit(80))
                            .accessible_name("Workspace name");
                        if std::mem::take(focus) {
                            field.request_focus();
                        }
                        if *creating {
                            settings::hint(
                                ui,
                                "Starts with a blank Home page and no password. You can add one in Security settings.",
                            );
                        } else if app.as_ref().is_some_and(|a| a.lan.is_configured()) {
                            settings::hint(ui, "This name will update on linked devices.");
                        }
                        ui.add_space(6.);
                        ui.horizontal_wrapped(|ui| {
                            let enter =
                                field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                            let enabled = !input.trim().is_empty();
                            let submit = ui
                                .add_enabled_ui(enabled, |ui| {
                                    dialog::primary(
                                        ui,
                                        if *creating {
                                            "Create workspace"
                                        } else {
                                            "Save name"
                                        },
                                    )
                                })
                                .inner
                                .clicked();
                            if enabled && (submit || enter) {
                                choice = Some(Choice::Submit);
                            }
                            if ui.button("Cancel").clicked() {
                                choice = Some(Choice::List);
                            }
                        });
                    } else {
                        self.list(app.as_deref(), ui, &mut choice);
                    }
                });
        });
        if !open || modal.should_close() {
            return Some(SwitchResult::Close);
        }
        let choice = choice?;
        ctx.request_repaint();
        match self.select(app, ctx, choice) {
            Ok(result) => result,
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_workspaces_switch_without_moving_files_or_replacing_notes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let current = dir.path().join("active-workspace");
        let original = dir.path().join("workspace.sqlite3");
        let ctx = egui::Context::default();
        let mut app = Notebook::open(&original, Some(current.clone()), false)?;
        assert_eq!(app.workspace.name(), "Personal");
        app.workspace.add_page("Only in original", None);
        app.rename_workspace("  Garden  ")?;
        assert_eq!(workspace_catalog::label(&original), "Garden");
        assert_eq!(app.store.path(), original);
        assert!(app.create_workspace(&ctx, "   ").is_err());
        app.create_workspace(&ctx, "Travel")?;
        let second = app.store.path().to_owned();
        assert_ne!(second, original);
        assert_eq!(fs::read_to_string(&current)?, second.to_string_lossy());
        assert_eq!(app.workspace.name(), "Travel");
        assert_eq!(app.workspace.pages.len(), 1);
        assert!(
            Switcher::new(&app)
                .entries
                .iter()
                .any(|e| e.name == "Garden")
        );
        let selection =
            Switcher::new(&app).select(Some(&mut app), &ctx, Choice::Open(original.clone()))?;
        let Some(SwitchResult::Open(path, key)) = selection else {
            panic!("Expected the original workspace");
        };
        app.apply_file_action(&ctx, &FileDialog::open_synced(path), key)?;
        assert_eq!(app.workspace.name(), "Garden");
        assert!(
            app.workspace
                .pages
                .values()
                .any(|p| p.title == "Only in original")
        );
        assert_eq!(fs::read_to_string(current)?, original.to_string_lossy());
        assert_eq!(Store::open_existing(&second)?.1.name(), "Travel");
        Ok(())
    }

    #[test]
    fn encrypted_switcher_requires_unlock_before_switching() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let private = dir.path().join("file.sqlite3");
        let (mut store, before, _) = Store::open(&private)?;
        let mut w = before.clone();
        w.rename("Private project")?;
        store.save(&before, &w, None)?;
        store.protect(Some((crate::security::Key::new([4; 32]), [5; 16])))?;
        drop(store);
        workspace_catalog::remember(&private, w.name(), true)?;
        let mut app = Notebook::open(&dir.path().join("original.sqlite3"), None, false)?;
        let mut picker = Switcher::new(&app);
        assert!(
            picker
                .entries
                .iter()
                .any(|e| e.encrypted && e.name == "Locked workspace")
        );
        assert!(
            picker
                .select(Some(&mut app), &ctx, Choice::Open(private))?
                .is_none()
        );
        assert!(matches!(picker.mode, Mode::Unlock(_, _)));
        assert_eq!(app.workspace.name(), "Personal");
        Ok(())
    }
}
