//! Feedback is an overlay, so reporting an error never moves the tabs,
//! changes the viewport height, or steals focus from an editor.
use crate::{
    dialog,
    theme::{self, Icon},
};
use eframe::egui::{self, Align2, Color32, Id, RichText, Stroke, vec2};
use std::time::Duration;

const LIFETIME: f64 = 4.5;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Success,
    Error,
    Unsaved,
    Step { editor: Id, index: usize },
}

pub(crate) struct Notice {
    kind: Kind,
    title: String,
    detail: String,
    expires: Option<f64>,
    sound_taken: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Response {
    Keep,
    Close,
    Retry,
    SaveCopy,
}

impl Notice {
    pub fn error(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            kind: Kind::Error,
            title: title.into(),
            detail: detail.into(),
            expires: None,
            sound_taken: false,
        }
    }

    pub fn success(title: &str, detail: impl Into<String>) -> Self {
        Self {
            kind: Kind::Success,
            ..Self::error(title, detail)
        }
    }

    pub fn unsaved(detail: String) -> Self {
        Self {
            kind: Kind::Unsaved,
            ..Self::error("Changes haven’t been saved", detail)
        }
    }

    pub fn step(editor: Id, index: usize, title: String, detail: String) -> Self {
        Self {
            kind: Kind::Step { editor, index },
            ..Self::error(title, detail)
        }
    }

    pub fn is_step(&self) -> bool {
        matches!(self.kind, Kind::Step { .. })
    }

