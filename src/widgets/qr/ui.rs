use super::{
    Attachment, Color, Event, FileSlot, Level, MAX_PAYLOAD_BYTES, Rounding, Shape, State, limits,
    preview,
};
use crate::{
    dialog,
    editor::block_field,
    menu,
    model::TextColor,
    theme::{self, Icon},
};
use eframe::egui::{self, Align, Button, DragValue, Layout, RichText, TextEdit, Ui, vec2};
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Data,
    Cells,
    Frame,
    Logo,
}

fn row(ui: &mut Ui, label: &str, draw: impl FnOnce(&mut Ui)) {
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            let width = (ui.available_width() * 0.43).clamp(62., 113.);
            ui.allocate_ui_with_layout(
                vec2(width, 28.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(width);
                    ui.add(
                        egui::Label::new(
                            RichText::new(label)
                                .size(13.5)
                                .color(theme::palette().nav_text),
                        )
                        .truncate(),
                    )
                    .on_hover_text(label);
                },
            );
            draw(ui);
        });
    });
}

fn choose<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) {
    let label = options.iter().find(|(v, _)| v == current).unwrap().1;
    menu::combo("choices")
        .height(330.)
        .width(ui.available_width())
        .selected_text(label)
        .truncate()
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            for &(value, label) in options {
                if menu::choose(ui, current, value, label).clicked() {
                    ui.close();
                }
            }
        });
}

fn number(
    ui: &mut Ui,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    unit: &str,
) {
    let size = vec2(ui.available_width().max(1.), 28.);
    let speed = if label == "Width" { 1. } else { 0.1 };
    let hint = if *range.end() == 0. {
        "Increase the quiet zone to make room for the frame.".to_owned()
    } else {
        format!("{} – {:.3}{unit}", range.start(), range.end())
    };
    let field = ui
        .add_sized(
            size,
            DragValue::new(value)
                .range(range)
                .speed(speed)
                .max_decimals(if label == "Width" { 0 } else { 3 })
                .suffix(unit),
        )
        .accessible_name(label)
        .on_hover_text(hint);
    block_field(&field);
}

fn length(ui: &mut Ui, label: &str, value: &mut f64, max: f64) {
    row(ui, label, |ui| number(ui, label, value, 0. ..=max, " px"));
}

fn optional_length(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<f64>,
    default: f64,
    range: std::ops::RangeInclusive<f64>,
) {
    row(ui, label, |ui| {
        if let Some(v) = value {
            let width = (ui.available_width() - 34.).max(32.);
            ui.allocate_ui(vec2(width, 28.), |ui| number(ui, label, v, range, " px"));
            if super::super::tool(ui, Icon::Reset, "Use automatic size", false, true).clicked() {
                *value = None;
            }
        } else if ui
            .add_sized([ui.available_width(), 28.], Button::new("Auto"))
            .on_hover_text("Set a custom value")
            .clicked()
        {
            *value = Some(default);
        }
    });
}

fn swatch(ui: &mut Ui, label: &str, value: &mut Color) {
    let id = ui.make_persistent_id("hex");
    #[cfg(any(target_os = "linux", windows))]
    let button = ovenling_ui::color(ui, value);
    #[cfg(not(any(target_os = "linux", windows)))]
    let button = ui.color_edit_button_srgba_unmultiplied(value);
    if button.accessible_name(label).changed() {
        ui.data_mut(|d| d.remove::<String>(id));
    }
    let [r, g, b, a] = *value;
    let mut hex = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| {
        if a == 255 {
            format!("#{r:02X}{g:02X}{b:02X}")
        } else {
            format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
        }
    });
    let field = ui
        .add(
            TextEdit::singleline(&mut hex)
                .desired_width(f32::INFINITY)
                .char_limit(9)
                .font(egui::FontId::monospace(13.))
                .margin(egui::Margin::symmetric(6, 5)),
        )
        .accessible_name(format!("{label} hex color"));
    block_field(&field);
    if field.changed() {
        let digits = hex.trim_start_matches('#');
        if matches!(digits.len(), 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            let mut rgba = [255; 4];
            for (i, channel) in rgba.iter_mut().take(digits.len() / 2).enumerate() {
                *channel = u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).unwrap();
            }
            *value = rgba;
        }
        ui.data_mut(|d| d.insert_temp(id, hex));
    }
    if field.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

