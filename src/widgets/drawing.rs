//! Retain vector geometry in coordinates relative to the canvas or image.
//! Store only completed marks so a full pen stroke is one undo step.
use super::{Event, FileSlot};
use crate::{
    editor::widget_texture,
    model::Attachment,
    theme::{self, Icon},
};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, Painter, PointerButton, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2, vec2,
};
use parchment_core::widgets::drawing::{Mark, State, Tool};

#[derive(Clone)]
struct Pen {
    tool: Tool,
    color: [u8; 3],
    weight: f32,
    draft: Option<Mark>,
    text: String,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            tool: Tool::Pen,
            color: [135, 177, 255],
            weight: 3.0,
            draft: None,
            text: String::new(),
        }
    }
}

fn relative(rect: Rect, pos: Pos2) -> [f32; 2] {
    ((rect.clamp(pos) - rect.min) / rect.size()).into()
}

impl Pen {
    fn start(&self, point: [f32; 2]) -> Mark {
        Mark {
            tool: self.tool,
            points: vec![point],
            color: self.color,
            weight: self.weight,
            // Text still in the pen's input is a draft until placed.
            label: if self.tool == Tool::Text {
                self.text.clone()
            } else {
                String::new()
            },
        }
    }

    fn controls(
        &mut self,
        ui: &mut Ui,
        file: Option<&Attachment>,
        marks: &mut Vec<Mark>,
    ) -> Option<Event> {
        let mut event = None;
        super::tools(ui, |ui| {
            for (tool, glyph, name) in [
                (Tool::Pen, "pencil", "Freehand"),
                (Tool::Arrow, "arrow-up-right", "Arrow"),
                (Tool::Box, "square", "Rectangle"),
                (Tool::Oval, "circle", "Ellipse"),
                (Tool::Text, "type", "Text"),
            ] {
                if super::tool(ui, Icon::Glyph(glyph), name, tool == self.tool, true).clicked() {
                    self.tool = tool;
                    self.draft = None;
                }
            }
            // Wrap by tool group before a narrow pane separates an action
            // from its neighbours or leaves a divider on a line by itself.
            if ui.available_size_before_wrap().x < 112.0 {
                ui.end_row();
            } else {
                ui.separator();
            }
            #[cfg(any(target_os = "linux", windows))]
            {
                let [r, g, b] = self.color;
                let mut color = [r, g, b, 255];
                if ovenling_ui::color(ui, &mut color)
                    .on_hover_text("Ink color")
                    .changed()
                {
                    self.color = [color[0], color[1], color[2]];
                }
            }
            #[cfg(not(any(target_os = "linux", windows)))]
            ui.color_edit_button_srgb(&mut self.color)
                .on_hover_text("Ink color");
            let weight = ui
                .add(
                    egui::DragValue::new(&mut self.weight)
                        .range(1.0..=12.0)
                        .speed(0.1)
                        .fixed_decimals(0)
                        .suffix(" px"),
                )
                .on_hover_text("Stroke width");
            crate::editor::block_field(&weight);
            if ui.available_size_before_wrap().x < 108.0 {
                ui.end_row();
            } else {
                ui.separator();
            }
            let upload = file.map_or_else(
                || "Annotate an image".to_owned(),
                |f| format!("Replace {}", f.name),
            );
            if super::tool(ui, Icon::Glyph("image-plus"), &upload, false, true).clicked() {
                event = Some(Event::Pick(FileSlot::Image));
            }
            if super::tool(ui, Icon::Undo, "Remove last mark", false, !marks.is_empty()).clicked() {
                marks.pop();
            }
            if super::tool(ui, Icon::Eraser, "Clear drawing", false, !marks.is_empty()).clicked() {
                marks.clear();
            }
        });
        if self.tool == Tool::Text {
            let field = ui.add(
                theme::search_field(&mut self.text, "Enter text, then click to place it…")
                    .margin(egui::Margin::symmetric(8, 6))
                    .desired_width(f32::INFINITY),
            );
            crate::editor::block_field(&field);
        }
        event
    }
}

trait MarkUi {
    fn update(&mut self, point: [f32; 2], rect: Rect);
    fn paint(&self, painter: &Painter, rect: Rect);
}

impl MarkUi for Mark {
    fn update(&mut self, point: [f32; 2], rect: Rect) {
        if self.tool == Tool::Pen {
            if self
                .points
                .last()
                .is_none_or(|&p| rect.lerp_inside(p).distance(rect.lerp_inside(point)) > 0.8)
            {
                self.points.push(point);
            }
        } else if self.points.len() > 1 {
            self.points[1] = point;
        } else {
            self.points.push(point);
        }
    }

