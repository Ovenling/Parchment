//! One normalized viewport for the two images. Keep the slider in screen
//! space so inspecting an edge at high zoom never moves the split off screen.
use eframe::egui::{
    self, Align2, Button, Color32, CursorIcon, FontId, PointerButton, Rect, Sense, Stroke,
    TextureHandle, Ui, Vec2, pos2, vec2,
};
use parchment_core::widgets::compare::State;

use super::{Event, FileSlot};
use crate::{
    editor::widget_texture,
    model::Attachment,
    theme::{self, Icon},
};

#[derive(Clone, Copy)]
enum Gesture {
    Slide,
    Pan(Vec2),
}

pub(super) trait CompareUi {
    fn set_zoom(&mut self, zoom: f32);
    fn set_pan(&mut self, p: Vec2);
    fn destination(&self, frame: Rect, image: Vec2) -> Rect;
    fn show(
        &mut self,
        ui: &mut Ui,
        before: Option<&Attachment>,
        after: Option<&Attachment>,
    ) -> Option<Event>;
}

impl CompareUi for State {
    fn set_zoom(&mut self, zoom: f32) {
        let old = self.zoom;
        self.zoom = zoom.clamp(1.0, 8.0);
        self.set_pan(Vec2::from(self.pan) * (self.zoom / old));
    }

    fn set_pan(&mut self, p: Vec2) {
        let edge = Vec2::splat((self.zoom - 1.0) * 0.5);
        self.pan = p.clamp(-edge, edge).into();
    }

