//! Commands shared by page, database, record and sidebar menus.
use super::*;
use egui::{Color32, Label, ScrollArea, vec2};

mod templates;

pub(super) enum LibraryDialog {
    Templates {
        parent: Option<Id>,
        query: String,
        focus: bool,
    },
    Name {
        action: NameAction,
        name: String,
        focus: bool,
        records: bool,
    },
    RemoveTemplate(Id),
    Purge(Option<Id>),
}

pub(super) enum NameAction {
    Save(Id),
    SaveHere(Id),
    Rename(Id),
}

impl LibraryDialog {
    pub fn is_template(&self) -> bool {
        !matches!(self, Self::Purge(_))
    }
}

fn heading(ui: &mut Ui, title: &str, icon: Icon, open: &mut bool) {
    ui.set_width(dialog::available(ui.ctx()).x.clamp(190.0, 452.0));
    dialog::form_style(ui);
    #[cfg(any(target_os = "linux", windows))]
    if !theme::touch(ui.ctx()) {
        ui.horizontal(|ui| {
            ovenling_ui::dialog_heading(ui, title, "");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if dialog::touch_icon_button(ui, Icon::X, "Close", true).clicked() {
                    *open = false;
                }
            });
        });
        ui.separator();
        return;
    }
    dialog::heading(
        ui,
        title,
        theme::icon(ui, icon, 18.0).tint(theme::palette().accent),
        open,
    );
    ui.separator();
    ui.add_space(3.);
}

fn confirm(ui: &mut Ui, label: &str, enabled: bool, danger: bool, open: &mut bool) -> bool {
    ui.add_space(6.);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 34.),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.spacing_mut().interact_size.y = 34.;
            let (color, text) = if danger {
                (Color32::from_rgb(172, 54, 59), Color32::WHITE)
            } else {
                (theme::palette().primary, theme::palette().on_primary)
            };
            let confirmed = ui
                .add_enabled(
                    enabled,
                    Button::new(RichText::new(label).color(text))
                        .fill(color)
                        .min_size(vec2(84.0, 34.0)),
                )
                .clicked();
            if ui.button("Cancel").clicked() {
                *open = false;
            }
            confirmed
        },
    )
    .inner
}

impl Notebook {
    pub(super) fn toggle_favorite(&mut self, id: Id) {
        let items = &mut self.workspace.library.favorites;
        if !items.remove(&id) {
            items.insert(id);
        }
    }

    pub(super) fn favorite_button(&mut self, ui: &mut Ui, id: Id) {
        let favorite = self.workspace.library.favorites.contains(&id);
        let label = if favorite {
            "Remove from favorites"
        } else {
            "Add to favorites"
        };
        let color = if favorite {
            theme::palette().warning
        } else {
            theme::palette().muted
        };
        if ui
            .add(
                Button::image(theme::icon(ui, Icon::Star, 17.0).tint(color))
                    .frame_when_inactive(false)
                    .min_size(egui::Vec2::splat(if theme::touch(ui.ctx()) {
                        44.
                    } else {
                        28.
                    })),
            )
            .on_hover_text(label)
            .accessible_name(label)
            .clicked()
        {
            self.toggle_favorite(id);
        }
    }

    pub(super) fn favorites(&mut self, ui: &mut Ui) {
        let mut ids: Vec<_> = self
            .workspace
            .library
            .favorites
            .iter()
            .copied()
            .filter(|id| !self.workspace.is_hidden(*id))
            .collect();
        if ids.is_empty() {
            return;
        }
        ids.sort_by_cached_key(|&id| self.workspace.item_name(id).to_lowercase());
        ui.horizontal(|ui| {
            ui.add_space(7.0);
            ui.label(
                RichText::new("Favorites")
                    .font(bold(13.))
                    .color(theme::palette().muted),
            );
        });
        sidebar::visible_rows(ui, ids.len(), |ui, range, _| {
            for &id in &ids[range] {
                let route = if self.workspace.collections.contains_key(&id) {
                    Route::Collection(id)
                } else {
                    Route::Page(id)
                };
                let selected = match (route, self.route()) {
                    (Route::Page(item), Route::Record { page, .. }) => page == item,
                    _ => self.route() == route,
                };
                let name = self.workspace.item_name(id).to_owned();
                ui.push_id(("favorite", id), |ui| {
                    let icon = self.item_icon(
                        ui,
                        id,
                        if selected {
                            theme::palette().accent
                        } else {
                            theme::palette().muted
                        },
                    );
                    let row = ui
                        .add(nav_button(ui, &name, icon, selected, None))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if let Route::Page(page) = route {
                        crate::editor::block_drag::page_target(ui, &row, &self.workspace, page);
                    }
                    if menu::new_tab_click(&row) {
                        self.queue_page_open(route, menu::PageOpen::NewTab, None);
                    } else if row.clicked() {
                        self.navigate(route);
                    }
                    menu::context(&row).show(|ui| {
                        menu::bounded(ui, |ui| {
                            if let Some(destination) = menu::page_actions(ui) {
                                self.queue_page_open(route, destination, None);
                            }
                            ui.separator();
                            if matches!(route, Route::Page(_)) {
                                self.page_menu(ui, id, None);
                            } else {
                                self.collection_options(ui, id);
                            }
                        })
                    });
                });
            }
        });
        ui.add_space(sidebar::section_space(ui) - 6.);
    }

