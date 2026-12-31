use super::*;
use egui::{Slider, vec2};

impl Player {
    pub(in crate::app) fn controls(&mut self, ui: &mut Ui, settings: &mut Settings) {
        let busy = self.busy();
        if busy {
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        }
        dialog::section(ui, "Notification sound");
        settings::group(ui, |ui| {
            let touch = theme::touch(ui.ctx());
            let height = if touch { dialog::TOUCH_SIZE } else { 34. };
            ui.spacing_mut().interact_size.y = height;
            ui.horizontal(|ui| {
                let width = ui.available_width();
                let preview = if width < 245. { height } else { 106. };
                let picker = (width - preview - ui.spacing().item_spacing.x).max(80.);
                let label = settings.tone.label();
                menu::combo("notification-tone")
                    .width(picker)
                    .height((ui.ctx().content_rect().height() - 90.).clamp(88., 260.))
                    .selected_text((
                        theme::icon(ui, Icon::Glyph("audio-lines"), 17.)
                            .tint(theme::palette().accent),
                        label,
                    ))
                    .show_ui(ui, |ui| {
                        menu::prepare_combo(ui);
                        for tone in Tone::ALL {
                            if menu::choose(ui, &mut settings.tone, tone, tone.label()).clicked() {
                                ui.close();
                            }
                        }
                    })
                    .response
                    .accessible_name("Notification sound");
                let icon = theme::icon(ui, Icon::Glyph("play"), 16.).tint(theme::palette().accent);
                let preview_button = if preview == height {
                    Button::image(icon)
                } else {
                    Button::new((
                        icon,
                        RichText::new("Preview").color(theme::palette().accent),
                    ))
                    .gap(7.)
                };
                if ui
                    .add_enabled(
                        !busy && settings.audible(),
                        preview_button
                            .fill(theme::palette().tint)
                            .min_size(vec2(preview, height)),
                    )
                    .accessible_name("Preview sound")
                    .on_hover_text("Preview sound")
                    .on_disabled_hover_text(if busy {
                        "Playing…"
                    } else {
                        "Unmute or raise the volume to preview"
                    })
                    .clicked()
                {
                    self.start(*settings);
                    ui.ctx().request_repaint();
                }
            });
            ui.horizontal(|ui| {
                let muted = !settings.audible();
                ui.spacing_mut().interact_size.y = if touch { dialog::TOUCH_SIZE } else { 28. };
                let name = if muted { "Unmute" } else { "Mute" };
                let glyph = if muted {
                    "volume-x"
                } else if settings.volume < 50 {
                    "volume-1"
                } else {
                    "volume-2"
                };
                if dialog::touch_icon_button(ui, Icon::Glyph(glyph), name, true).clicked() {
                    settings.muted = !muted;
                    if settings.volume == 0 {
                        settings.volume = Settings::default().volume;
                    }
                }
                let value_width = 53.;
                ui.spacing_mut().slider_width =
                    (ui.available_width() - value_width - ui.spacing().item_spacing.x).max(54.);
                ui.spacing_mut().slider_rail_height = 6.;
                ui.visuals_mut().selection.bg_fill = theme::palette().primary;
                let widgets = &mut ui.visuals_mut().widgets;
                widgets.inactive.bg_fill = theme::palette().line;
                for state in [
                    &mut widgets.inactive,
                    &mut widgets.hovered,
                    &mut widgets.active,
                ] {
                    state.fg_stroke = egui::Stroke::new(
                        3.,
                        if settings.muted {
                            theme::palette().muted
                        } else {
                            theme::palette().accent
                        },
                    );
                }
                if ui
                    .add(
                        Slider::new(&mut settings.volume, 0..=100)
                            .handle_shape(egui::style::HandleShape::Circle)
                            .show_value(false)
                            .trailing_fill(!settings.muted),
                    )
                    .accessible_name("Notification volume")
                    .changed()
                {
                    settings.muted = false;
                }
                let value = if settings.muted {
                    "Muted".to_owned()
                } else {
                    format!("{}%", settings.volume)
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(value)
                            .size(13.5)
                            .color(theme::palette().nav_text),
                    );
                });
            });
            if self.unavailable && !busy {
                ui.colored_label(
                    theme::palette().danger,
                    "Couldn’t play the sound. Check your audio output and try Preview again.",
                );
            }
        });
        ui.add_space(6.);
        dialog::section(ui, "Play a sound for");
        settings::group(ui, |ui| {
            for (icon, name, flag) in [
                ("bell", "Reminders", &mut settings.reminders),
                ("circle-exclamation-point", "Errors", &mut settings.errors),
                ("circle-check", "Confirmations", &mut settings.confirmations),
            ] {
                ui.horizontal(|ui| {
                    ui.add(theme::icon(ui, Icon::Glyph(icon), 17.).tint(theme::palette().muted));
                    if settings::toggle(ui, name, *flag) {
                        *flag = !*flag;
                    }
                });
            }
        });
    }
}