    fn destination(&self, frame: Rect, image: Vec2) -> Rect {
        let fit = (frame.width() / image.x).min(frame.height() / image.y);
        Rect::from_center_size(
            frame.center() + Vec2::from(self.pan) * frame.size(),
            image * fit * self.zoom,
        )
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        before: Option<&Attachment>,
        after: Option<&Attachment>,
    ) -> Option<Event> {
        let mut action = None;
        let width = ui.available_width().max(1.0);
        let empty = before.is_none() && after.is_none();
        // Empty halves are themselves file pickers. Once an image is present,
        // keep both file names accessible even at the extremes of the slider.
        if !empty || !(0.23..=0.77).contains(&self.split) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for (side, slot, file) in [
                    ("Before", FileSlot::Image, before),
                    ("After", FileSlot::SecondImage, after),
                ] {
                    let label =
                        file.map_or_else(|| side.to_owned(), |f| format!("{side} · {}", f.name));
                    let image = theme::icon(
                        ui,
                        if file.is_some() {
                            Icon::Image
                        } else {
                            Icon::Plus
                        },
                        15.0,
                    )
                    .tint(theme::palette().accent);
                    if ui
                        .add_sized(
                            [((width - 5.0) * 0.5).max(1.0), 29.0],
                            Button::new((image, egui::RichText::new(label).size(13.0))).truncate(),
                        )
                        .accessible_name(format!("Choose {side} image"))
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(file.map_or_else(
                            || format!("Choose {side} image"),
                            |f| format!("Replace {}", f.name),
                        ))
                        .clicked()
                    {
                        action = Some(Event::Pick(slot));
                    }
                }
            });
        }

        let a = before.and_then(|f| widget_texture(ui, &f.bytes));
        let b = after.and_then(|f| widget_texture(ui, &f.bytes));
        let aspect = a
            .as_ref()
            .or(b.as_ref())
            .map_or(0.5, |t| t.size_vec2().y / t.size_vec2().x);
        let height = if empty {
            (width * 0.27).clamp(112., 172.)
        } else {
            (width * aspect).clamp(140., 420.)
        };
        let size = vec2(width, height);
        let (frame, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let grip_id = response.id.with("wipe");
        let mut draft = *self;
        let mut gesture = ui.data(|d| d.get_temp::<Gesture>(grip_id));
        let divider = frame.left() + frame.width() * self.split;
        let at_fit = self.zoom <= 1.0;
        let near_split = |x: f32| at_fit || (x - divider).abs() <= 14.0;
        let pick_side = |x: f32| {
            if x < divider - 14. && before.is_none() {
                Some(FileSlot::Image)
            } else if x > divider + 14. && after.is_none() {
                Some(FileSlot::SecondImage)
            } else {
                None
            }
        };
        if response.double_clicked() {
            *self = Self::default();
            draft = *self;
        } else if response.drag_started_by(PointerButton::Primary)
            && let Some(start) = ui.input(|i| i.pointer.press_origin())
        {
            let mode = if near_split(start.x) {
                Gesture::Slide
            } else {
                Gesture::Pan(start - frame.min)
            };
            gesture = Some(mode);
            ui.data_mut(|d| d.insert_temp(grip_id, mode));
        }
        if let Some(pos) = response.interact_pointer_pos() {
            if response.clicked() && !response.double_clicked() {
                if let Some(slot) = pick_side(pos.x) {
                    action = Some(Event::Pick(slot));
                } else if near_split(pos.x) {
                    self.split = ((pos.x - frame.left()) / size.x).clamp(0.0, 1.0);
                    draft = *self;
                }
            } else if response.dragged_by(PointerButton::Primary)
                || response.drag_stopped_by(PointerButton::Primary)
            {
                match gesture {
                    Some(Gesture::Slide) => {
                        draft.split = ((pos.x - frame.left()) / size.x).clamp(0.0, 1.0)
                    }
                    Some(Gesture::Pan(origin)) => {
                        draft.set_pan(Vec2::from(self.pan) + (pos - frame.min - origin) / size)
                    }
                    None => {}
                }
                if response.drag_stopped() {
                    *self = draft;
                }
            }
        }
        if !response.dragged() {
            ui.data_mut(|d| d.remove::<Gesture>(grip_id));
        }
        if response.dragged() {
            ui.ctx()
                .set_cursor_icon(if matches!(gesture, Some(Gesture::Pan(_))) {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::ResizeHorizontal
                });
        } else if let Some(pos) = response.hover_pos() {
            ui.ctx().set_cursor_icon(if pick_side(pos.x).is_some() {
                CursorIcon::PointingHand
            } else if near_split(pos.x) {
                CursorIcon::ResizeHorizontal
            } else {
                CursorIcon::Grab
            });
        }
        let split = frame.left() + draft.split * size.x;
        let painter = ui.painter_at(frame);
        painter.rect_filled(frame, 7, theme::palette().sidebar);
        for (side, region, texture, selected) in [
            (
                "Before",
                Rect::from_min_max(frame.min, pos2(split, frame.bottom())),
                a.as_ref(),
                before.is_some(),
            ),
            (
                "After",
                Rect::from_min_max(pos2(split, frame.top()), frame.max),
                b.as_ref(),
                after.is_some(),
            ),
        ] {
            let part = painter.with_clip_rect(region);
            if let Some(texture) = texture {
                paint(
                    &part,
                    texture,
                    draft.destination(frame, texture.size_vec2()),
                );
            } else if region.width() > 54.0 {
                if selected {
                    part.text(
                        region.center(),
                        Align2::CENTER_CENTER,
                        "Loading…",
                        FontId::proportional(13.),
                        theme::palette().muted,
                    );
                    continue;
                }
                let hovered = response
                    .hover_pos()
                    .is_some_and(|p| region.contains(p) && pick_side(p.x).is_some());
                if hovered {
                    part.rect_filled(region.shrink(2.0), 5, theme::palette().tint);
                }
                let icon_rect =
                    Rect::from_center_size(region.center() - vec2(0., 12.), Vec2::splat(21.));
                theme::icon(ui, Icon::Glyph("image-plus"), 21.)
                    .tint(theme::palette().accent)
                    .paint_at(ui, icon_rect);
                let label = if region.width() > 158. {
                    format!("Choose {} image", side.to_lowercase())
                } else {
                    side.to_owned()
                };
                part.text(
                    region.center() + vec2(0., 14.),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(13.0),
                    if hovered {
                        theme::palette().ink
                    } else {
                        theme::palette().nav_text
                    },
                );
            }
        }
        painter.vline(
            split,
            frame.y_range(),
            Stroke::new(3.5, Color32::from_black_alpha(125)),
        );
        let line_color = if empty {
            theme::palette().line
        } else {
            Color32::WHITE
        };
        painter.vline(split, frame.y_range(), Stroke::new(1.5, line_color));
        let center = pos2(
            split.clamp(
                frame.left() + size.x.min(28.0) * 0.5,
                frame.right() - size.x.min(28.0) * 0.5,
            ),
            frame.center().y,
        );
        painter.circle_filled(center, 13.0, theme::palette().surface);
        painter.circle_stroke(center, 13.0, Stroke::new(1.0, line_color));
        for (icon, dx) in [(Icon::ChevronLeft, -4.5), (Icon::ChevronRight, 4.5)] {
            theme::icon(ui, icon, 13.0)
                .tint(theme::palette().ink)
                .paint_at(
                    ui,
                    Rect::from_center_size(center + vec2(dx, 0.0), Vec2::splat(13.0)),
                );
        }

        if !empty {
            super::tools(ui, |ui| {
                if super::tool(ui, Icon::Minus, "Zoom out", false, self.zoom > 1.0).clicked() {
                    self.set_zoom(self.zoom / 1.5);
                }
                ui.add_sized(
                    [48.0, 28.0],
                    egui::Label::new(
                        egui::RichText::new(format!("{:.0}%", self.zoom * 100.0)).monospace(),
                    )
                    .selectable(false),
                );
                if super::tool(ui, Icon::Plus, "Zoom in", false, self.zoom < 8.0).clicked() {
                    self.set_zoom(self.zoom * 1.5);
                }
                if super::tool(
                    ui,
                    Icon::Reset,
                    "Reset view",
                    false,
                    *self != Self::default(),
                )
                .clicked()
                {
                    *self = Self::default();
                }
                if width > 344.0 {
                    ui.add_space(5.0);
                    ui.label(
                        egui::RichText::new(if self.zoom > 1.0 {
                            "Drag either side to pan"
                        } else {
                            "Drag to compare"
                        })
                        .size(12.5)
                        .color(theme::palette().muted),
                    );
                }
            });
        }
        action
    }
}