fn color(ui: &mut Ui, label: &str, value: &mut Color) {
    row(ui, label, |ui| swatch(ui, label, value));
}

fn file_picker(ui: &mut Ui, file: &mut Option<Arc<Attachment>>, slot: FileSlot) -> Option<Event> {
    let mut event = None;
    ui.horizontal(|ui| {
        let prompt = if slot == FileSlot::Image {
            "Choose cell image…"
        } else {
            "Choose center image…"
        };
        let width = (ui.available_width() - if file.is_some() { 34. } else { 0. }).max(1.);
        let label = file.as_ref().map_or(prompt, |f| f.name.as_str());
        let button = Button::new((
            theme::icon(ui, Icon::Image, 16.).tint(theme::palette().accent),
            RichText::new(label).size(13.5),
            egui::Atom::grow(),
            theme::icon(ui, Icon::FolderOpen, 15.).tint(theme::palette().muted),
        ))
        .truncate();
        if ui
            .add_sized([width, 30.], button)
            .accessible_name(prompt)
            .on_hover_text(label)
            .clicked()
        {
            event = Some(Event::Pick(slot));
        }
        if file.is_some() && super::super::tool(ui, Icon::X, "Remove image", false, true).clicked()
        {
            *file = None;
        }
    });
    event
}

trait Design {
    fn data(&mut self, ui: &mut Ui, logo: bool);
    fn cells(
        &mut self,
        ui: &mut Ui,
        cell: &mut Option<Arc<Attachment>>,
        pixel: f64,
    ) -> Option<Event>;
    fn design(
        &mut self,
        ui: &mut Ui,
        cell: &mut Option<Arc<Attachment>>,
        logo: &mut Option<Arc<Attachment>>,
        pixel: f64,
    ) -> Option<Event>;
}

