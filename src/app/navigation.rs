use super::*;
use egui::{Event, PointerButton, Popup, Response};

const HISTORY_DELAY: f64 = 0.4;

impl tabs::Tab {
    fn destinations(&self, forward: bool) -> &[Route] {
        if forward { &self.forward } else { &self.back }
    }
}

impl Notebook {
    pub(super) fn next_destination(&self, forward: bool) -> Option<usize> {
        self.tabs
            .current()
            .destinations(forward)
            .iter()
            .rposition(|&route| self.visible_route(route))
    }

    pub(super) fn back_or_forward(&mut self, forward: bool) {
        if let Some(index) = self.next_destination(forward) {
            self.jump_history(forward, index);
        }
    }

    // Transfer each intervening entry to the opposite stack. Index by
    // position so revisiting the same page twice keeps both visits.
    fn jump_history(&mut self, forward: bool, index: usize) {
        let tab = self.tabs.current_mut();
        let (from, to) = if forward {
            (&mut tab.forward, &mut tab.back)
        } else {
            (&mut tab.back, &mut tab.forward)
        };
        let mut target = tab.route;
        while from.len() > index {
            let entry = from.pop().unwrap();
            if entry.valid_or_empty(&self.workspace) == entry {
                to.push(target);
                target = entry;
            }
        }
        self.set_route(target);
    }

    pub(super) fn navigation_shortcuts(&mut self, ctx: &egui::Context) {
        if self.mobile_sheet.is_some() {
            let back = ctx.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::BrowserBack)
                    || i.pointer.button_pressed(PointerButton::Extra1)
            });
            if back {
                if egui::Popup::is_any_open(ctx) {
                    egui::Popup::close_all(ctx);
                } else {
                    self.mobile_sheet = None;
                }
                ctx.request_repaint();
            }
            return;
        }
        if self.organizer_open()
            || self.workspace_dialog.is_some()
            || self.library_dialog.is_some()
            || self.search.is_some()
            || self.replace.is_some()
            || self.palette.is_some()
            || self.page_history.is_some()
            || self.embed_page.is_some()
            || self.move_page.is_some()
            || self.move_block.is_some()
            || ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return;
        }
        let directions = ctx.input_mut(|input| {
            let mut directions = Vec::new();
            input.events.retain(|event| {
                let forward = match event {
                    Event::PointerButton {
                        button: PointerButton::Extra1,
                        pressed: true,
                        ..
                    }
                    | Event::Key {
                        key: Key::BrowserBack,
                        pressed: true,
                        ..
                    } => false,
                    Event::PointerButton {
                        button: PointerButton::Extra2,
                        pressed: true,
                        ..
                    }
                    | Event::Key {
                        key: Key::BrowserForward,
                        pressed: true,
                        ..
                    } => true,
                    _ => return true,
                };
                directions.push(forward);
                false
            });
            directions
        });
        for forward in directions {
            Popup::close_all(ctx);
            self.back_or_forward(forward);
            ctx.request_repaint();
        }
    }

    pub(super) fn forward_in_title_menu(&self) -> bool {
        matches!(self.route(), Route::Page(_) | Route::Collection(_))
            && self.next_destination(false).is_some()
            && self.next_destination(true).is_some()
    }

    pub(super) fn navigation_buttons(&mut self, ui: &mut Ui) {
        if theme::android(ui.ctx()) {
            return;
        }
        let phone = theme::phone(ui.ctx());
        let combined = phone && self.forward_in_title_menu();
        // A Back tap changes both history stacks. Decide which arrows fit
        // before handling either tap so the title doesn't jump for one frame.
        for (forward, icon, title, available) in [
            (
                false,
                Icon::ArrowLeft,
                "Back",
                self.next_destination(false).is_some(),
            ),
            (
                true,
                Icon::ArrowRight,
                "Forward",
                self.next_destination(true).is_some(),
            ),
        ] {
            if (forward && combined) || (!available && phone) {
                continue;
            }
            let button = ui
                .add_enabled(available, chrome_button(ui, icon))
                .accessible_name(title);
            if !available {
                continue;
            }
            if button.clicked() {
                self.back_or_forward(forward);
                continue;
            }
            let id = Popup::default_response_id(&button);
            if held_secondary(&button) || button.long_touched() {
                Popup::open_id(ui.ctx(), id);
            }
            let mut jump = None;
            Popup::menu(&button)
                .open_memory(None)
                .style(menu::style)
                .gap(4.0)
                .show(|ui| {
                    ui.set_width(272.0);
                    ui.add_space(2.0);
                    egui::ScrollArea::vertical()
                        .max_height((ui.ctx().content_rect().height() - 124.0).clamp(72.0, 388.0))
                        .show(ui, |ui| {
                            for direction in [Some(forward), combined.then_some(true)]
                                .into_iter()
                                .flatten()
                            {
                                let label = if direction {
                                    "Forward history"
                                } else {
                                    "Back history"
                                };
                                ui.label(
                                    RichText::new(label).size(13.).color(theme::palette().muted),
                                );
                                ui.separator();
                                let history = self.tabs.current().destinations(direction);
                                for (index, &route) in history.iter().enumerate().rev() {
                                    if !self.visible_route(route) {
                                        continue;
                                    }
                                    let (name, key, fallback) =
                                        tab_ui::label(route, &self.workspace);
                                    let image = page_icons::image(
                                        ui,
                                        key,
                                        fallback,
                                        16.0,
                                        theme::palette().muted,
                                    );
                                    if dialog::image_row(ui, image, &name, false).clicked() {
                                        jump = Some((direction, index));
                                        ui.close();
                                    }
                                }
                            }
                        });
                });
            if let Some((forward, index)) = jump {
                self.jump_history(forward, index);
            } else if !Popup::is_id_open(ui.ctx(), id) {
                button.on_hover_text(format!("{title} · Hold right-click for history"));
            }
        }
    }
}