    fn item_icon(&self, ui: &Ui, id: Id, color: Color32) -> egui::Image<'static> {
        let (key, fallback) = if let Some(db) = self.workspace.collections.get(&id) {
            (db.icon.as_deref(), Icon::Table)
        } else {
            (self.workspace.pages[&id].icon.as_deref(), Icon::FileText)
        };
        page_icons::image(ui, key, fallback, 17.0, color)
    }

    pub(super) fn favorite_action(&mut self, ui: &mut Ui, id: Id) {
        let (icon, label) = if self.workspace.library.favorites.contains(&id) {
            (Icon::StarOff, "Remove from favorites")
        } else {
            (Icon::Star, "Add to favorites")
        };
        if menu::action(ui, icon, label).clicked() {
            self.toggle_favorite(id);
            ui.close();
        }
    }

    pub(super) fn manage_item(&mut self, ui: &mut Ui, id: Id) {
        ui.separator();
        if !theme::phone(ui.ctx()) {
            self.favorite_action(ui, id);
        }
        let database = self.workspace.collections.contains_key(&id);
        let mut copy = None;
        if database {
            menu::submenu(ui, Icon::CopyPlus, "Duplicate", |ui| {
                for (label, records) in [("With records", true), ("Structure only", false)] {
                    if menu::action(ui, Icon::Table, label).clicked() {
                        copy = Some(records);
                        ui.close();
                    }
                }
            });
        } else if menu::action(ui, Icon::CopyPlus, "Duplicate").clicked() {
            copy = Some(true);
            ui.close();
        }
        if let Some(records) = copy {
            let result = self.workspace.duplicate(id, records);
            self.open_created(result);
        }
        if menu::action(ui, Icon::Template, "Save as template…").clicked() {
            self.library_dialog = Some(LibraryDialog::Name {
                action: NameAction::Save(id),
                name: self.workspace.item_name(id).to_owned(),
                focus: true,
                records: !database,
            });
            ui.close();
        }
        if !database && menu::action(ui, Icon::FilePlus, "Subpage from template…").clicked() {
            self.open_templates(Some(id));
            ui.close();
        }
    }

    pub(super) fn open_created(&mut self, result: Result<Id>) {
        match result {
            Err(error) => {
                self.status = Some(Notice::error("Couldn’t create item", format!("{error:#}")))
            }
            Ok(id) if self.workspace.collections.contains_key(&id) => {
                if let Some(parent) = self.workspace.collections[&id].parent {
                    self.collapsed.remove(&parent);
                }
                self.navigate(Route::Collection(id));
            }
            Ok(id) => {
                let owner = self
                    .workspace
                    .collections
                    .values()
                    .find(|db| db.records.contains_key(&id))
                    .map(|db| db.id);
                if let Some(owner) = owner {
                    self.navigate(Route::Record {
                        collection: owner,
                        page: id,
                    });
                } else {
                    self.navigate(Route::Page(id));
                }
                self.tabs.current_mut().focus_title = Some(id);
            }
        }
    }

    pub(super) fn open_templates(&mut self, parent: Option<Id>) {
        self.library_dialog = Some(LibraryDialog::Templates {
            parent,
            query: String::new(),
            focus: true,
        });
    }

    pub(super) fn move_to_trash(&mut self, id: Id) {
        if let Some(page) = self.workspace.pages.get_mut(&id) {
            if page.locked {
                self.status = Some(Notice::error(
                    "Page is locked",
                    "Unlock this page before moving it to Trash.",
                ));
                return;
            }
            page.trashed = true;
        } else {
            self.workspace.library.trashed_databases.insert(id);
        }
        self.recent_page = first_page(&self.workspace, self.recent_page);
        let route = self.route();
        let fallback = route.valid_or_empty(&self.workspace);
        if fallback != route {
            self.navigate(if fallback == Route::Empty {
                self.recent_page.map(Route::Page).unwrap_or(Route::Trash)
            } else {
                fallback
            });
        }
    }

    pub(super) fn trash(&mut self, ui: &mut Ui) {
        let key = ui.make_persistent_id(("trash-preview", self.tabs.current().id));
        if let Some(id) = ui.data(|d| d.get_temp::<Id>(key)) {
            if self.workspace.pages.get(&id).is_some_and(|p| p.trashed) {
                let mut back = false;
                egui::Frame::new().inner_margin(14).show(ui, |ui| {
                    egui::Frame::new()
                        .fill(theme::palette().warning.gamma_multiply(0.14))
                        .inner_margin(10)
                        .corner_radius(6.)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                if theme::touch(ui.ctx()) {
                                    ui.spacing_mut().interact_size.y = 44.;
                                }
                                back =
                                    dialog::icon_button(ui, Icon::ArrowLeft, "Back to Trash", true)
                                        .clicked();
                                ui.strong("This page is in Trash");
                                if ui.button("Restore").clicked() {
                                    self.workspace.restore_item(id);
                                    back = true;
                                }
                                if dialog::danger(ui, "Delete forever…").clicked() {
                                    self.library_dialog = Some(LibraryDialog::Purge(Some(id)));
                                }
                            });
                        });
                    ui.add_space(10.);
                    let page = &self.workspace.pages[&id];
                    ScrollArea::vertical()
                        .id_salt(("trash-document", id))
                        .show(ui, |ui| {
                            ui.heading(page.display_title());
                            mind_map::history_preview(ui, page, &self.workspace);
                        });
                });
                if back {
                    ui.data_mut(|d| d.remove::<Id>(key));
                }
                return;
            }
            ui.data_mut(|d| d.remove::<Id>(key));
        }
        let mut items: Vec<_> = self.workspace.trash_items().collect();
        items.sort_by_cached_key(|&id| self.workspace.item_name(id).to_lowercase());
        egui::Frame::new().inner_margin(21).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Trash");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !items.is_empty() && dialog::danger(ui, "Empty Trash…").clicked() {
                        self.library_dialog = Some(LibraryDialog::Purge(None));
                    }
                });
            });
            ui.add_space(8.0);
            if items.is_empty() {
                ui.weak("Trash is empty.");
            }
            ScrollArea::vertical().show(ui, |ui| {
                for id in items {
                    ui.push_id(id, |ui| {
                        // Set the row height before laying out any children so
                        // the first icon and the title share the same center.
                        let height = if theme::touch(ui.ctx()) { 46. } else { 36. };
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), height),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(self.item_icon(ui, id, theme::palette().muted));
                                let title = self.workspace.item_name(id).to_owned();
                                let width = (ui.available_width() - 126.0).max(25.0);
                                ui.allocate_ui_with_layout(
                                    vec2(width, height),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        if self.workspace.pages.contains_key(&id) {
                                            if ui
                                                .add(
                                                    egui::Button::new((
                                                        title.as_str(),
                                                        egui::Atom::grow(),
                                                    ))
                                                    .truncate()
                                                    .frame_when_inactive(false)
                                                    .min_size(vec2(width, height)),
                                                )
                                                .accessible_name(format!("Preview {title}"))
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(title)
                                                .clicked()
                                            {
                                                ui.data_mut(|d| d.insert_temp(key, id));
                                            }
                                        } else {
                                            ui.add(Label::new(&title).truncate())
                                                .on_hover_text(title);
                                        }
                                    },
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if dialog::icon_button(ui, Icon::Trash2, "Delete forever", true)
                                        .clicked()
                                    {
                                        self.library_dialog = Some(LibraryDialog::Purge(Some(id)));
                                    }
                                    if ui.button("Restore").clicked() {
                                        self.workspace.restore_item(id);
                                    }
                                });
                            },
                        );
                    });
                }
            });
            theme::shade_rect(ui, ui.min_rect());
        });
    }

    pub(super) fn show_library_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.library_dialog.take() else {
            return;
        };
        let title = match &state {
            LibraryDialog::Templates {
                parent: Some(_), ..
            } => "Create subpage from template",
            LibraryDialog::Templates { .. } => "Templates",
            LibraryDialog::Name {
                action: NameAction::Save(_) | NameAction::SaveHere(_),
                ..
            } => "Save as template",
            LibraryDialog::Name { .. } => "Rename template",
            LibraryDialog::RemoveTemplate(_) => "Delete template?",
            LibraryDialog::Purge(None) => "Empty Trash?",
            LibraryDialog::Purge(Some(_)) => "Delete forever?",
        };
        let icon = if state.is_template() {
            Icon::Template
        } else {
            Icon::Trash2
        };
        let mut open = true;
        let modal = egui::Modal::new(egui::Id::unique(("library", title)))
            .frame(dialog::frame()).backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                if matches!(state, LibraryDialog::Templates { .. }) {
                    ui.set_width(dialog::available(ctx).x.clamp(200., 494.));
                    ui.set_max_height(dialog::available(ctx).y.max(120.));
                    dialog::form_style(ui);
                    dialog::heading(ui, title, theme::icon(ui, icon, 19.).tint(theme::palette().accent), &mut open);
                } else {
                    heading(ui, title, icon, &mut open);
                }
                match &mut state {
                    LibraryDialog::Templates { parent, query, focus } => {
                        if self.template_rows(ui, *parent, query, std::mem::take(focus)) { open = false; }
                    }
                    LibraryDialog::Name { action, name, focus, records } => {
                        dialog::section(ui, "Template name");
                        let field = ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY)
                            .hint_text("Template name"));
                        if std::mem::take(focus) { field.request_focus(); }
                        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if let NameAction::Save(id) | NameAction::SaveHere(id) = action {
                            if self.workspace.collections.contains_key(id) {
                                ui.checkbox(records, "Include existing records");
                                ui.weak("Properties, views, filters and sorts are always included.");
                            } else {
                                ui.weak("Each use creates an independent copy of the current content.");
                            }
                        }
                        ui.add_space(5.0);
                        let valid = !name.trim().is_empty();
                        if confirm(ui, "Save", valid, false, &mut open) || (enter && valid) {
                            match *action {
                                NameAction::Save(id) | NameAction::SaveHere(id) => {
                                    if let Err(err) = self.workspace.save_template(id, name, *records) {
                                        self.status = Some(Notice::error("Couldn’t save template",format!("{err:#}")));
                                    } else if matches!(action, NameAction::SaveHere(_)) {
                                        self.open_templates(None);
                                    }
                                }
                                NameAction::Rename(id) => {
                                    if let Some(template) = self.workspace.library.templates.get_mut(&id) {
                                        template.name = name.trim().to_owned();
                                    }
                                    self.open_templates(None);
                                }
                            }
                            open = false;
                        }
                    }
                    LibraryDialog::RemoveTemplate(id) => {
                        if let Some(template) = self.workspace.library.templates.get(id) {
                            ui.label(format!("Remove “{}” from Templates? Existing pages and databases will stay as they are.", template.name));
                            if confirm(ui, "Delete template", true, true, &mut open) {
                                self.workspace.remove_template(*id);
                                self.open_templates(None);
                                open = false;
                            }
                        } else { open = false; }
                    }
                    LibraryDialog::Purge(only) => {
                        let plan = self.workspace.deletion(*only);
                        match &plan {
                            Err(err) => { ui.label(err.to_string()); }
                            Ok(items) => {
                                if let Some(id) = only {
                                    ui.label(RichText::new(self.workspace.item_name(*id)).font(bold(16.0)));
                                }
                                let counts = [(items.pages.len(), "page"), (items.databases.len(), "database"),
                                    (items.templates.len(), "record template")].into_iter()
                                    .filter(|(n, _)| *n > 0)
                                    .map(|(n, kind)| format!("{n} {kind}{}", if n == 1 { "" } else { "s" }))
                                    .collect::<Vec<_>>().join(", ");
                                ui.label(format!("Permanently delete {counts} from this workspace?"));
                                ui.label(RichText::new("This includes nested pages and records. Backups stay unchanged.").color(theme::palette().muted).size(13.5));
                            }
                        }
                        ui.add_space(4.0);
                        if confirm(ui, "Delete forever", plan.is_ok(), true, &mut open) {
                            if let Err(error) = self.workspace.delete_forever(*only) {
                                self.status = Some(Notice::error("Couldn’t delete item",error.to_string()));
                            }
                            open = false;
                        }
                    }
                }
            });
        if open && !modal.should_close() {
            self.library_dialog = Some(state);
        }
    }
}

#[test]
fn trash_icon_and_title_share_the_same_row_center() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("trash.sqlite3"), None, false)?;
    let id = app.workspace.add_page("Test 2", None);
    app.workspace.pages.get_mut(&id).unwrap().trashed = true;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(520., 420.),
            )),
            ..Default::default()
        },
        |ui| app.trash(ui),
    );
    output.textures_delta.clear();
    let label = output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            egui::Shape::Text(t) if t.galley.job.text == "Test 2" => {
                Some(t.pos.y + t.galley.size().y / 2.)
            }
            _ => None,
        })
        .unwrap();
    let icon = output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            egui::Shape::Rect(r) if r.brush.is_some() && r.rect.right() < 50. => {
                Some(r.rect.center().y)
            }
            _ => None,
        })
        .unwrap();
    assert!(
        (label - icon).abs() <= 1.,
        "text at {label}, icon at {icon}"
    );
    Ok(())
}