impl Design for State {
    fn data(&mut self, ui: &mut Ui, logo: bool) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Text or URL")
                    .size(13.5)
                    .color(theme::palette().nav_text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let count = self.value.len();
                let style = if count > MAX_PAYLOAD_BYTES {
                    theme::palette().danger
                } else {
                    theme::palette().muted
                };
                ui.label(
                    RichText::new(format!("{count} / {MAX_PAYLOAD_BYTES} bytes"))
                        .size(12.)
                        .color(style),
                );
            });
        });
        let field = ui
            .add(
                TextEdit::multiline(&mut self.value)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2)
                    .margin(egui::Margin::symmetric(9, 8))
                    .hint_text("Enter text or paste a link…"),
            )
            .accessible_name("QR code content");
        block_field(&field);
        row(ui, "Correction", |ui| {
            choose(
                ui,
                &mut self.level,
                &[
                    (Level::Auto, if logo { "Auto (H)" } else { "Auto (L)" }),
                    (Level::L, "L · Low"),
                    (Level::M, "M · Medium"),
                    (Level::Q, "Q · Quartile"),
                    (Level::H, "H · High"),
                ],
            )
        });
        row(ui, "Width", |ui| {
            number(ui, "Width", &mut self.width, limits::WIDTH, " px")
        });
        row(ui, "Quiet zone", |ui| {
            number(
                ui,
                "Quiet zone",
                &mut self.quiet_zone,
                limits::QUIET_ZONE,
                " modules",
            )
        });
    }

    fn cells(
        &mut self,
        ui: &mut Ui,
        cell: &mut Option<Arc<Attachment>>,
        pixel: f64,
    ) -> Option<Event> {
        let prior = self.shape;
        row(ui, "Shape", |ui| {
            choose(
                ui,
                &mut self.shape,
                &[
                    (Shape::Square, "Square"),
                    (Shape::Rounded, "Rounded"),
                    (Shape::Circle, "Circle"),
                    (Shape::Diamond, "Diamond"),
                    (Shape::Triangle, "Triangle"),
                    (Shape::Hexagon, "Hexagon"),
                    (Shape::Star, "Star"),
                    (Shape::Image, "Image"),
                    (Shape::Path, "SVG path"),
                ],
            )
        });
        if self.shape != prior && matches!(self.shape, Shape::Rounded | Shape::Square) {
            self.radius = None;
        }
        length(ui, "Gap", &mut self.gap, limits::gap(pixel));
        if self.gap > 0. && self.rounding == Rounding::Continuous {
            self.rounding = Rounding::Auto;
        }
        if self.shape == Shape::Image {
            return file_picker(ui, cell, FileSlot::Image);
        }
        if self.shape == Shape::Path {
            let field = ui
                .add(
                    TextEdit::multiline(&mut self.path)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(2)
                        .hint_text("SVG path data"),
                )
                .accessible_name("SVG cell path");
            block_field(&field);
            ui.label(
                RichText::new("SVG viewBox")
                    .size(13.)
                    .color(theme::palette().muted),
            );
            for (idx, pair) in self.viewbox.chunks_mut(2).enumerate() {
                ui.columns(2, |cols| {
                    for (i, (col, v)) in cols.iter_mut().zip(pair).enumerate() {
                        let tag = ["X", "Y", "W", "H"][2 * idx + i];
                        let range = limits::viewbox(2 * idx + i);
                        let field = col
                            .add_sized(
                                [col.available_width(), 26.],
                                DragValue::new(v)
                                    .range(range)
                                    .speed(0.05)
                                    .prefix(format!("{tag}  ")),
                            )
                            .accessible_name(format!("ViewBox {tag}"));
                        block_field(&field);
                    }
                });
            }
        }
        if matches!(self.shape, Shape::Square | Shape::Rounded) {
            let default = if self.shape == Shape::Rounded {
                pixel * 0.18
            } else {
                0.
            };
            optional_length(
                ui,
                "Rounding",
                &mut self.radius,
                default,
                0. ..=(pixel - self.gap) / 2.,
            );
            row(ui, "Corners", |ui| {
                let mode = if self.gap == 0.
                    && (self.shape == Shape::Rounded || self.radius.is_some_and(|r| r > 0.))
                {
                    "Auto (joined)"
                } else {
                    "Auto (cell)"
                };
                let options = [
                    (Rounding::Auto, mode),
                    (Rounding::Cell, "Per cell"),
                    (Rounding::Continuous, "Continuous"),
                ];
                choose(
                    ui,
                    &mut self.rounding,
                    if self.gap > 0. {
                        &options[..2]
                    } else {
                        &options
                    },
                );
            });
        }
        color(ui, "Foreground", &mut self.foreground);
        length(
            ui,
            "Border width",
            &mut self.cell_border_width,
            limits::cell_border(pixel),
        );
        color(ui, "Border color", &mut self.cell_border_color);
        None
    }

    fn design(
        &mut self,
        ui: &mut Ui,
        cell: &mut Option<Arc<Attachment>>,
        logo: &mut Option<Arc<Attachment>>,
        pixel: f64,
    ) -> Option<Event> {
        let id = ui.make_persistent_id("design-tab");
        let mut tab = ui.data(|d| d.get_temp::<Tab>(id)).unwrap_or_default();
        let choices = [
            (Tab::Data, "Code", Some(Icon::Type)),
            (Tab::Cells, "Cells", Some(Icon::Shapes)),
            (Tab::Frame, "Frame", Some(Icon::Glyph("square"))),
            (Tab::Logo, "Logo", Some(Icon::Image)),
        ];
        if ui.available_width() < 215. {
            choose(ui, &mut tab, &choices.map(|(t, label, _)| (t, label)));
        } else {
            dialog::segmented(ui, &mut tab, &choices);
        }
        ui.data_mut(|d| d.insert_temp(id, tab));
        ui.add_space(2.);
        ui.push_id(tab as u8, |ui| {
            match tab {
                Tab::Data => self.data(ui, logo.is_some()),
                Tab::Cells => return self.cells(ui, cell, pixel),
                Tab::Frame => {
                    color(ui, "Background", &mut self.background);
                    let border = limits::frame(self, pixel);
                    length(ui, "Border width", &mut self.border_width, border);
                    color(ui, "Border color", &mut self.border_color);
                    let radius = limits::frame_radius(self, pixel);
                    length(ui, "Corner radius", &mut self.border_radius, radius);
                }
                Tab::Logo => {
                    let event = file_picker(ui, logo, FileSlot::SecondImage);
                    if logo.is_some() {
                        let size = self.width * 0.1;
                        let size_range = 1. ..=limits::logo_span(self);
                        optional_length(ui, "Logo size", &mut self.center_size, size, size_range);
                        let padding = limits::padding(self);
                        length(ui, "Padding", &mut self.center_padding, padding);
                        let radius = limits::logo_radius(self);
                        length(ui, "Corner radius", &mut self.center_radius, radius);
                        let mut custom = self.center_background.is_some();
                        if ui.checkbox(&mut custom, "Custom background").changed() {
                            self.center_background = custom.then_some(self.background);
                        }
                        if let Some(c) = &mut self.center_background {
                            color(ui, "Background", c);
                        }
                    } else {
                        ui.weak("Adding a logo switches automatic correction to H.");
                    }
                    return event;
                }
            }
            None
        })
        .inner
    }
}

