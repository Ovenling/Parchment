//! Global shortcuts and the palette use the same action handlers. Editor
//! shortcuts stay with the focused body, so a grid can still handle Ctrl+D.
use super::*;
use tab_ui::Command;
use tabs::Arrangement;

impl Notebook {
    pub(super) fn take_shortcut(&self, ctx: &egui::Context, local_undo: bool) -> Option<Action> {
        if self.organizer_open()
            || self.workspace_dialog.is_some()
            || self.library_dialog.is_some()
            || self.palette.is_some()
            || self.page_history.is_some()
            || self.search.is_some()
            || self.replace.is_some()
            || self.embed_page.is_some()
            || self.move_page.is_some()
            || self.move_block.is_some()
            || ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return None;
        }
        ctx.input_mut(|input| {
            let mut request = None;
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } = event
                else {
                    return true;
                };
                let Some(action) = self.preferences.bindings.action(*key, *modifiers) else {
                    return true;
                };
                if action.editor() || local_undo && matches!(action, Action::Undo | Action::Redo) {
                    return true;
                }
                if !repeat
                    || matches!(
                        action,
                        Action::ZoomIn
                            | Action::ZoomOut
                            | Action::NextTab
                            | Action::PreviousTab
                            | Action::Undo
                            | Action::Redo
                    )
                {
                    request.get_or_insert(action);
                }
                false
            });
            request
        })
    }

    pub(super) fn open_palette(&mut self, ctx: &egui::Context) {
        egui::Popup::close_all(ctx);
        if theme::android(ctx) {
            self.start_search(ctx);
            return;
        }
        self.palette = Some(palette::Palette::open(ctx));
    }

    fn active_page(&self) -> Option<Id> {
        match self.route() {
            Route::Page(id) | Route::Record { page: id, .. }
                if self.workspace.pages.contains_key(&id) =>
            {
                Some(id)
            }
            _ => None,
        }
    }

    fn favorite_target(&self) -> Option<Id> {
        self.active_page().or_else(|| self.route().collection())
    }

    pub(super) fn available(&self, action: Action) -> bool {
        use Action::*;
        let page = self.active_page();
        let writable = page.is_some_and(|id| !self.workspace.pages[&id].locked);
        match action {
            AiChat => self.ai_available(),
            Back | Forward => self.next_destination(action == Forward).is_some(),
            PreviousTab | NextTab | CloseOthers => self.tabs.items.len() > 1,
            DuplicateTab | Beside => self.route() != Route::Empty,
            Undo => !self.undo.is_empty(),
            Redo => !self.redo.is_empty(),
            FullPage => matches!(self.route(), Route::Record { .. }),
            Favorite => self.favorite_target().is_some(),
            Find | Lock | DuplicatePage | PageHistory => page.is_some(),
            LockWorkspace => self.store.credentials().is_some(),
            ImportMarkdown | ImportCsv => self.documents.is_none(),
            ExportMarkdown => self.documents.is_none() && page.is_some(),
            ExportPdf | Print => {
                self.documents.is_none() && (page.is_some() || self.route().collection().is_some())
            }
            ExportDatabase | ExportView => {
                self.documents.is_none() && self.route().collection().is_some()
            }
            Replace | Subpage => writable,
            Width => {
                writable
                    && matches!(self.route(), Route::Page(id) if self.workspace.pages[&id].mind_map.is_none())
            }
            MovePage => page.is_some_and(|id| self.workspace.can_detach(id)),
            _ if action.editor() => writable,
            _ => true,
        }
    }

    fn command_label(&self, ctx: &egui::Context, action: Action) -> &'static str {
        match action {
            #[cfg(target_os = "android")]
            Action::ExportPdf if matches!(self.route(), Route::Collection(_)) => {
                "Export current view as PDF (text only)…"
            }
            #[cfg(target_os = "android")]
            Action::Print if matches!(self.route(), Route::Collection(_)) => {
                "Print current view (text only)…"
            }
            #[cfg(target_os = "android")]
            Action::ExportPdf => "Export PDF (text only)…",
            #[cfg(target_os = "android")]
            Action::Print => "Print (text only)…",
            #[cfg(not(target_os = "android"))]
            Action::ExportPdf if matches!(self.route(), Route::Collection(_)) => {
                "Export current view as PDF…"
            }
            #[cfg(not(target_os = "android"))]
            Action::Print if matches!(self.route(), Route::Collection(_)) => "Print current view…",
            Action::Sidebar if self.sidebar_shown(ctx) => "Hide sidebar",
            Action::Sidebar => "Show sidebar",
            Action::Favorite
                if self
                    .favorite_target()
                    .is_some_and(|id| self.workspace.library.favorites.contains(&id)) =>
            {
                "Remove from favorites"
            }
            Action::Favorite => "Add to favorites",
            Action::Lock
                if self
                    .active_page()
                    .is_some_and(|id| self.workspace.pages[&id].locked) =>
            {
                "Unlock page"
            }
            Action::Lock => "Lock page",
            Action::Width
                if self
                    .active_page()
                    .is_some_and(|id| self.workspace.pages[&id].wide) =>
            {
                "Use writing width"
            }
            Action::Width => "Use full width",
            _ => action.label(),
        }
    }

    pub(super) fn palette_actions(
        &mut self,
        ctx: &egui::Context,
        focus: Option<egui::Id>,
    ) -> Vec<palette::Item> {
        let selected = focus
            .and_then(|id| self.tabs.current_mut().editor.focused_body(id)?.selection())
            .and_then(|selection| {
                self.workspace
                    .pages
                    .get(&self.active_page()?)?
                    .find_block(|b| b.id == selection.focus.block)
                    .map(|b| b.kind)
            });
        Action::ALL
            .iter()
            .copied()
            .filter(|&a| a != Action::Palette && self.available(a))
            .filter(|a| {
                !a.editor()
                    || selected.is_some_and(|kind| {
                        matches!(a, Action::Duplicate | Action::MoveBlock)
                            || !matches!(kind, BlockKind::Code { .. } | BlockKind::Bookmark)
                    })
            })
            .map(|a| {
                (
                    a,
                    self.command_label(ctx, a).to_owned(),
                    self.preferences.bindings.label(a),
                )
            })
            .collect()
    }

    pub(super) fn command_palette(&mut self, ctx: &egui::Context) {
        let Some(mut palette) = self.palette.take() else {
            return;
        };
        let focus = palette.previous_focus;
        let actions = self.palette_actions(ctx, focus);
        let (keep, chosen) = palette.show(ctx, &actions);
        if keep {
            self.palette = Some(palette);
        }
        if let Some(action) = chosen {
            self.queued_command = Some((action, focus));
            ctx.request_repaint();
        }
    }

    pub(super) fn new_database(&mut self) {
        let db = Collection::new("Untitled database");
        let id = db.id;
        self.workspace.collections.insert(id, db);
        self.navigate(Route::Collection(id));
    }

    pub(super) fn duplicate_block(&mut self, id: Id, block: Id) {
        if let Some(page) = self.workspace.pages.get_mut(&id) {
            match crate::editor::duplicate_block(page, block) {
                Ok(copy) => self.tabs.current_mut().reveal_block(page, copy),
                Err(e) => {
                    self.status = Some(Notice::error("Couldn’t duplicate block", e.to_string()))
                }
            }
        }
    }

    pub(super) fn execute(&mut self, ctx: &egui::Context, action: Action, focus: Option<egui::Id>) {
        use Action::*;
        if !self.available(action) {
            return;
        }
        let active = self.tabs.active;
        let tab = match action {
            NewTab => Some(Command::New),
            CloseTab => Some(Command::Close(active)),
            NextTab | PreviousTab => Some(Command::Cycle(action == PreviousTab)),
            DuplicateTab => Some(Command::Duplicate(active)),
            Beside => Some(Command::Beside(active)),
            CloseOthers => Some(Command::CloseOthers(active)),
            Single => Some(Command::Arrange(Arrangement::Single)),
            Columns => Some(Command::Arrange(Arrangement::Columns)),
            Rows => Some(Command::Arrange(Arrangement::Rows)),
            Left => Some(Command::Arrange(Arrangement::Left)),
            Right => Some(Command::Arrange(Arrangement::Right)),
            Grid => Some(Command::Arrange(Arrangement::Grid)),
            _ => None,
        };
        if let Some(command) = tab {
            if !egui::Popup::is_any_open(ctx) {
                self.tabs.current_mut().keyboard_focus =
                    focus.or_else(|| ctx.memory(|m| m.focused()));
            }
            self.run_tab_command(ctx, command);
            return;
        }
        egui::Popup::close_all(ctx);
        match action {
            Palette => self.open_palette(ctx),
            AiChat => self.open_ai(ctx),
            Search => self.start_search(ctx),
            WorkspaceReplace => self.open_replace(ctx, String::new()),
            Capture => self.open_capture(false),
            Today => self.open_today(),
            Journal => self.journal = Some(journal::Journal::default()),
            Tasks => {
                self.tasks = Some(tasks::Dashboard::default());
                ctx.memory_mut(|m| {
                    m.request_focus(egui::Id::unique("tasks-dashboard").with("query"))
                });
            }
            Settings => self.show_settings(SettingsTab::Workspace),
            LockWorkspace => self.protection.request_lock(ctx),
            Appearance => self.show_settings(SettingsTab::Appearance),
            #[cfg(any(target_os = "linux", windows))]
            ThemeSettings => self.show_settings(SettingsTab::Theme),
            Shortcuts => self.show_settings(SettingsTab::Shortcuts),
            ZoomIn => self.preferences.appearance.zoom_in(),
            ZoomOut => self.preferences.appearance.zoom_out(),
            ResetZoom => self.preferences.appearance.reset_zoom(),
            NewPage => self.add_page(None),
            NewMindMap => self.add_mind_map(None),
            NewDatabase => self.new_database(),
            ImportMarkdown => self.request_document(Job::ImportMarkdown),
            ImportCsv => self.request_document(Job::ImportCsv),
            ExportPdf | Print => {
                if let Some(page) = self.active_page() {
                    let target = documents::Printable::Page(page);
                    self.request_document(if action == Print {
                        Job::Print(target)
                    } else {
                        Job::Pdf(target)
                    });
                } else if let Some(db) = self.route().collection() {
                    self.view_document(db, action == Print);
                }
            }
            ExportDatabase | ExportView => {
                if let Some(db) = self.route().collection() {
                    self.request_csv(db, action == ExportView);
                }
            }
            Open => self.start_file_dialog(FileAction::Open),
            Backup => self.start_file_dialog(FileAction::Backup),
            Restore => self.start_file_dialog(FileAction::Restore),
            Templates => self.open_templates(None),
            Trash => self.navigate(Route::Trash),
            Sidebar if theme::phone(ctx) => {
                self.mobile_sheet = (!self.sidebar_shown(ctx)).then_some(mobile::Sheet::Pages);
            }
            Sidebar => self.sidebar_visible = Some(!self.sidebar_shown(ctx)),
            Back | Forward => self.back_or_forward(action == Forward),
            Favorite => {
                if let Some(id) = self.favorite_target() {
                    self.toggle_favorite(id);
                }
            }
            Undo | Redo => self.history(action == Redo),
            _ => {
                let Some(id) = self.active_page() else {
                    return;
                };
                match action {
                    PageHistory => self.open_history(id),
                    ExportMarkdown => self.request_document(Job::Markdown(id)),
                    Find | Replace => self.tabs.current_mut().editor.open_find(action == Replace),
                    Lock => {
                        let page = self.workspace.pages.get_mut(&id).unwrap();
                        page.locked = !page.locked;
                    }
                    Width => {
                        let page = self.workspace.pages.get_mut(&id).unwrap();
                        page.wide = !page.wide;
                    }
                    FullPage => self.navigate(Route::Page(id)),
                    Subpage => self.add_page(Some(id)),
                    MovePage => self.move_page = Some(page_move::MovePage::open(ctx, id)),
                    DuplicatePage => {
                        let result = self.workspace.duplicate(id, true);
                        self.open_created(result);
                    }
                    _ if action.editor() => {
                        let Some(body) =
                            focus.and_then(|f| self.tabs.current_mut().editor.focused_body(f))
                        else {
                            return;
                        };
                        let page = self.workspace.pages.get_mut(&id).unwrap();
                        let event = if let Some(node) = body
                            .selection()
                            .and_then(|s| crate::editor::map_node::owner(page, s.focus.block))
                        {
                            let mut doc = crate::editor::map_node::draft(page, node);
                            let event = body.apply_command(&mut doc, action);
                            crate::editor::map_node::apply(page, node, doc);
                            event
                        } else {
                            body.apply_command(page, action)
                        };
                        match event {
                            Some(EditorAction::Duplicate(block)) => self.duplicate_block(id, block),
                            Some(EditorAction::MoveTo(block)) => {
                                self.move_block = Some(block_move::MoveBlock::new(id, block))
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::Chord;
    use egui::{Event, RawInput, Rect, pos2, vec2};

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            modifiers,
            pressed: true,
            repeat: false,
        }
    }

    fn frame(app: &mut Notebook, ctx: &egui::Context, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1000., 720.))),
            events,
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        ctx.run_ui(input, |ui| app.ui(ui, &mut frame))
            .drop_without_applying_deltas();
    }

    #[test]
    fn palette_keeps_first_character_and_duplicates_the_focused_block_in_one_undo() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        app.preferences.apply(&ctx);
        let id = app.active_page().unwrap();
        app.tabs
            .current_mut()
            .editor
            .focus_block(app.workspace.pages[&id].blocks[0].id);
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![Event::Text("Keep me".into())]);
        frame(
            &mut app,
            &ctx,
            vec![
                press(Key::P, Modifiers::COMMAND | Modifiers::SHIFT),
                Event::Text("duplicate block".into()),
            ],
        );
        assert!(app.palette.is_some());
        assert_eq!(app.workspace.pages[&id].blocks[0].text.plain(), "Keep me");
        frame(&mut app, &ctx, vec![press(Key::Enter, Modifiers::NONE)]);
        frame(&mut app, &ctx, vec![]);
        assert!(app.palette.is_none());
        let blocks = &app.workspace.pages[&id].blocks;
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, blocks[1].text);
        assert_ne!(blocks[0].id, blocks[1].id);
        frame(&mut app, &ctx, vec![press(Key::Z, Modifiers::COMMAND)]);
        assert_eq!(app.workspace.pages[&id].blocks.len(), 1);
        assert_eq!(app.workspace.pages[&id].blocks[0].text.plain(), "Keep me");
        Ok(())
    }

    #[test]
    fn remapped_editor_and_global_keys_respect_focus_and_modal_boundaries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("notes.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let id = app.active_page().unwrap();
        app.preferences
            .bindings
            .set(
                Action::Underline,
                Some(Chord::new(Key::F6, Modifiers::NONE)),
            )
            .unwrap();
        app.preferences
            .bindings
            .set(
                Action::NewPage,
                Some(Chord::new(Key::J, Modifiers::COMMAND)),
            )
            .unwrap();
        app.preferences.apply(&ctx);
        app.tabs
            .current_mut()
            .editor
            .focus_block(app.workspace.pages[&id].blocks[0].id);
        frame(&mut app, &ctx, vec![]);
        frame(
            &mut app,
            &ctx,
            vec![press(Key::U, Modifiers::COMMAND), Event::Text("a".into())],
        );
        frame(
            &mut app,
            &ctx,
            vec![press(Key::F6, Modifiers::NONE), Event::Text("b".into())],
        );
        let text = &app.workspace.pages[&id].blocks[0].text;
        assert_eq!(text.plain(), "ab");
        assert!(!text.marks_at(1).underline);
        assert!(text.marks_at(2).underline);
        frame(&mut app, &ctx, vec![press(Key::N, Modifiers::COMMAND)]);
        assert_eq!(app.workspace.pages.len(), 1);
        frame(&mut app, &ctx, vec![press(Key::J, Modifiers::COMMAND)]);
        assert_eq!(app.workspace.pages.len(), 2);
        frame(&mut app, &ctx, vec![press(Key::Comma, Modifiers::COMMAND)]);
        assert!(matches!(
            app.workspace_dialog,
            Some(WorkspaceDialog::Settings)
        ));
        frame(&mut app, &ctx, vec![press(Key::J, Modifiers::COMMAND)]);
        assert_eq!(app.workspace.pages.len(), 2);
        app.settings_tab = SettingsTab::Shortcuts;
        frame(&mut app, &ctx, vec![]);
        app.settings_tab = SettingsTab::Appearance;
        frame(&mut app, &ctx, vec![]);
        Ok(())
    }
}
