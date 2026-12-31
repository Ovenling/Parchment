//! Transitions live in the pane, never in the gallery's document state.
use super::*;
use crate::theme::reorder::{self, Guide};
use egui::{Pos2, TextureHandle};
use std::sync::Arc;

fn fraction(ui: &Ui, started: f64, limit: f32) -> f32 {
    let t = reorder::progress(
        ui.input(|i| i.time),
        started,
        reorder::duration(ui).min(limit),
    );
    if t < 1. {
        ui.ctx().request_repaint();
    }
    t
}

#[derive(Clone, Copy)]
pub(super) struct Zoom {
    pub item: Id,
    source: Rect,
    crop: bool,
    started: f64,
}

impl Zoom {
    pub fn new(ui: &Ui, item: &Item, source: Rect, crop: bool) -> Self {
        Self {
            item: item.id,
            source,
            crop,
            started: ui.input(|i| i.time),
        }
    }

    pub fn progress(self, ui: &Ui, item: &Item) -> f32 {
        if self.item == item.id {
            fraction(ui, self.started, 0.22)
        } else {
            1.
        }
    }

    pub fn paint(
        self,
        ui: &Ui,
        rect: Rect,
        texture: Option<&TextureHandle>,
        playback: bool,
        t: f32,
    ) {
        let Some(texture) = texture else { return };
        let size = texture.size_vec2();
        let (start, uv) = placement(size, self.source, self.crop);
        let end = if playback {
            Rect::from_center_size(rect.center(), size * (rect.size() / size).min_elem())
        } else {
            placement(size, rect, false).0
        };
        let target = start.lerp_towards(&end, t);
        // Interpolate the uncropped image size too: the original crop
        // opens up as it grows, without stretching the subject.
        let whole = egui::lerp(start.size() / uv.size()..=end.size(), t);
        let visible = Rect::from_center_size(pos2(0.5, 0.5), target.size() / whole);
        if !playback {
            ui.painter().rect_filled(
                self.source.lerp_towards(&rect, t),
                7,
                theme::palette().sidebar,
            );
        }
        egui::Image::new(texture)
            .uv(visible)
            .corner_radius(7)
            .paint_at(ui, target);
    }
}

#[derive(Clone)]
enum Change {
    Removed {
        item: Arc<Item>,
        index: usize,
        thumb: Rect,
    },
    Moved {
        from: usize,
        to: usize,
        release: Option<Vec2>,
    },
}

#[derive(Clone, Default)]
pub(super) struct EditMotion {
    pub guide: Option<Guide>,
    change: Option<Change>,
    started: f64,
    stride: f32,
    remaining: f32,
}

impl EditMotion {
    pub fn advance(&mut self, ui: &Ui, images: &[Item]) {
        let Some(change) = &self.change else { return };
        let undone = matches!(change, Change::Removed { item, .. } if images.iter().any(|i| i.id == item.id));
        self.remaining = 1. - fraction(ui, self.started, 0.18);
        if undone || self.remaining <= 0. {
            *self = Self::default();
        }
    }

    fn start(&mut self, ui: &Ui, stride: f32, change: Change) {
        if reorder::duration(ui) > 0. {
            self.started = ui.input(|i| i.time);
            self.stride = stride;
            self.change = Some(change);
        }
        ui.ctx().request_repaint();
    }

    pub fn remove(&mut self, ui: &Ui, item: Item, index: usize, stride: f32, thumb: Rect) {
        self.guide = None;
        self.start(
            ui,
            stride,
            Change::Removed {
                item: Arc::new(item),
                index,
                thumb,
            },
        );
    }

    pub fn land(&mut self, ui: &Ui, from: usize, to: usize, stride: f32, release: Option<Vec2>) {
        self.start(ui, stride, Change::Moved { from, to, release });
    }

    pub fn empty(&self, ui: &mut Ui) -> bool {
        if !matches!(self.change, Some(Change::Removed { .. })) {
            return false;
        }
        // Crossfade the last thumbnail into the empty gallery instead of
        // collapsing the list to zero and then popping the drop target in.
        let mut ghost = ui.new_child(UiBuilder::new());
        self.gap(&mut ghost, 0);
        ui.scope(|ui| {
            ui.multiply_opacity(1. - self.remaining);
            ui.disable();
            empty_target(ui);
        });
        true
    }

