//! Page editors publish cloned page bodies in pane order. Collect an insertion
//! target in the UI and apply it after all bodies have been written back.
use super::transfer::{self, Position};
use crate::{
    model::{Block, Id, Page, Workspace},
    theme,
};
use eframe::egui::{
    self, CursorIcon, DragAndDrop, PointerButton, Rect, Response, Stroke, Ui, vec2,
};

struct Drag {
    block: Id,
    label: String,
}

#[derive(Clone, Copy)]
struct Destination {
    body: Id,
    at: Position,
}

fn target_key() -> egui::Id {
    egui::Id::unique("block-drop-target")
}

pub(super) fn start(gutter: &Response, block: &Block) {
    if !gutter.drag_started_by(PointerButton::Primary) {
        return;
    }
    let mut label = block
        .text
        .runs
        .iter()
        .flat_map(|r| r.text.chars())
        .take_while(|c| *c != '\n')
        .take(48)
        .collect::<String>();
    if label.trim().is_empty() {
        label = if let Some(file) = &block.attachment {
            file.name.clone()
        } else if let Some(widget) = &block.widget {
            widget.kind().label().into()
        } else {
            "Move block".into()
        };
    }
    gutter.dnd_set_drag_payload(Drag {
        block: block.id,
        label,
    });
}

// Children finish rendering before their enclosing layout. Only the innermost
// editor under the pointer should draw a line and accept the block.
fn claim(ui: &Ui, body: Id, at: Position) -> bool {
    ui.data_mut(|d| {
        if d.get_temp::<Destination>(target_key()).is_some() {
            return false;
        }
        d.insert_temp(target_key(), Destination { body, at });
        true
    })
}

pub(super) struct Landing {
    y: f32,
    next: Option<(Id, f32)>,
    nested: bool,
}

impl Landing {
    pub fn new(ui: &Ui, depth: usize) -> Option<Self> {
        if !ui.is_enabled() || !DragAndDrop::has_payload_of_type::<Drag>(ui.ctx()) {
            return None;
        }
        let mut region = ui.clip_rect();
        if depth != 0 {
            region.min.y = region.min.y.max(ui.next_widget_position().y);
            region.min.x = region.min.x.max(ui.max_rect().left() - 18.);
            region.max.x = region.max.x.min(ui.max_rect().right());
        }
        if !ui.rect_contains_pointer(region) {
            return None;
        }
        let pos = ui
            .ctx()
            .layer_transform_from_global(ui.layer_id())
            .unwrap_or_default()
            * ui.ctx().pointer_interact_pos()?;
        if depth == 0 && !ui.input(|i| i.pointer.primary_released()) {
            let delta = if pos.y < region.top() + 25. {
                1.
            } else if pos.y > region.bottom() - 25. {
                -1.
            } else {
                0.
            };
            if delta != 0. {
                let speed = ui.input(|i| i.stable_dt.min(0.05)) * 380.;
                ui.scroll_with_delta(vec2(0., speed * delta));
                ui.ctx().request_repaint();
            }
        }
        Some(Self {
            y: pos.y,
            next: None,
            nested: depth != 0,
        })
    }

    pub fn row(&mut self, id: Id, row: Rect) {
        if self.next.is_none() && self.y <= row.center().y {
            self.next = Some((id, row.top()));
        }
    }

    pub fn finish(self, ui: &Ui, page: &Page, below: Rect, last: f32) {
        if (self.nested && self.y > below.bottom()) || page.locked {
            return;
        }
        let at_end = page
            .blocks
            .last()
            .map_or(Position::End, |b| Position::EndAfter(b.id));
        let (at, y) = self
            .next
            .map_or((at_end, last), |(id, top)| (Position::Before(id), top));
        if !claim(ui, page.id, at) {
            return;
        }
        let area = ui.clip_rect().intersect(ui.max_rect().union(ui.min_rect()));
        if area.width() < 8. || area.height() < 6. {
            return;
        }
        let y = y.clamp(area.top() + 3., area.bottom() - 3.);
        let start = egui::pos2(area.left() + 3., y);
        ui.painter().hline(
            start.x..=area.right() - 1.,
            y,
            Stroke::new(2., theme::palette().accent),
        );
        ui.painter()
            .circle_filled(start, 3., theme::palette().accent);
    }
}

/// Dropping on a page shortcut appends, without opening or replacing any tab.
pub(crate) fn page_target(ui: &Ui, response: &Response, w: &Workspace, id: Id) {
    if response.dnd_hover_payload::<Drag>().is_none()
        || !w
            .pages
            .get(&id)
            .is_some_and(|p| !p.locked && !w.is_hidden(id))
        || !claim(ui, id, Position::End)
    {
        return;
    }
    ui.painter().rect(
        response.rect,
        6,
        theme::palette().accent.linear_multiply(0.14),
        Stroke::new(1., theme::palette().accent),
        egui::StrokeKind::Inside,
    );
}

