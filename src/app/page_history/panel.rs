//! The timeline and the document have independent scroll positions. The
//! header and restore actions stay put as the selected version changes.
use super::*;
use chrono::{DateTime, Local};
use egui::{CursorIcon, FontId, Label, Rect, ScrollArea, Sense, UiBuilder, pos2, vec2};

const ROW: f32 = 54.;
const ROW_GAP: f32 = 3.;

fn pane(ui: &mut Ui, rect: Rect, id: &str) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.shrink_clip_rect(rect);
    child
}

fn time_label(version: &Version) -> String {
    let Some(dt) = DateTime::from_timestamp_millis(version.created) else {
        return "Unknown time".into();
    };
    let dt = dt.with_timezone(&Local);
    let today = Local::now().date_naive();
    let day = if dt.date_naive() == today {
        "Today".into()
    } else if Some(dt.date_naive()) == today.pred_opt() {
        "Yesterday".into()
    } else {
        dt.format("%-d %b %Y").to_string()
    };
    format!("{day} · {}", dt.format("%H:%M:%S"))
}

fn version_row(ui: &mut Ui, version: &Version, selected: bool) -> egui::Response {
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let name = version.name.as_deref().unwrap_or("Automatic");
    let time = time_label(version);
    let row = row
        .accessible_name(format!("{name}, {time}, {}", version.title))
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{name} · {time}\n{}", version.title));
    if selected || row.hovered() || row.has_focus() {
        ui.painter().rect_filled(
            rect,
            7,
            if selected {
                theme::palette().nav_selection
            } else {
                theme::palette().hover
            },
        );
    }
    let icon = if version.name.is_some() {
        Icon::Bookmark
    } else {
        Icon::Glyph("clock")
    };
    let tint = if selected {
        theme::palette().accent
    } else {
        theme::palette().muted
    };
    theme::icon(ui, icon, 16.).tint(tint).paint_at(
        ui,
        Rect::from_center_size(rect.left_center() + vec2(20., 0.), vec2(16., 16.)),
    );
    for (title, y, font, color) in [
        (name, -10., FontId::proportional(14.5), theme::palette().ink),
        (
            time.as_str(),
            10.,
            FontId::proportional(12.5),
            if selected {
                theme::palette().accent
            } else {
                theme::palette().muted
            },
        ),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(title.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 48.).max(1.));
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter().galley(
            pos2(
                rect.left() + 38.,
                rect.center().y + y - galley.size().y / 2.,
            ),
            galley,
            color,
        );
    }
    row
}

fn heading(ui: &mut Ui, title: &str, open: &mut bool, name: &mut String) -> bool {
    let mut save = false;
    let narrow = ui.available_width() < 344.;
    ui.horizontal(|ui| {
        ui.add(theme::icon(ui, Icon::Glyph("file-clock"), 19.).tint(theme::palette().accent));
        ui.label(egui::RichText::new("Page history").font(bold(18.)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if dialog::icon_button(ui, Icon::X, "Close", true).clicked() {
                *open = false;
            }
            let button = if narrow {
                dialog::icon_button(ui, Icon::Plus, "Save version", true)
            } else {
                ui.add(
                    Button::new((
                        theme::icon(ui, Icon::Plus, 15.).tint(theme::palette().accent),
                        egui::RichText::new("Save version").size(14.),
                    ))
                    .gap(5.),
                )
            };
            egui::Popup::menu(&button)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .style(menu::style)
                .gap(5.)
                .show(|ui| {
                    ui.set_width((ui.ctx().content_rect().width() - 64.).clamp(188., 282.));
                    dialog::popup_style(ui);
                    dialog::section(ui, "Save current version");
                    let field = ui.add(
                        TextEdit::singleline(name)
                            .char_limit(100)
                            .desired_width(f32::INFINITY)
                            .hint_text("Version name (optional)"),
                    );
                    if button.clicked() {
                        field.request_focus();
                    }
                    save = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 30.),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            save |= dialog::primary(ui, "Save").clicked();
                            if ui.button("Cancel").clicked() {
                                name.clear();
                                ui.close();
                            }
                        },
                    );
                    if save {
                        ui.close();
                    }
                });
            if ui.available_width() > 92. {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.separator();
                    ui.add(
                        Label::new(
                            egui::RichText::new(title)
                                .color(theme::palette().muted)
                                .size(14.),
                        )
                        .truncate(),
                    )
                    .on_hover_text(title);
                });
            }
        });
    });
    save
}

