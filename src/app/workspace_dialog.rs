use super::*;
mod switcher;
use crate::file_chooser;
#[cfg(not(target_os = "android"))]
use crate::file_chooser::FileFilter;
use std::{
    sync::mpsc,
    time::{SystemTime, UNIX_EPOCH},
};
pub(super) use switcher::{SwitchResult, Switcher};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FileAction {
    Backup,
    SaveCopy,
    Restore,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Source,
    Destination,
}

#[cfg(not(target_os = "android"))]
type SelectionResult = Result<Option<PathBuf>>;
#[cfg(target_os = "android")]
type SelectionResult = Result<Option<file_chooser::Selection>>;

pub(super) struct FileDialog {
    pub(super) action: FileAction,
    pub(super) source: Option<PathBuf>,
    pub(super) destination: PathBuf,
    pending: Option<(Field, mpsc::Receiver<SelectionResult>)>,
    error: Option<String>,
    focus_picker: Option<Field>,
    #[cfg(target_os = "android")]
    imported: Option<file_chooser::Selection>,
}

pub(super) enum WorkspaceDialog {
    Switch(Box<Switcher>),
    Settings,
    File(FileDialog),
    Unlock(FileDialog, Box<protection::Unlock>),
}

impl Notebook {
    pub(super) fn start_file_dialog(&mut self, action: FileAction) {
        self.workspace_dialog = Some(if action == FileAction::Open {
            WorkspaceDialog::Switch(Box::new(Switcher::new(self)))
        } else {
            WorkspaceDialog::File(FileDialog::new(action, self.store.path()))
        });
    }

    pub(super) fn workspace_dialog(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let mut dialog = match self.workspace_dialog.take() {
            None => return,
            Some(WorkspaceDialog::Settings) => return self.settings(ctx),
            Some(WorkspaceDialog::Switch(switcher)) => return switcher.show(self, ctx),
            Some(WorkspaceDialog::File(dialog)) => dialog,
            Some(WorkspaceDialog::Unlock(mut dialog, mut unlock)) => {
                let mut cancel = false;
                if let Some(credentials) = unlock.show(ctx, protection::Footer::Cancel(&mut cancel))
                {
                    if let Err(error) = self.finish_file_dialog(ctx, &dialog, Some(credentials)) {
                        dialog.error = Some(format!("{error:#}"));
                        self.workspace_dialog = Some(WorkspaceDialog::File(dialog));
                    }
                } else if cancel {
                    self.workspace_dialog = Some(WorkspaceDialog::File(dialog));
                } else {
                    self.workspace_dialog = Some(WorkspaceDialog::Unlock(dialog, unlock));
                }
                return;
            }
        };
        match dialog.show(ctx) {
            Decision::Cancel => return,
            Decision::Confirm => {
                let source = dialog.source.as_deref().filter(|_| dialog.needs_source());
                match source.map(protection::Unlock::probe).transpose() {
                    Ok(Some(Some(unlock))) => {
                        self.workspace_dialog =
                            Some(WorkspaceDialog::Unlock(dialog, Box::new(unlock)));
                        ctx.request_repaint();
                        return;
                    }
                    Err(error) => dialog.error = Some(format!("{error:#}")),
                    _ => match self.finish_file_dialog(ctx, &dialog, None) {
                        Ok(()) => return,
                        Err(error) => dialog.error = Some(format!("{error:#}")),
                    },
                }
            }
            Decision::Browse(field, title) => dialog.browse(ctx, frame, field, title),
            Decision::Wait => {}
        }
        self.workspace_dialog = Some(WorkspaceDialog::File(dialog));
    }

    fn finish_file_dialog(
        &mut self,
        ctx: &egui::Context,
        dialog: &FileDialog,
        credentials: Option<crate::security::Credentials>,
    ) -> Result<()> {
        #[cfg(target_os = "android")]
        if dialog.action == FileAction::Backup {
            if !self.flush() {
                bail!("Save the current workspace before backing it up.");
            }
            self.request_document(Job::Backup);
            return Ok(());
        }
        if dialog.action == FileAction::Open {
            // The import picker is the only external Open path. Named workspaces
            // switch directly and never restore or replace the original.
            let mut copy = FileDialog::new(FileAction::Restore, self.store.path());
            copy.source = dialog.source.clone();
            return self.apply_file_action(ctx, &copy, credentials);
        }
        self.apply_file_action(ctx, dialog, credentials)
    }
}

fn workspace_modal(ctx: &egui::Context, caption: &'static str) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(("workspace-file", caption)))
        .frame(dialog::adaptive_frame(ctx))
        .backdrop_color(egui::Color32::from_black_alpha(144))
}