    // The item is already removed. Paint an inert copy in the collapsing
    // slot so undo, saving or leaving the page needn't wait for a timer.
    pub fn gap(&self, ui: &mut Ui, slot: usize) {
        let Some(Change::Removed { item, index, thumb }) = &self.change else {
            return;
        };
        if slot != *index {
            return;
        }
        let height = self.stride * self.remaining;
        let p = ui.next_widget_position();
        let mut ghost = ui.new_child(
            UiBuilder::new().max_rect(Rect::from_min_size(p, vec2(ui.available_width(), height))),
        );
        ghost.multiply_opacity(self.remaining);
        let center = p + vec2(thumb.center().x, thumb.center().y * self.remaining);
        photo(
            &ghost,
            item,
            Rect::from_center_size(center, thumb.size() * self.remaining.sqrt()),
            true,
        );
        ui.add_space(height);
    }

    // Reserve the final layout immediately, independent of the moving row.
    pub fn row(&self, ui: &mut Ui, index: usize, id: Id, draw: impl FnOnce(&mut Ui)) -> Rect {
        let mut offset = Vec2::ZERO;
        let mut builder = UiBuilder::new().id_salt(id);
        if let Some(Change::Moved { from, to, release }) = self.change {
            if index == to && release.is_none() {
                let parent = ui.layer_id();
                let layer =
                    egui::LayerId::new(parent.order, ui.make_persistent_id("gallery-landing"));
                ui.ctx().set_sublayer(parent, layer);
                builder = builder.layer_id(layer);
                offset.y = (from as f32 - to as f32) * self.stride;
            } else if index != to && (from.min(to)..=from.max(to)).contains(&index) {
                offset.y = if from < to { self.stride } else { -self.stride };
            }
        }
        offset *= self.remaining;
        let mut row =
            ui.new_child(builder.max_rect(ui.available_rect_before_wrap().translate(offset)));
        draw(&mut row);
        let slot = row.min_rect().translate(-offset);
        ui.advance_cursor_after_rect(slot);
        slot
    }

    pub fn thumbnail(&self, ui: &mut Ui, item: &Item, index: usize, rect: Rect, dragging: bool) {
        if dragging {
            let mut dim = ui.new_child(UiBuilder::new().max_rect(rect));
            dim.multiply_opacity(0.28);
            photo(&dim, item, rect, true);
        } else if let Some(Change::Moved {
            to,
            release: Some(offset),
            ..
        }) = self.change
            && index == to
        {
            // Only the lifted thumbnail follows the pointer back to its
            // column. Leave the caption and action buttons in their slots.
            let parent = ui.layer_id();
            let layer =
                egui::LayerId::new(parent.order, ui.make_persistent_id("thumbnail-landing"));
            ui.ctx().set_sublayer(parent, layer);
            lifted(
                ui,
                item,
                layer,
                rect.center() + offset * self.remaining,
                rect.size(),
                self.remaining,
            );
        } else {
            photo(ui, item, rect, true);
        }
    }

    pub fn fade_guide(&mut self, ui: &Ui, origin: Pos2) {
        if let Some(guide) = self.guide
            && matches!(self.change, Some(Change::Moved { .. }))
        {
            reorder::line(&mut self.guide, ui, origin, guide.to, self.remaining.sqrt());
        } else {
            self.guide = None;
        }
    }
}

pub(super) fn dragging(ui: &mut Ui, drag: &Drag, item: &Item, pointer: Pos2, size: Vec2) {
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    let layer = egui::LayerId::new(egui::Order::Tooltip, drag.gallery.with("lift"));
    let t = if reorder::duration(ui) > 0. {
        fraction(ui, drag.started, 0.095)
    } else {
        0.
    };
    lifted(ui, item, layer, pointer, size, t);
}

fn lifted(ui: &mut Ui, item: &Item, layer: egui::LayerId, pointer: Pos2, size: Vec2, t: f32) {
    let rect = Rect::from_center_size(pointer, size * (1. + 0.2 * t));
    let mut floating = ui.new_child(UiBuilder::new().layer_id(layer).max_rect(rect));
    if layer.order == egui::Order::Tooltip {
        floating.set_clip_rect(ui.ctx().content_rect());
    }
    floating.painter().rect_filled(
        rect.expand(2.),
        9,
        theme::palette()
            .accent
            .gamma_multiply(if layer.order == egui::Order::Tooltip {
                1.
            } else {
                t
            }),
    );
    photo(&floating, item, rect, true);
}