fn message(ui: &mut Ui, icon: Icon, title: &str, body: &str) {
    let space = ui.available_height();
    ScrollArea::vertical()
        .max_height(space)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(((space - 112.) * 0.43).max(0.));
                if space > 106. {
                    ui.add(theme::icon(ui, icon, 26.).tint(theme::palette().accent));
                    ui.add_space(2.);
                }
                ui.label(egui::RichText::new(title).font(bold(16.)));
                ui.add(
                    Label::new(
                        egui::RichText::new(body)
                            .color(theme::palette().muted)
                            .size(14.),
                    )
                    .wrap(),
                );
            });
        });
}

fn preview(ui: &mut Ui, w: &Workspace, saved: &Preview) {
    let page = &saved.page;
    ScrollArea::vertical()
        .id_salt("document")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(page_icons::image(
                    ui,
                    page.icon.as_deref(),
                    Icon::FileText,
                    20.,
                    theme::palette().muted,
                ));
                ui.add(
                    Label::new(egui::RichText::new(page.display_title()).font(bold(21.)))
                        .wrap()
                        .selectable(true),
                );
            });
            ui.add_space(3.);
            if page.mind_map.is_some() {
                mind_map::history_preview(ui, page, w);
            } else {
                preview::document(ui, w, page);
            }
        });
}