pub(crate) fn finish(ctx: &egui::Context, w: &mut Workspace) -> anyhow::Result<()> {
    let destination = ctx.data_mut(|d| {
        let target = d.get_temp::<Destination>(target_key());
        d.remove::<Destination>(target_key());
        target
    });
    let Some(drag) = DragAndDrop::payload::<Drag>(ctx) else {
        return Ok(());
    };
    if ctx.input(|i| i.pointer.primary_released()) {
        DragAndDrop::clear_payload(ctx);
        if let Some(target) = destination {
            ctx.request_repaint();
            transfer::drop_block(w, drag.block, target.body, target.at)?;
        }
    } else if let Some(pos) = ctx.pointer_interact_pos() {
        ctx.set_cursor_icon(if destination.is_some() {
            CursorIcon::Grabbing
        } else {
            CursorIcon::NotAllowed
        });
        let paint = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, target_key()));
        let mut job = egui::text::LayoutJob::simple_singleline(
            drag.label.clone(),
            egui::FontId::proportional(14.),
            theme::palette().ink,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(208.);
        let text = paint.layout_job(job);
        let size = text.size() + vec2(20., 12.);
        let origin = (pos + vec2(14., 16.)).min(ctx.content_rect().max - size);
        let rect = Rect::from_min_size(origin, size);
        paint.rect(
            rect,
            6,
            theme::palette().surface,
            Stroke::new(1., theme::palette().control_outline),
            egui::StrokeKind::Inside,
        );
        paint.galley(origin + vec2(10., 6.), text, theme::palette().ink);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        editor::Editor,
        model::{BlockKind, RichText},
    };
    use egui::{Event, Pos2, pos2};

    fn pointer(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn shortcut_appends_only_to_unlocked_pages() {
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let src = w.add_page("Draft", None);
        let dst = w.add_page("Archive", None);
        w.pages.get_mut(&dst).unwrap().blocks[0].text = RichText::from_plain("Earlier");
        w.pages.get_mut(&src).unwrap().blocks[0].text = RichText::from_plain("Later");
        let moving = w.pages[&src].blocks[0].clone();
        let frame = |w: &mut Workspace, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let button = ui.add_sized([145., 31.], egui::Button::new("Archive"));
                    page_target(ui, &button, w, dst);
                    finish(&ctx, w).unwrap();
                },
            )
            .drop_without_applying_deltas();
        };
        frame(&mut w, vec![]);
        let from = pos2(256., 200.);
        let to = pos2(20., 14.);
        for locked in [true, false] {
            w.pages.get_mut(&dst).unwrap().locked = locked;
            frame(&mut w, vec![Event::PointerMoved(from), pointer(from, true)]);
            DragAndDrop::set_payload(
                &ctx,
                Drag {
                    block: moving.id,
                    label: "Later".into(),
                },
            );
            frame(&mut w, vec![Event::PointerMoved(to)]);
            frame(&mut w, vec![pointer(to, false)]);
            assert_eq!(w.pages[&dst].blocks.len(), if locked { 1 } else { 2 });
            if locked {
                assert_eq!(w.pages[&src].blocks[0], moving);
            }
        }
        assert_eq!(w.pages[&dst].blocks[1], moving);
    }

    #[test]
    fn drag_handle_moves_a_block_to_the_other_pane_only_on_release() {
        let mut w = Workspace::default();
        let from = w.add_page("A", None);
        let to = w.add_page("B", None);
        w.pages.get_mut(&from).unwrap().blocks[0].text = RichText::from_plain("Drag me");
        w.pages.get_mut(&to).unwrap().blocks[0].text = RichText::from_plain("Target");
        let anchor = w.pages[&to].blocks[0].id;
        let moving = w.pages[&from].blocks[0].clone();
        let mut editors = [Editor::default(), Editor::default()];
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut frame = |w: &mut Workspace, events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 450.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    for (slot, id) in [from, to].into_iter().enumerate() {
                        let left = slot as f32 * 400.;
                        let mut pane = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(
                            Rect::from_min_size(pos2(left + 40., 40.), vec2(320., 380.)),
                        ));
                        pane.shrink_clip_rect(Rect::from_min_size(
                            pos2(left, 10.),
                            vec2(396., 410.),
                        ));
                        let mut page = w.pages[&id].clone();
                        editors[slot].show(&mut pane, &mut page, &[], false, |_, _| {});
                        w.pages.insert(id, page);
                    }
                    finish(&ctx, w).unwrap();
                },
            )
            .drop_without_applying_deltas();
        };
        let start = pos2(29., 51.);
        let end = pos2(500., 43.);
        frame(&mut w, vec![]);
        frame(&mut w, vec![Event::PointerMoved(start)]);
        frame(&mut w, vec![pointer(start, true)]);
        frame(&mut w, vec![Event::PointerMoved(start + vec2(26., 3.))]);
        assert!(DragAndDrop::has_payload_of_type::<Drag>(&ctx));
        frame(&mut w, vec![Event::PointerMoved(end)]);
        assert_eq!(w.pages[&from].blocks[0], moving);
        frame(&mut w, vec![pointer(end, false)]);
        assert_eq!(w.pages[&from].blocks[0].kind, BlockKind::Paragraph);
        assert!(w.pages[&from].blocks[0].text.is_empty());
        assert_eq!(w.pages[&to].blocks[0], moving);
        assert_eq!(w.pages[&to].blocks[1].id, anchor);
        assert!(!DragAndDrop::has_payload_of_type::<Drag>(&ctx));
    }
}
