//! Each panel contains a normal page body, rendered by its own Editor.
//! Its ID is local to this layout and never creates a sidebar entry.
use super::*;
use egui::{Align, Button, Layout, Rect, ScrollArea, Sense};
use parchment_core::widgets::sections::State;

pub(crate) trait SectionUi {
    fn show(
        &mut self,
        ui: &mut Ui,
        tabs: bool,
        locked: bool,
        render: impl FnMut(&mut Ui, &mut Page),
    );
}

impl SectionUi for State {
    fn show(
        &mut self,
        ui: &mut Ui,
        tabs: bool,
        locked: bool,
        mut render: impl FnMut(&mut Ui, &mut Page),
    ) {
        let limit = if tabs { 12 } else { 4 };
        let label = if tabs { "Tab" } else { "Column" };
        self.active = self.active.min(self.panels.len() - 1);
        self.weights.resize(self.panels.len(), 1.0);
        let mut remove = None;
        let mut shift = None;
        // The controls stay pinned while long tab names scroll under the strip.
        let add = self.panels.len() < limit;
        let controls = if locked {
            0.0
        } else if add {
            64.0
        } else {
            32.0
        };
        if tabs || !locked {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().button_padding.x = 4.;
                let strip = (ui.available_width() - controls).max(1.);
                if tabs {
                    ScrollArea::horizontal()
                        .id_salt("tab-strip")
                        .max_width(strip)
                        .min_scrolled_width(0.)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let previous = ui.make_persistent_id("last-tab");
                                let reveal = ui.data(|d| d.get_temp::<Id>(previous))
                                    != Some(self.panels[self.active].id);
                                for (i, p) in self.panels.iter().enumerate() {
                                    let name = if p.title.trim().is_empty() {
                                        format!("Tab {}", i + 1)
                                    } else {
                                        p.title.clone()
                                    };
                                    let selected = self.active == i;
                                    let color = if selected {
                                        theme::palette().accent
                                    } else {
                                        theme::palette().muted
                                    };
                                    let text = RichText::new(&name).size(14.).color(color);
                                    let width = ui
                                        .painter()
                                        .layout_no_wrap(
                                            name.clone(),
                                            egui::FontId::proportional(14.),
                                            color,
                                        )
                                        .size()
                                        .x
                                        + 22.;
                                    let tab = ui
                                        .add_sized(
                                            [width.clamp(54., 180.).min(strip), 28.],
                                            Button::new(text)
                                                .selected(selected)
                                                .corner_radius(6)
                                                .frame_when_inactive(false)
                                                .truncate(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(&name);
                                    if tab.clicked() {
                                        self.active = i;
                                        tab.scroll_to_me(None);
                                    } else if selected && reveal {
                                        tab.scroll_to_me(None);
                                    }
                                }
                                ui.data_mut(|d| {
                                    d.insert_temp(previous, self.panels[self.active].id)
                                });
                            });
                        });
                } else {
                    ui.allocate_ui_with_layout(
                        vec2(strip, 28.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(strip);
                            ui.add(
                                theme::icon(ui, Icon::Columns2, 15.).tint(theme::palette().muted),
                            );
                            let caption = if strip < 84. {
                                self.panels.len().to_string()
                            } else {
                                format!("{} columns", self.panels.len())
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(caption)
                                        .color(theme::palette().muted)
                                        .size(13.),
                                )
                                .truncate(),
                            );
                        },
                    );
                }
                if locked {
                    return;
                }
                if add
                    && super::tool(
                        ui,
                        Icon::Plus,
                        if tabs { "New tab" } else { "New column" },
                        false,
                        true,
                    )
                    .clicked()
                {
                    self.active = self.panels.len();
                    self.panels.push(Page::new(""));
                    self.weights.push(1.0);
                }
                let edit = Button::image(
                    theme::icon(ui, Icon::SlidersHorizontal, 15.).tint(theme::palette().muted),
                )
                .min_size(vec2(28., 28.))
                .frame_when_inactive(false);
                crate::menu::trigger(edit)
                    .ui(ui, |ui| {
                        ui.set_width((ui.ctx().content_rect().width() - 36.).clamp(172., 300.));
                        crate::dialog::section(
                            ui,
                            if tabs {
                                "Manage tabs"
                            } else {
                                "Manage columns"
                            },
                        );
                        ui.separator();
                        ui.spacing_mut().item_spacing = vec2(3., 4.);
                        ui.spacing_mut().button_padding.x = 4.;
                        ui.visuals_mut().text_edit_bg_color = Some(theme::palette().paper);
                        ScrollArea::vertical().max_height(310.).show(ui, |ui| {
                            let count = self.panels.len();
                            for (i, p) in self.panels.iter_mut().enumerate() {
                                ui.push_id(p.id, |ui| {
                                    ui.horizontal(|ui| {
                                        let placeholder = format!("{label} {}", i + 1);
                                        let field = ui
                                            .add(
                                                theme::search_field(&mut p.title, &placeholder)
                                                    .desired_width(
                                                        (ui.available_width() - 96.).max(46.),
                                                    ),
                                            )
                                            .accessible_name(placeholder);
                                        crate::editor::block_field(&field);
                                        for (glyph, dir, name) in [
                                            (Icon::ArrowLeft, -1isize, "Move left"),
                                            (Icon::ArrowRight, 1, "Move right"),
                                        ] {
                                            let dest =
                                                i.checked_add_signed(dir).filter(|n| *n < count);
                                            if super::tool(ui, glyph, name, false, dest.is_some())
                                                .clicked()
                                                && let Some(dest) = dest
                                            {
                                                shift = Some((i, dest));
                                            }
                                        }
                                        let empty = p.blocks.iter().all(|b| {
                                            b.kind == BlockKind::Paragraph && b.text.is_empty()
                                        });
                                        if super::tool(
                                            ui,
                                            Icon::Trash2,
                                            "Remove empty panel",
                                            false,
                                            empty && count > 1,
                                        )
                                        .on_disabled_hover_text(
                                            "Empty this panel first. Keep at least one panel.",
                                        )
                                        .clicked()
                                        {
                                            remove = Some(i);
                                        }
                                    });
                                });
                            }
                        });
                        if !tabs {
                            ui.separator();
                            if crate::menu::action(ui, Icon::Reset, "Equal widths").clicked() {
                                self.weights.fill(1.);
                                ui.close();
                            }
                        }
                    })
                    .0
                    .accessible_name("Rename or reorder panels")
                    .on_hover_text("Rename or reorder panels");
            });
            if tabs {
                ui.separator();
            }
        }
        if let Some(i) = remove {
            self.panels.remove(i);
            self.weights.remove(i);
            self.active = self
                .active
                .saturating_sub(usize::from(i <= self.active))
                .min(self.panels.len() - 1);
        }
        if let Some((i, j)) = shift {
            self.panels.swap(i, j);
            self.weights.swap(i, j);
            if self.active == i {
                self.active = j;
            } else if self.active == j {
                self.active = i;
            }
        }
        if tabs {
            panel(ui, &mut self.panels[self.active], &mut render);
            return;
        }
        let count = self.panels.len();
        let available = ui.available_width();
        let gap = 13.0;
        let min = 168.0;
        let usable = (available - gap * (count - 1) as f32).max(min * count as f32);
        let sum = self.weights.iter().sum::<f32>().max(0.1);
        let named = self.panels.iter().any(|p| !p.title.trim().is_empty());
        let widths: Vec<_> = self
            .weights
            .iter()
            .map(|x| min + (usable - min * count as f32) * x / sum)
            .collect();
        ScrollArea::horizontal()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut boundaries = Vec::new();
                let row = ui
                    .horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (i, p) in self.panels.iter_mut().enumerate() {
                            let col = ui.allocate_ui_with_layout(
                                vec2(widths[i], 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(widths[i]);
                                    if named {
                                        let name = if p.title.trim().is_empty() {
                                            format!("Column {}", i + 1)
                                        } else {
                                            p.title.clone()
                                        };
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 0.;
                                            ui.add_space(21.);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&name)
                                                        .font(theme::bold(13.))
                                                        .color(theme::palette().nav_text),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(name);
                                        });
                                    }
                                    panel(ui, p, &mut render);
                                },
                            );
                            boundaries.push(col.response.rect.right() + gap * 0.5);
                        }
                    })
                    .response
                    .rect;
                for (i, x) in boundaries.into_iter().take(count - 1).enumerate() {
                    let rect = Rect::from_center_size(
                        egui::pos2(x, row.center().y),
                        vec2(9.0, row.height().max(32.0)),
                    );
                    if locked {
                        ui.painter().vline(
                            x,
                            rect.y_range(),
                            Stroke::new(1.0, theme::palette().line),
                        );
                        continue;
                    }
                    let drag = ui
                        .interact(
                            rect,
                            ui.scope_id().with(("divider", i)),
                            Sense::click_and_drag(),
                        )
                        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                    ui.painter().vline(
                        x,
                        rect.y_range(),
                        Stroke::new(
                            1.0,
                            if drag.hovered() || drag.dragged() {
                                theme::palette().accent
                            } else {
                                theme::palette().line
                            },
                        ),
                    );
                    if drag.double_clicked() {
                        self.weights.fill(1.0);
                    }
                    if drag.dragged() && usable > min * count as f32 {
                        let combined = self.weights[i] + self.weights[i + 1];
                        let offset = drag.drag_delta().x * sum / (usable - min * count as f32);
                        let left = (self.weights[i] + offset).clamp(0.0, combined);
                        self.weights[i] = left;
                        self.weights[i + 1] = combined - left;
                    }
                }
            });
    }
}

fn panel(ui: &mut Ui, p: &mut Page, render: &mut impl FnMut(&mut Ui, &mut Page)) {
    let width = ui.available_width();
    ui.push_id(p.id, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(21.0);
            ui.vertical(|ui| {
                ui.set_width((width - 21.0).max(1.0));
                render(ui, p);
            });
        });
    });
}