fn picture(
    ui: &mut Ui,
    side: f32,
    result: Option<&Result<preview::Output, String>>,
    empty: bool,
    controls: egui::Id,
) {
    let (area, _) = ui.allocate_exact_size(vec2(side, side), egui::Sense::hover());
    if let Some(Ok(output)) = result {
        egui::Image::new(&output.texture).paint_at(ui, area);
        let response = ui
            .interact(area, controls.with("image"), egui::Sense::click())
            .accessible_name("Preview QR code")
            .on_hover_cursor(egui::CursorIcon::ZoomIn)
            .on_hover_text(&output.details);
        type Expanded = egui::cache::FramePublisher<egui::Id, bool>;
        let modal = controls.with("lightbox");
        let open = ui.memory_mut(|m| m.caches.cache::<Expanded>().get(&modal).copied());
        if response.clicked() || open == Some(true) {
            let keep = dialog::image_lightbox(ui, modal, &output.texture, &output.file.name);
            ui.memory_mut(|m| m.caches.cache::<Expanded>().set(modal, keep));
            if !keep && theme::touch(ui.ctx()) {
                // The tap that dismisses the image is outside the card.
                ui.data_mut(|d| d.insert_temp(controls, true));
            }
        }
    } else {
        ui.painter().rect_filled(area, 8, theme::palette().paper);
        let (icon, text, tint) = match result {
            Some(Err(message)) => (
                "circle-exclamation-point",
                message.as_str(),
                theme::palette().danger,
            ),
            _ if empty => ("qr-code", "QR preview", theme::palette().muted),
            _ => ("loader", "Generating…", theme::palette().muted),
        };
        let text = ui.painter().layout(
            text.into(),
            egui::FontId::proportional(13.),
            tint,
            (side - 20.).max(1.),
        );
        let center = area.center();
        theme::icon(ui, Icon::Glyph(icon), 30.).tint(tint).paint_at(
            ui,
            egui::Rect::from_center_size(
                center - vec2(0., text.size().y / 2. + 5.),
                vec2(30., 30.),
            ),
        );
        ui.painter().galley(
            center + vec2(-text.size().x / 2., 20. - text.size().y / 2.),
            text,
            tint,
        );
    }
}

fn show_controls(ui: &Ui, id: egui::Id, bounds: egui::Rect) -> bool {
    let area = ui
        .interact(bounds, id, egui::Sense::click())
        .accessible_name("QR controls");
    if !theme::touch(ui.ctx()) {
        return ui.rect_contains_pointer(bounds);
    }
    let mut visible = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if area.clicked() {
        visible = !visible;
    } else if area.clicked_elsewhere() {
        visible = false;
    }
    ui.data_mut(|d| d.insert_temp(id, visible));
    visible
}

pub(in crate::widgets) trait QrUi {
    fn show(
        &mut self,
        ui: &mut Ui,
        cell: &mut Option<Arc<Attachment>>,
        logo: &mut Option<Arc<Attachment>>,
        locked: bool,
        background: Option<TextColor>,
    ) -> Option<Event>;
}