fn paint(painter: &egui::Painter, texture: &TextureHandle, rect: Rect) {
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(egui::Pos2::ZERO, pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::{drawing::DrawingUi as _, table::TableUi as _};

    // Drive real egui hit tests. A drag previews locally and commits only once
    // at release, regardless of the number of intermediate pointer events.
    fn drag<T: Default + PartialEq + std::fmt::Debug>(
        show: impl Fn(&mut T, &mut Ui),
        table: bool,
    ) -> T {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut state = T::default();
        let render = |state: &mut T, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(360.0);
                    show(state, ui);
                },
            );
            let rect = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(r)
                        if table
                            && r.stroke.color == theme::palette().line
                            && r.rect.width() > 90.0
                            && r.rect.height() == 34.0 =>
                    {
                        Some(r.rect)
                    }
                    egui::Shape::Rect(r)
                        if !table
                            && r.fill == theme::palette().sidebar
                            && r.rect.width() > 300.0
                            && r.rect.height() > 100.0 =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("drawing region");
            output.drop_without_applying_deltas();
            rect
        };
        let region = render(&mut state, vec![]);
        let start = if table {
            region.right_center() - vec2(1.0, 0.0)
        } else {
            region.center()
        };
        let end = start + vec2(41.0, 12.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        render(&mut state, vec![egui::Event::PointerMoved(start)]);
        render(&mut state, vec![button(start, true)]);
        render(&mut state, vec![egui::Event::PointerMoved(end)]);
        assert_eq!(state, T::default());
        render(&mut state, vec![button(end, false)]);
        assert_ne!(state, T::default());
        state
    }

    #[test]
    fn slider_drag_updates_split_without_panning() {
        let after = drag(
            |s: &mut State, ui| {
                s.show(ui, None, None);
            },
            false,
        );
        assert!((after.split - (0.5 + 41.0 / 360.0)).abs() < 0.005);
        assert_eq!(after.pan, [0.0, 0.0]);
    }

    #[test]
    fn canvas_drag_commits_a_stroke() {
        drag(
            |s: &mut parchment_core::widgets::drawing::State, ui| {
                s.show(ui, None);
            },
            false,
        );
    }

    #[test]
    fn cell_border_drag_commits_a_column_width() {
        drag(parchment_core::widgets::table::State::show, true);
    }

    #[test]
    fn both_sides_share_the_same_center_and_respect_aspect() {
        let frame = Rect::from_min_size(pos2(50.0, 60.0), vec2(200.0, 100.0));
        let mut state = State::default();
        state.set_zoom(2.0);
        state.set_pan(vec2(0.25, -1.0));
        let photo = state.destination(frame, vec2(1600.0, 800.0));
        let square = state.destination(frame, Vec2::splat(300.0));
        assert_eq!(photo.center(), square.center());
        assert_eq!(photo.size(), vec2(400.0, 200.0));
        assert_eq!(square.size(), Vec2::splat(200.0));
        assert_eq!(state.pan, [0.25, -0.5]);
        state.set_zoom(1.0);
        assert_eq!(state.pan, [0.0, 0.0]);
    }
}