    fn paint(&self, painter: &Painter, rect: Rect) {
        let Some(&start) = self.points.first() else {
            return;
        };
        let start = rect.lerp_inside(start);
        let [r, g, b] = self.color;
        let color = Color32::from_rgb(r, g, b);
        let scale = (rect.width() / 540.0).clamp(0.5, 2.0);
        let stroke = Stroke::new((self.weight * scale).max(1.0), color);
        if self.tool == Tool::Text {
            painter.text(
                start,
                Align2::LEFT_CENTER,
                &self.label,
                FontId::proportional((14.0 + self.weight) * scale),
                color,
            );
            return;
        }
        if self.points.len() == 1 {
            painter.circle_filled(start, stroke.width * 0.5, color);
            return;
        }
        let end = rect.lerp_inside(self.points[1]);
        let shape = Rect::from_two_pos(start, end);
        match self.tool {
            Tool::Pen => {
                painter.add(Shape::line(
                    self.points.iter().map(|&p| rect.lerp_inside(p)).collect(),
                    stroke,
                ));
            }
            Tool::Arrow => {
                painter.line_segment([start, end], stroke);
                let v = end - start;
                let head = v.normalized() * (stroke.width * 4.5).min(v.length() * 0.4);
                for sign in [-0.47, 0.47] {
                    painter.line_segment([end, end - head + head.rot90() * sign], stroke);
                }
            }
            Tool::Box => {
                painter.rect_stroke(shape, 2, stroke, StrokeKind::Middle);
            }
            Tool::Oval if shape.is_positive() => {
                painter.add(Shape::ellipse_stroke(
                    shape.center(),
                    shape.size() * 0.5,
                    stroke,
                ));
            }
            _ => {}
        }
    }
}

pub(super) trait DrawingUi {
    fn show(&mut self, ui: &mut Ui, file: Option<&Attachment>) -> Option<Event>;
}

impl DrawingUi for State {
    fn show(&mut self, ui: &mut Ui, file: Option<&Attachment>) -> Option<Event> {
        let id = ui.make_persistent_id("drawing-pen");
        let mut pen = ui
            .data_mut(|d| d.remove_temp::<Pen>(id))
            .unwrap_or_default();
        let action = pen.controls(ui, file, &mut self.marks);
        let image = file.and_then(|file| widget_texture(ui, &file.bytes));
        let width = ui.available_width().max(1.0);
        let height = image.as_ref().map_or_else(
            || (width * 0.5).clamp(140.0, 335.0),
            |texture| (width * texture.size_vec2().y / texture.size_vec2().x).clamp(140.0, 520.0),
        );
        let size = vec2(width, height);
        let (frame, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let painter = ui.painter_at(frame);
        painter.rect_filled(frame, 7, theme::palette().sidebar);
        let rect = if let Some(texture) = image {
            let fit = (size.x / texture.size_vec2().x).min(size.y / texture.size_vec2().y);
            let dest = Rect::from_center_size(frame.center(), texture.size_vec2() * fit);
            painter.image(
                texture.id(),
                dest,
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            dest
        } else {
            if file.is_some() {
                egui::Spinner::new().paint_at(
                    ui,
                    Rect::from_center_size(frame.center(), Vec2::splat(20.0)),
                );
            } else {
                for x in (14..size.x as usize).step_by(20) {
                    for y in (14..size.y as usize).step_by(20) {
                        painter.circle_filled(
                            frame.min + vec2(x as f32, y as f32),
                            0.85,
                            theme::palette().line,
                        );
                    }
                }
            }
            frame
        };
        if response.hovered() || response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if response.drag_started_by(PointerButton::Primary)
            && pen.tool != Tool::Text
            && let Some(start) = ui
                .input(|i| i.pointer.press_origin())
                .filter(|&p| rect.contains(p))
        {
            pen.draft = Some(pen.start(relative(rect, start)));
        }
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            pen.draft = None;
        }
        if let Some(pos) = response.interact_pointer_pos() {
            let p = relative(rect, pos);
            if response.clicked()
                && rect.contains(pos)
                && (pen.tool == Tool::Pen
                    || (pen.tool == Tool::Text && !pen.text.trim().is_empty()))
            {
                self.marks.push(pen.start(p));
            } else if let Some(mark) = &mut pen.draft {
                mark.update(p, rect);
            }
        }
        if response.drag_stopped_by(PointerButton::Primary)
            && let Some(mark) = pen.draft.take()
        {
            self.marks.push(mark);
        }
        if !response.dragged() {
            pen.draft = None;
        }
        let painter = painter.with_clip_rect(rect);
        for mark in self.marks.iter().chain(pen.draft.iter()) {
            mark.paint(&painter, rect);
        }
        if pen.tool == Tool::Text
            && !pen.text.is_empty()
            && let Some(pos) = response.hover_pos().filter(|&p| rect.contains(p))
        {
            pen.start(relative(rect, pos)).paint(&painter, rect);
        }
        ui.data_mut(|d| d.insert_temp(id, pen));
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotations_use_image_coordinates_and_persist_text() {
        let r = Rect::from_min_size(egui::pos2(20.0, 30.0), vec2(200.0, 100.0));
        let mut pen = Pen {
            tool: Tool::Arrow,
            text: "unplaced label".into(),
            ..Default::default()
        };
        let mut mark = pen.start(relative(r, r.center()));
        assert!(mark.label.is_empty());
        mark.update(relative(r, r.max), r);
        mark.update(relative(r, r.right_center()), r);
        assert_eq!(mark.points, vec![[0.5, 0.5], [1.0, 0.5]]);
        pen.tool = Tool::Text;
        pen.text = "Detail".into();
        let state = State {
            marks: vec![mark, pen.start([0.4, 0.7])],
        };
        let copy: State = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(copy, state);
        assert_eq!(copy.search_text(), "Detail");
    }
}