impl QrUi for State {
    fn show(
        &mut self,
        ui: &mut Ui,
        cell: &mut Option<Arc<Attachment>>,
        logo: &mut Option<Arc<Attachment>>,
        locked: bool,
        background: Option<TextColor>,
    ) -> Option<Event> {
        let mut frame = super::super::surface_frame(ui, background);
        let margin = frame.total_margin().sum();
        let width = (ui.available_width() - margin.x).max(1.);
        let side = (self.width as f32).clamp(120., 440.).min(width);
        let header = ui.spacing().interact_size.y.max(28.);
        let id = ui.make_persistent_id("edit-qr");
        let mut editing = !locked
            && ui
                .data(|d| d.get_temp::<bool>(id))
                .unwrap_or(self.value.is_empty());
        let cached = preview::get(ui, self, cell.as_ref(), logo.as_ref());
        let result = cached.as_ref().and_then(|p| p.result.get());
        let ready = result.and_then(|r| r.as_ref().ok());
        let bounds = egui::Rect::from_min_size(
            ui.next_widget_position(),
            vec2(width, header + 8. + side) + margin,
        );
        let controls = ui.make_persistent_id("qr-controls");
        let visible = editing
            || self.value.is_empty()
            || result.is_some_and(Result::is_err)
            || show_controls(ui, controls, bounds);
        if !visible {
            // Preserve the stroke width, padding and header slot. Only the
            // pixels and hit targets change when the pointer enters.
            frame.fill = egui::Color32::TRANSPARENT;
            frame.stroke.color = egui::Color32::TRANSPARENT;
        }
        super::super::surface_with_frame(ui, None, frame, |ui| {
            let mut event = None;
            ui.allocate_ui_with_layout(
                vec2(width, header),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_height(header);
                    if !visible {
                        return;
                    }
                    ui.spacing_mut().item_spacing.x = 4.;
                    ui.add(
                        theme::icon(ui, Icon::Glyph("qr-code"), 16.).tint(theme::palette().accent),
                    );
                    if width >= 192. {
                        ui.label(RichText::new("QR code").font(theme::bold(14.)));
                    }
                    if width > 430.
                        && let Some(output) = ready
                    {
                        ui.add_space(5.);
                        ui.label(
                            RichText::new(&output.details)
                                .size(12.)
                                .color(theme::palette().muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !locked {
                            let (icon, label) = if editing {
                                (Icon::Check, "Done")
                            } else {
                                (Icon::Glyph("pencil"), "Edit")
                            };
                            let enabled = !editing || ready.is_some();
                            let clicked = if width >= 270. {
                                ui.add_enabled(
                                    enabled,
                                    Button::new((
                                        theme::icon(ui, icon, 14.).tint(theme::palette().accent),
                                        RichText::new(label)
                                            .size(13.)
                                            .color(theme::palette().accent),
                                    ))
                                    .min_size(vec2(65., 28.)),
                                )
                                .clicked()
                            } else {
                                super::super::tool(ui, icon, label, false, enabled).clicked()
                            };
                            if clicked {
                                editing = !editing;
                            }
                        }
                        if super::super::tool(
                            ui,
                            Icon::Download,
                            "Save PNG",
                            false,
                            ready.is_some(),
                        )
                        .clicked()
                            && let Some(output) = ready
                        {
                            event = Some(Event::Save(output.file.clone()));
                        }
                        if super::super::tool(
                            ui,
                            Icon::Copy,
                            "Copy QR image",
                            false,
                            ready.is_some(),
                        )
                        .clicked()
                            && let Some(output) = ready
                        {
                            output.copy(ui.ctx());
                        }
                    });
                },
            );
            if !locked {
                ui.data_mut(|d| d.insert_temp(id, editing));
            }
            if !editing {
                ui.vertical_centered(|ui| {
                    picture(ui, side, result, self.value.is_empty(), controls);
                });
                return event;
            }
            let pixel = limits::apply(self, logo.is_some());
            let mut form = |ui: &mut Ui, this: &mut State| {
                ui.spacing_mut().item_spacing.y = 6.;
                ui.spacing_mut().interact_size.y = 28.;
                if let Some(action) = this.design(ui, cell, logo, pixel) {
                    event = Some(action);
                }
            };
            let side = (width * 0.37).clamp(152., 220.).min(width);
            if width >= 480. {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.;
                    picture(ui, side, result, self.value.is_empty(), controls);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.;
                        ui.set_width(ui.available_width());
                        form(ui, self);
                    });
                });
            } else {
                ui.vertical_centered(|ui| {
                    picture(ui, side, result, self.value.is_empty(), controls)
                });
                form(ui, self);
            }
            limits::apply(self, logo.is_some());
            if cached.as_ref().is_some_and(|p| p.state != *self) {
                ui.ctx().request_repaint();
            }
            event
        })
    }
}