fn workspace_header(ui: &mut Ui, caption: &str, icon: egui::Image<'static>, open: &mut bool) {
    let available = dialog::adaptive_available(ui.ctx());
    ui.set_width(available.x.clamp(180.0, 456.));
    ui.set_max_height(available.y.max(154.));
    dialog::adaptive_form_style(ui);
    dialog::heading(ui, caption, icon, open);
    ui.separator();
    ui.add_space(3.0);
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Wait,
    Browse(Field, &'static str),
    Cancel,
    Confirm,
}

impl FileDialog {
    pub(super) fn open_synced(path: PathBuf) -> Self {
        let mut dialog = Self::new(FileAction::Open, &path);
        dialog.source = Some(path);
        dialog
    }

    fn new(action: FileAction, workspace: &Path) -> Self {
        let clock = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let suggestion =
            |prefix: &str| workspace.with_file_name(format!("{prefix}-{clock}.sqlite3"));
        let destination = match action {
            FileAction::Backup => suggestion("parchment-backup"),
            FileAction::SaveCopy => suggestion("parchment-copy"),
            FileAction::Restore => workspace_catalog::new_path(workspace),
            FileAction::Open => workspace.to_owned(),
        };
        Self {
            action,
            source: None,
            destination,
            pending: None,
            error: None,
            #[cfg(target_os = "android")]
            imported: None,
            focus_picker: Some(match action {
                FileAction::Open | FileAction::Restore => Field::Source,
                _ => Field::Destination,
            }),
        }
    }

    fn needs_source(&self) -> bool {
        matches!(self.action, FileAction::Open | FileAction::Restore)
    }

    fn can_confirm(&self) -> bool {
        self.pending.is_none() && (!self.needs_source() || self.source.is_some())
    }

    fn browse(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        field: Field,
        title: &'static str,
    ) {
        let (sender, receiver) = mpsc::channel();
        self.pending = Some((field, receiver));
        self.error = None;
        #[cfg(not(target_os = "android"))]
        let suggested = match field {
            Field::Source => self.source.as_ref().unwrap_or(&self.destination),
            Field::Destination => &self.destination,
        }
        .clone();
        let ctx = ctx.clone();
        #[cfg(target_os = "android")]
        let _ = (frame, title);
        #[cfg(not(target_os = "android"))]
        let resolve_parent = crate::file_chooser::parent(frame);
        std::thread::spawn(move || {
            #[cfg(target_os = "android")]
            let result = file_chooser::open(&[], false, i64::MAX as u64, i64::MAX as u64);
            #[cfg(not(target_os = "android"))]
            let result = {
                let filters = [
                    FileFilter::new("SQLite databases")
                        .glob("*.sqlite3")
                        .glob("*.sqlite")
                        .glob("*.db"),
                    FileFilter::new("All files").glob("*"),
                ];
                let parent = resolve_parent();
                futures_lite::future::block_on(async {
                    match field {
                        Field::Source => {
                            file_chooser::open(parent, title, suggested.parent(), filters).await
                        }
                        Field::Destination => {
                            file_chooser::save(parent, title, &suggested, filters).await
                        }
                    }
                })
            };
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    // The native window may close without picking a file. In that case
    // preserve the selection and return focus to the button that opened it.
    fn poll(&mut self) -> bool {
        let Some((field, receiver)) = &self.pending else {
            return false;
        };
        let mut selected = false;
        match receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.error = Some("File chooser closed unexpectedly.".into())
            }
            Ok(Err(error)) => self.error = Some(error.to_string()),
            Ok(Ok(None)) => {}
            #[cfg(target_os = "android")]
            Ok(Ok(Some(files))) => {
                self.source = Some(files.paths[0].clone());
                self.imported = Some(files);
                selected = true;
            }
            #[cfg(not(target_os = "android"))]
            Ok(Ok(Some(path))) => {
                match field {
                    Field::Source => self.source = Some(path),
                    Field::Destination => self.destination = path,
                }
                selected = true;
            }
        }
        self.focus_picker = if !selected {
            Some(*field)
        } else if self.needs_source() && self.source.is_none() {
            Some(Field::Source)
        } else {
            None
        };
        self.pending = None;
        selected
    }

    fn file_button(&mut self, ui: &mut Ui, field: Field, label: &str) -> bool {
        let path = match field {
            #[cfg(target_os = "android")]
            Field::Source if self.imported.is_none() => None,
            Field::Source => self.source.as_deref(),
            Field::Destination => Some(self.destination.as_path()),
        };
        let waiting = self
            .pending
            .as_ref()
            .is_some_and(|(pending, _)| *pending == field);
        let name = path
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy());
        let text = if waiting {
            "Choosing file…"
        } else {
            name.as_deref().unwrap_or("Choose file…")
        };
        let icon = if path.is_some() {
            Icon::FileText
        } else {
            Icon::Folder
        };
        dialog::section(ui, label);
        let mut button = Button::new((
            theme::icon(ui, icon, 17.0).tint(theme::palette().accent),
            RichText::new(text).size(14.5).color(theme::palette().ink),
            egui::Atom::grow(),
        ))
        .gap(8.0)
        .min_size(egui::vec2(ui.available_width(), 38.0))
        .truncate();
        if path.is_some() && !waiting {
            button = button.right_text(
                RichText::new("Change…")
                    .color(theme::palette().accent)
                    .size(13.5),
            );
        }
        let response = ui
            .add_enabled(self.pending.is_none(), button)
            .accessible_name(format!("{label}, {text}"))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if self.focus_picker == Some(field) {
            response.request_focus();
            self.focus_picker = None;
        }
        #[cfg(not(target_os = "android"))]
        if let Some(path) = path
            && let Some(parent) = path.parent()
        {
            ui.add(
                egui::Label::new(
                    RichText::new(parent.display().to_string())
                        .size(13.0)
                        .color(theme::palette().muted),
                )
                .truncate(),
            )
            .on_hover_text(path.display().to_string());
        }
        response.clicked()
    }

    fn show(&mut self, ctx: &egui::Context) -> Decision {
        let picked = self.poll();
        let (caption, icon, action) = match self.action {
            FileAction::Backup => ("Back up workspace", Icon::Archive, "Back up"),
            FileAction::SaveCopy => ("Save workspace copy", Icon::Copy, "Save copy"),
            FileAction::Restore => ("Restore backup", Icon::ArchiveRestore, "Restore"),
            FileAction::Open => ("Import workspace", Icon::FolderOpen, "Import copy"),
        };
        let mut open = true;
        let mut decision = Decision::Wait;
        let modal = workspace_modal(ctx, caption).show(ctx, |ui| {
            workspace_header(
                ui,
                caption,
                theme::icon(ui, icon, 18.0).tint(theme::palette().accent),
                &mut open,
            );
            let row_height = ui.spacing().interact_size.y;
            let footer = row_height + 2. * ui.spacing().item_spacing.y + 6.;
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .min_scrolled_height(0.)
                .max_height((ui.available_height() - footer).max(54.))
                .show(ui, |ui| {
                    if self.needs_source() {
                        let (label, title) = if self.action == FileAction::Open {
                            ("Workspace file", "Choose a workspace")
                        } else {
                            ("Backup file", "Choose a backup")
                        };
                        if self.file_button(ui, Field::Source, label) {
                            decision = Decision::Browse(Field::Source, title);
                        }
                    }
                    if self.needs_source() {
                        settings::hint(
                            ui,
                            "Parchment will open a new local copy. The original stays unchanged.",
                        );
                    } else {
                        #[cfg(target_os = "android")]
                        ui.label("Save a separate copy of this workspace.");
                        #[cfg(not(target_os = "android"))]
                        if self.file_button(ui, Field::Destination, "Destination") {
                            decision = Decision::Browse(Field::Destination, caption);
                        }
                    }
                    if let Some(error) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                });
            ui.add_space(6.0);
            // Limit vertical centering to one row so the modal hugs its fields.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), row_height),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let submit = ui
                        .add_enabled_ui(self.can_confirm(), |ui| dialog::primary(ui, action))
                        .inner;
                    if picked && self.can_confirm() {
                        submit.request_focus();
                    }
                    if ui.button("Cancel").clicked() {
                        open = false;
                    }
                    submit.clicked()
                },
            )
            .inner
        });
        if !open || modal.should_close() {
            Decision::Cancel
        } else if modal.inner && self.can_confirm() {
            Decision::Confirm
        } else {
            decision
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, RawInput, Rect, pos2, vec2};

    #[test]
    fn private_backup_includes_live_edits_and_import_does_not_replace_the_open_workspace()
    -> Result<()> {
        let private = tempfile::tempdir()?;
        let cache = tempfile::tempdir()?;
        let active = private.path().join("workspace.sqlite3");
        let backup = cache.path().join("workspace.sqlite3");
        let (mut store, before, _) = Store::open(&active)?;
        let mut saved = before.clone();
        let id = saved.add_page("Packed", None);
        store.save(&before, &saved, Some(id))?;
        Store::restore_with_key(&active, &backup, None)?;
        let mut edited = saved.clone();
        edited.pages.get_mut(&id).unwrap().title = "Unpacked".into();
        store.save(&saved, &edited, Some(id))?;
        let copy = workspace_catalog::new_path(&active);
        Store::restore_with_key(&backup, &copy, None)?;
        assert!(Store::restore_with_key(&backup, &copy, None).is_err());
        drop(cache);
        assert_eq!(Store::open(&copy)?.1, saved);
        assert_eq!(Store::open(&active)?.1, edited);
        Ok(())
    }

    fn render(
        ctx: &egui::Context,
        dialog: &mut FileDialog,
        screen: Rect,
        events: Vec<Event>,
    ) -> Decision {
        let mut decision = Decision::Wait;
        ctx.run_ui(
            RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| decision = dialog.show(ui.ctx()),
        )
        .drop_without_applying_deltas();
        decision
    }

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn open_modal_centers_on_resize_and_enter_activates_the_file_chooser() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut dialog = FileDialog::new(FileAction::Open, Path::new("notes.sqlite3"));
        let mut screen = Rect::NOTHING;
        for size in [
            vec2(1440., 900.),
            vec2(520., 420.),
            vec2(320., 568.),
            vec2(640., 320.),
        ] {
            screen = Rect::from_min_size(pos2(0., 0.), size);
            for _ in 0..3 {
                assert_eq!(render(&ctx, &mut dialog, screen, vec![]), Decision::Wait);
            }
            let area = ctx
                .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
                .unwrap();
            assert!(screen.contains_rect(area));
            assert!(area.center().distance(screen.center()) <= 1.);
        }
        assert!(!dialog.can_confirm());
        assert!(matches!(
            render(&ctx, &mut dialog, screen, vec![key(Key::Enter)]),
            Decision::Browse(Field::Source, _)
        ));
        assert_eq!(
            render(&ctx, &mut dialog, screen, vec![key(Key::Escape)]),
            Decision::Cancel
        );
    }

    #[test]
    fn workspace_file_dialogs_fit_their_fields_on_tall_and_compact_screens() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        for action in [
            FileAction::Open,
            FileAction::Backup,
            FileAction::SaveCopy,
            FileAction::Restore,
        ] {
            let mut dialog = FileDialog::new(action, Path::new("notes.sqlite3"));
            let settle = |dialog: &mut FileDialog, size| {
                let screen = Rect::from_min_size(pos2(0., 0.), size);
                for _ in 0..3 {
                    assert_eq!(render(&ctx, dialog, screen, vec![]), Decision::Wait);
                }
                let area = ctx
                    .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
                    .unwrap();
                assert!(screen.contains_rect(area), "{area:?} on {size:?}");
                assert!(area.center().distance(screen.center()) <= 1.);
                area.height()
            };
            let tall = vec2(1129., 1388.);
            let height = settle(&mut dialog, tall);
            let maximum = match action {
                FileAction::Open => 245.,
                FileAction::Backup | FileAction::SaveCopy => 270.,
                FileAction::Restore => 345.,
            };
            assert!(height < maximum, "file dialog grew to {height} points");
            assert_eq!(settle(&mut dialog, vec2(1129., 700.)), height);

            let path = PathBuf::from(format!(
                "{}/{}.sqlite3",
                "long-folder/".repeat(30),
                "note".repeat(40)
            ));
            if dialog.needs_source() {
                dialog.source = Some(path);
            } else {
                dialog.destination = path;
            }
            dialog.error = Some("Choose another workspace file.".into());
            let with_error = settle(&mut dialog, tall);
            assert!(with_error > height && with_error < height + 80.);
            dialog.error = Some("Error opening file. ".repeat(60));
            settle(&mut dialog, vec2(320., 300.));
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn picker_results_stay_in_their_field_and_cancelling_preserves_the_current_selection() {
        let mut dialog = FileDialog::new(FileAction::Restore, Path::new("notes.sqlite3"));
        let backup = PathBuf::from("My notes.sqlite3");
        let destination = PathBuf::from("Restored notes.sqlite3");
        for (field, result) in [
            (Field::Source, Some(backup.clone())),
            (Field::Destination, Some(destination.clone())),
            (Field::Source, None),
            (Field::Destination, None),
        ] {
            let (send, receive) = mpsc::channel();
            dialog.pending = Some((field, receive));
            assert!(!dialog.can_confirm());
            assert!(!dialog.poll());
            let picked = result.is_some();
            send.send(Ok(result)).unwrap();
            assert_eq!(dialog.poll(), picked);
            assert!(dialog.can_confirm());
        }
        assert_eq!(dialog.source, Some(backup));
        assert_eq!(dialog.destination, destination);
        assert!(dialog.error.is_none());
    }
}