fn held_secondary(button: &Response) -> bool {
    let ctx = &button.ctx;
    let Some(started) = ctx.input(|i| {
        let pointer = &i.pointer;
        (pointer.secondary_down()
            && button.contains_pointer()
            && pointer
                .press_origin()
                .is_some_and(|pos| button.rect.contains(pos)))
        .then(|| pointer.press_start_time())
        .flatten()
    }) else {
        return false;
    };
    let elapsed = ctx.input(|i| i.time) - started;
    if elapsed < HISTORY_DELAY {
        ctx.request_repaint_after(Duration::from_secs_f64(HISTORY_DELAY - elapsed));
        return false;
    }
    let id = button.id.with("history-press");
    ctx.data_mut(|d| {
        if d.get_temp::<f64>(id) == Some(started) {
            return false;
        }
        d.insert_temp(id, started);
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_jumps_preserve_repeated_visits_and_the_remaining_forward_stack() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("history.sqlite3"), None, false)?;
        let home = app.route();
        let recipes = Route::Page(app.workspace.add_page("Recipes", None));
        let ideas = Route::Page(app.workspace.add_page("Ideas", None));
        for route in [recipes, home, ideas, Route::Trash] {
            app.navigate(route);
        }

        app.jump_history(false, 0);
        assert_eq!(app.route(), home);
        assert!(app.tabs.current().back.is_empty());
        assert_eq!(
            app.tabs.current().forward,
            [Route::Trash, ideas, home, recipes]
        );

        app.jump_history(true, 1);
        assert_eq!(app.route(), ideas);
        assert_eq!(app.tabs.current().back, [home, recipes, home]);
        assert_eq!(app.tabs.current().forward, [Route::Trash]);
        Ok(())
    }

    #[test]
    fn history_skips_hidden_and_deleted_pages_in_both_directions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("history.sqlite3"), None, false)?;
        let home = app.route();
        let parent = app.workspace.add_page("Parent", None);
        let child = app.workspace.add_page("Child", Some(parent));
        let deleted = app.workspace.add_page("Deleted", None);
        for route in [
            Route::Page(child),
            Route::Trash,
            Route::Page(deleted),
            Route::Empty,
        ] {
            app.navigate(route);
        }
        app.jump_history(false, 2);
        app.workspace.pages.get_mut(&parent).unwrap().trashed = true;
        app.workspace.pages.remove(&deleted);

        app.back_or_forward(false);
        assert_eq!(app.route(), home);
        app.back_or_forward(true);
        assert_eq!(app.route(), Route::Trash);
        app.back_or_forward(true);
        assert_eq!(app.route(), Route::Empty);
        assert_eq!(app.tabs.current().back, [home, Route::Trash]);
        assert!(app.tabs.current().forward.is_empty());
        Ok(())
    }

    #[test]
    fn settings_blocks_mouse_back_and_forward() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("history.sqlite3"), None, false)?;
        let home = app.route();
        app.navigate(Route::Trash);
        app.navigate(Route::Empty);
        app.back_or_forward(false);

        let ctx = egui::Context::default();
        let click = |app: &mut Notebook, button| {
            let events = [true, false]
                .into_iter()
                .map(|pressed| Event::PointerButton {
                    pos: egui::pos2(32.0, 32.0),
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                })
                .collect();
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.navigation_shortcuts(ui.ctx());
                },
            )
            .drop_without_applying_deltas();
        };
        app.workspace_dialog = Some(WorkspaceDialog::Settings);
        for button in [PointerButton::Extra1, PointerButton::Extra2] {
            click(&mut app, button);
            assert_eq!(app.route(), Route::Trash);
        }
        app.workspace_dialog = None;
        click(&mut app, PointerButton::Extra1);
        assert_eq!(app.route(), home);
        click(&mut app, PointerButton::Extra2);
        assert_eq!(app.route(), Route::Trash);
        Ok(())
    }
}