    fn obscured(ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.top_modal_layer().is_some()) || egui::Popup::is_any_open(ctx)
    }

    /// Return the success/error sound once, when the message can be seen.
    /// Keep this state on the notice so a repaint or popup cannot replay it.
    pub fn take_sound(&mut self, ctx: &egui::Context) -> Option<bool> {
        if self.sound_taken || Self::obscured(ctx) {
            return None;
        }
        self.sound_taken = true;
        Some(self.kind == Kind::Success)
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Response {
        if Self::obscured(ctx) {
            return Response::Keep;
        }
        let success = self.kind == Kind::Success;
        let now = ctx.input(|i| i.time);
        #[cfg(any(target_os = "linux", windows))]
        if success && !theme::phone(ctx) {
            if self.expires.is_none() {
                let message = if self.detail.is_empty() {
                    self.title.clone()
                } else {
                    format!("{} · {}", self.title, self.detail)
                };
                ovenling_ui::toast(ctx, &message, ovenling_ui::Severity::Success);
                self.expires = Some(now + 3.5);
            }
            return if now >= self.expires.unwrap_or(now) {
                Response::Close
            } else {
                Response::Keep
            };
        }
        if success && now >= *self.expires.get_or_insert(now + LIFETIME) {
            return Response::Close;
        }

        let (accent, glyph) = match self.kind {
            Kind::Success => (theme::palette().success, "circle-check"),
            Kind::Error => (theme::palette().danger, "circle-exclamation-point"),
            Kind::Unsaved => (theme::palette().danger, "save-off"),
            Kind::Step { .. } => (theme::palette().warning, "workflow"),
        };
        let phone = theme::phone(ctx);
        let anchor = if phone {
            Align2::CENTER_BOTTOM
        } else {
            Align2::RIGHT_BOTTOM
        };
        let mut space = ctx.content_rect().shrink(if phone { 10. } else { 18. });
        space.max.y -= theme::navigation_height(ctx);
        let frame = dialog::frame().inner_margin(0).stroke(Stroke::new(
            1.,
            theme::palette().line.lerp_to_gamma(accent, 0.16),
        ));
        let limit = if success && self.detail.is_empty() {
            288.
        } else {
            376.
        };
        let width = space.width().min(limit);
        let action = matches!(self.kind, Kind::Unsaved | Kind::Step { .. });
        let touch = theme::touch(ctx);
        let button = if touch { dialog::TOUCH_SIZE } else { 32. };
        // Reserve room for the top reminder, the navigation bar and any
        // recovery controls. Scroll the message only, never its actions.
        let footer = if action { button + 16. } else { 0. };
        let text_height = (space.height() - 120. - footer - 22.).clamp(42., 116.);
        let panel = egui::Area::new(Id::unique("workspace-notice"))
            .constrain_to(space)
            .anchor(anchor, egui::Vec2::ZERO)
            .role(if success {
                egui::Role::Status
            } else {
                egui::Role::Alert
            })
            .accessible_name(&self.title)
            .order(egui::Order::Foreground)
            .movable(false)
            .default_width(width)
            .show(ctx, |ui| {
                frame
                    .show(ui, |ui| {
                        ui.set_width((width - frame.total_margin().sum().x).max(1.));
                        ui.spacing_mut().item_spacing.y = 0.;
                        let dismissed = egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(12, 10))
                            .show(ui, |ui| self.message(ui, accent, glyph, text_height))
                            .inner;
                        if dismissed {
                            Response::Close
                        } else if action {
                            self.actions(ui, button)
                        } else {
                            Response::Keep
                        }
                    })
                    .inner
            });
        if let Some(expires) = &mut self.expires {
            if ctx
                .pointer_hover_pos()
                .is_some_and(|pos| panel.response.rect.contains(pos))
            {
                *expires = now + LIFETIME;
            }
            ctx.request_repaint_after(Duration::from_secs_f64((*expires - now).max(0.)));
        }
        if panel.inner != Response::Keep {
            ctx.request_repaint();
        }
        panel.inner
    }

    fn message(
        &self,
        ui: &mut egui::Ui,
        accent: Color32,
        glyph: &'static str,
        height: f32,
    ) -> bool {
        let dismissible = self.kind != Kind::Unsaved;
        let close = if theme::touch(ui.ctx()) {
            dialog::TOUCH_SIZE
        } else {
            dialog::ICON_BUTTON_SIZE
        };
        let line = close.max(38.);
        ui.spacing_mut().item_spacing.x = 10.;
        ui.horizontal_top(|ui| {
            let (slot, _) = ui.allocate_exact_size(vec2(34., line), egui::Sense::hover());
            let badge = egui::Rect::from_center_size(slot.center(), egui::Vec2::splat(34.));
            ui.painter()
                .rect_filled(badge, 9, accent.linear_multiply(0.12));
            theme::icon(ui, Icon::Glyph(glyph), 19.)
                .tint(accent)
                .paint_at(ui, badge.shrink(7.5));
            let width = ui.available_width() - if dismissible { close + 10. } else { 0. };
            ui.vertical(|ui| {
                ui.set_width(width.max(1.));
                ui.set_max_height(height);
                ui.spacing_mut().item_spacing.y = 3.;
                ui.spacing_mut().scroll.floating_allocated_width = 8.;
                egui::ScrollArea::vertical()
                    .id_salt(("message", &self.title, &self.detail))
                    .max_height(height)
                    .min_scrolled_height(0.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add_space(if self.detail.is_empty() {
                            (line - 18.) * 0.5
                        } else {
                            1.
                        });
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.title)
                                    .font(theme::bold(14.5))
                                    .color(theme::palette().ink),
                            )
                            .wrap()
                            .selectable(false),
                        );
                        if !self.detail.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&self.detail)
                                        .size(13.5)
                                        .color(theme::palette().muted),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        }
                    });
            });
            dismissible
                && ui
                    .vertical(|ui| {
                        ui.add_space((line - close) * 0.5);
                        dialog::touch_icon_button(ui, Icon::X, "Dismiss notification", true)
                            .clicked()
                    })
                    .inner
        })
        .inner
    }

    fn actions(&self, ui: &mut egui::Ui, height: f32) -> Response {
        let frame = egui::Frame::new()
            .fill(theme::palette().inspector)
            .corner_radius(egui::CornerRadius {
                sw: 11,
                se: 11,
                ..Default::default()
            })
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), height),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let (label, icon) = if self.kind == Kind::Unsaved {
                            ("Retry save", Icon::RefreshCw)
                        } else {
                            ("Edit step", Icon::Pencil)
                        };
                        let primary = egui::Button::new((
                            theme::icon(ui, icon, 15.).tint(theme::palette().on_primary),
                            RichText::new(label)
                                .size(13.5)
                                .color(theme::palette().on_primary),
                        ))
                        .fill(theme::palette().primary)
                        .min_size(vec2(104., height));
                        if ui.add(primary).accessible_name(label).clicked() {
                            if let Kind::Step { editor, index } = self.kind {
                                ui.data_mut(|d| d.insert_temp(editor.with("review"), index));
                                return Response::Close;
                            }
                            return Response::Retry;
                        }
                        if self.kind == Kind::Unsaved
                            && ui
                                .add(egui::Button::new("Save copy…").min_size(vec2(100., height)))
                                .clicked()
                        {
                            return Response::SaveCopy;
                        }
                        Response::Keep
                    },
                )
                .inner
            });
        ui.painter().hline(
            frame.response.rect.x_range(),
            frame.response.rect.top(),
            Stroke::new(1., theme::palette().line),
        );
        frame.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2, RawInput, Rect};

    #[test]
    fn sound_waits_for_the_foreground_and_only_fires_once_per_notice() {
        let ctx = egui::Context::default();
        let mut error = Notice::error("Import failed", "Unreadable file");
        egui::Popup::open_id(&ctx, Id::unique("options"));
        assert_eq!(error.take_sound(&ctx), None);
        egui::Popup::close_all(&ctx);
        ctx.run_ui(Default::default(), |_| {
            egui::Modal::new(Id::unique("settings")).show(&ctx, |_| {});
        })
        .drop_without_applying_deltas();
        assert_eq!(error.take_sound(&ctx), None);
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas();
        assert_eq!(error.take_sound(&ctx), Some(false));
        assert_eq!(error.take_sound(&ctx), None);
        let mut success = Notice::success("Saved", "");
        assert_eq!(success.take_sound(&ctx), Some(true));
        assert_eq!(success.take_sound(&ctx), None);
    }

    #[test]
    fn short_screen_keeps_recovery_controls_visible_and_clickable() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(320., 300.));
        let detail = "The workspace could not be written. ".repeat(40);
        let editor = Id::unique("action-editor");
        for (mut notice, label, expected) in [
            (
                Notice::unsaved(detail.clone()),
                "Retry save",
                Response::Retry,
            ),
            (
                Notice::unsaved(detail.clone()),
                "Save copy…",
                Response::SaveCopy,
            ),
            (
                Notice::step(editor, 3, "Failed step".into(), detail.clone()),
                "Edit step",
                Response::Close,
            ),
            (
                Notice::error("Import failed", &detail),
                "Dismiss notification",
                Response::Close,
            ),
        ] {
            let mut frame = |events| {
                let mut result = Response::Keep;
                let output = ctx.run_ui(
                    RawInput {
                        events,
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |_| result = notice.show(&ctx),
                );
                let bounds = output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .find_map(|(_, n)| (n.label() == Some(label)).then(|| n.bounds()).flatten());
                output.drop_without_applying_deltas();
                (result, bounds)
            };
            frame(vec![]);
            frame(vec![]);
            let rect = frame(vec![]).1.unwrap_or_else(|| panic!("Missing {label}"));
            assert!(rect.x0 >= 0. && rect.x1 <= 320., "{label} {rect:?}");
            assert!(rect.y0 >= 120. && rect.y1 <= 254., "{label} {rect:?}");
            assert!(rect.height() >= 40., "{label} {rect:?}");
            let pos = egui::pos2(
                ((rect.x0 + rect.x1) / 2.) as f32,
                ((rect.y0 + rect.y1) / 2.) as f32,
            );
            let press = |pressed| Event::PointerButton {
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
                pos,
                pressed,
            };
            frame(vec![Event::PointerMoved(pos), press(true)]);
            assert!(frame(vec![press(false)]).0 == expected, "{label}");
        }
        assert_eq!(
            ctx.data(|d| d.get_temp::<usize>(editor.with("review"))),
            Some(3)
        );
    }

    #[test]
    fn errors_float_inside_the_viewport_without_displacing_content_or_timing_out() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(324., 280.));
        let mut error = Notice::error("Couldn’t open file", "A long message. ".repeat(80));
        for time in [0., 0.1, 10.] {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    let content = ui.available_rect_before_wrap();
                    assert!(error.show(&ctx) == Response::Keep);
                    assert_eq!(content, ui.available_rect_before_wrap());
                },
            )
            .drop_without_applying_deltas();
        }
        let rect = ctx
            .memory(|m| m.area_rect(Id::unique("workspace-notice")))
            .unwrap();
        assert!(screen.contains_rect(rect), "{rect:?} in {screen:?}");
        assert!(rect.bottom() <= screen.bottom() - theme::navigation_height(&ctx));
        assert!(rect.top() > screen.center().y - 30.0);
    }

    #[test]
    fn success_confirmation_expires_but_saving_errors_keep_their_recovery_actions() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut saved = Notice::success("File saved", "notes.md");
        let mut unsaved = Notice::unsaved("Read-only workspace".into());
        for (time, notice, expected) in [
            (0., &mut saved, Response::Keep),
            (10., &mut unsaved, Response::Keep),
        ] {
            ctx.run_ui(
                RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |_| {
                    assert!(notice.show(&ctx) == expected);
                },
            )
            .drop_without_applying_deltas();
        }
        ctx.run_ui(
            RawInput {
                time: Some(11.),
                ..Default::default()
            },
            |_| {
                assert!(saved.show(&ctx) == Response::Close);
            },
        )
        .drop_without_applying_deltas();
    }
}