impl History {
    fn timeline(&self, ui: &mut Ui, compact: bool, reset: bool) -> Option<i64> {
        let mut chosen = None;
        if !compact {
            ui.horizontal(|ui| {
                ui.add_space(5.);
                dialog::section(ui, "Versions");
                ui.label(
                    egui::RichText::new(self.versions.len().to_string())
                        .size(12.5)
                        .color(theme::palette().muted),
                );
            });
        }
        let mut scroll = ScrollArea::vertical()
            .id_salt(("timeline", self.id))
            .min_scrolled_height(ROW)
            .max_height(ui.available_height())
            .auto_shrink([false, false]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        scroll.show_rows(ui, ROW, self.versions.len(), |ui, range| {
            for i in range {
                let version = &self.versions[i];
                let active = self.preview.as_ref().is_some_and(|p| p.id == version.id);
                if ui
                    .push_id(version.id, |ui| version_row(ui, version, active))
                    .inner
                    .clicked()
                    && !active
                {
                    chosen = Some(version.id);
                }
            }
        });
        chosen
    }

    fn detail(&mut self, ui: &mut Ui, w: &Workspace, current: &Page) {
        let Some(saved) = &self.preview else {
            message(
                ui,
                Icon::FileText,
                "Choose a version",
                "Select a version to preview its contents.",
            );
            return;
        };
        let compact = ui.available_width() < 344.;
        dialog::segmented(
            ui,
            &mut self.mode,
            &[
                (Mode::Preview, "Preview", Some(Icon::FileText)),
                (Mode::Changes, "Changes", Some(Icon::Glyph("diff"))),
                (
                    Mode::Split,
                    if compact { "Split" } else { "Side by side" },
                    Some(Icon::Columns2),
                ),
            ],
        );
        let rect = ui.available_rect_before_wrap().shrink2(vec2(0., 1.));
        ui.painter().rect_filled(rect, 8, theme::palette().paper);
        let mut content = pane(
            ui,
            rect.shrink(if compact || rect.height() < 140. {
                10.
            } else {
                18.
            }),
            "detail",
        );
        content.push_id((self.id, saved.id), |ui| {
            if self.mode == Mode::Preview {
                preview(ui, w, saved);
            } else if saved.text == self.current {
                let changes = preview::differences(&saved.page, current);
                if !changes.is_empty() {
                    message(
                        ui,
                        Icon::SlidersHorizontal,
                        "No text changes",
                        &format!("Changed · {}", changes.join(" · ")),
                    );
                } else {
                    message(
                        ui,
                        Icon::Check,
                        "No changes",
                        "This version matches the current page.",
                    );
                }
            } else {
                if ui.available_height() > 115. {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Selected version")
                                .size(13.)
                                .color(theme::palette().muted),
                        );
                        ui.add(theme::icon(ui, Icon::ArrowRight, 14.).tint(theme::palette().muted));
                        ui.label(
                            egui::RichText::new("Current page")
                                .size(13.)
                                .color(theme::palette().muted),
                        );
                    });
                }
                let height = (ui.available_height() - 40.).max(28.);
                crate::widgets::comparison(
                    ui,
                    &saved.text,
                    &self.current,
                    self.mode == Mode::Split,
                    height,
                );
            }
        });
    }

    pub(super) fn draw(&mut self, ui: &mut Ui, app: &mut Notebook, open: &mut bool) -> Result<()> {
        let available = dialog::available(ui.ctx());
        let width = available
            .x
            .clamp(226., if self.versions.is_empty() { 498. } else { 930. });
        ui.set_width(width);
        dialog::form_style(ui);
        let title = app.workspace.item_name(self.id);
        let save = heading(ui, title, open, &mut self.name);
        if save && let Err(e) = self.save(app) {
            self.error = Some(format!("{e:#}"));
        }
        ui.separator();
        let compact = width < 620.;
        let max_height = available.y - 116. - if self.error.is_some() { 28. } else { 0. };
        if self.versions.is_empty() {
            ui.set_max_height(max_height.clamp(104., 202.));
            message(
                ui,
                Icon::Glyph("history"),
                "No previous versions",
                self.error.as_deref().unwrap_or(
                    "Save a version now, or keep editing to build history automatically.",
                ),
            );
            return Ok(());
        }
        let height = max_height.clamp(158., 462.);
        let Some(current) = app.workspace.pages.get(&self.id) else {
            ui.colored_label(theme::palette().danger, "Page was removed.");
            return Ok(());
        };
        let (all, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        if self.confirm {
            let mut confirm = pane(
                ui,
                all.shrink2(vec2((width - 430.).max(0.) / 2., 8.)),
                "confirm",
            );
            message(
                &mut confirm,
                Icon::ArchiveRestore,
                "Restore this version?",
                "The selected title, icon, cover and blocks will replace the current page. Your current version will stay in history. Database fields and subpages will stay as they are.",
            );
        } else {
            let (left, right) = if compact {
                // Show complete entries on short screens instead of cutting
                // through a timestamp in the middle of the second row.
                let visible = ((height - 150.) / (ROW + ROW_GAP))
                    .floor()
                    .clamp(1., 3.)
                    .min(self.versions.len() as f32);
                let split = all.top() + visible * (ROW + ROW_GAP) - ROW_GAP;
                (all.with_max_y(split), all.with_min_y(split + 11.))
            } else {
                let split = all.left() + (width * 0.27).clamp(198., 252.);
                (all.with_max_x(split), all.with_min_x(split + 18.))
            };
            let mut timeline = pane(ui, left, "versions");
            if let Some(id) = self.timeline(&mut timeline, compact, save) {
                match self.select(app, id) {
                    Ok(()) => self.error = None,
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
                ui.ctx().request_repaint();
            }
            self.detail(
                &mut pane(ui, right, "document-pane"),
                &app.workspace,
                current,
            );
        }
        ui.separator();
        if let Some(error) = &self.error {
            ui.add(
                Label::new(egui::RichText::new(error).color(theme::palette().danger)).truncate(),
            )
            .on_hover_text(error);
        }
        let Some(saved) = &self.preview else {
            return Ok(());
        };
        let icon = saved.page.icon != current.icon;
        let cover = saved.page.cover != current.cover;
        let changed = icon
            || cover
            || saved.page.title != current.title
            || saved.page.blocks != current.blocks;
        let restore = ui
            .allocate_ui_with_layout(
                vec2(ui.available_width(), 30.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if self.confirm {
                        let accept = dialog::primary(ui, "Confirm restore").clicked();
                        if ui.button("Cancel").clicked() {
                            self.confirm = false;
                        }
                        return accept;
                    }
                    let enabled = changed && !current.locked;
                    if ui
                        .add_enabled_ui(enabled, |ui| dialog::primary(ui, "Restore version…"))
                        .inner
                        .clicked()
                    {
                        self.confirm = true;
                    }
                    let status = if current.locked {
                        "Unlock the page to restore."
                    } else if !changed {
                        "Matches current page"
                    } else if icon && cover {
                        "Icon and cover changed"
                    } else if icon {
                        "Page icon changed"
                    } else if cover {
                        "Page cover changed"
                    } else {
                        "Earlier version"
                    };
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                egui::RichText::new(status)
                                    .size(13.)
                                    .color(theme::palette().muted),
                            )
                            .truncate(),
                        )
                        .on_hover_text(status);
                    });
                    false
                },
            )
            .inner;
        if restore {
            app.restore_version(saved.page.clone())?;
            *open = false;
        }
        Ok(())
    }
}
