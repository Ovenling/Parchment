//! A drag selects text within one block. Crossing a block boundary or
//! starting in the margins selects whole blocks, including folded descendants.
use super::*;
use std::ops::Range;

impl Selection {
    pub(super) fn structural(self) -> bool {
        matches!(self.scope, SelectionScope::Blocks | SelectionScope::Page)
    }
    pub(super) fn block_range(self, page: &Page) -> Option<Range<usize>> {
        if self.scope == SelectionScope::Page {
            return Some(0..page.blocks.len());
        }
        if self.scope != SelectionScope::Blocks {
            return None;
        }
        let a = index(page, self.anchor.block)?;
        let b = index(page, self.focus.block)?;
        let last = a.max(b);
        let end = if page.blocks[last].is_collapsed() {
            edit::subtree_end(&page.blocks, last)
        } else {
            last + 1
        };
        Some(a.min(b)..end)
    }
}

fn auto_scroll(ui: &Ui, pos: egui::Pos2) {
    let viewport = ui.clip_rect();
    let delta = if pos.y < viewport.top() + 24. {
        1.
    } else if pos.y > viewport.bottom() - 24. {
        -1.
    } else {
        return;
    };
    let speed = ui.input(|i| i.stable_dt.min(0.05)) * 430.;
    ui.scroll_with_delta(vec2(0., speed * delta));
    ui.ctx().request_repaint();
}

// Include controls, embedded content and virtualized rows. While the pointer
// is between two rows, split the gap at its midpoint.
fn closest(rows: &[(Id, Rect)], y: f32) -> Option<Id> {
    let next = rows.partition_point(|(_, rect)| rect.bottom() < y);
    match rows.get(next) {
        Some((_, rect)) if next > 0 && rect.top() - y > y - rows[next - 1].1.bottom() => {
            Some(rows[next - 1].0)
        }
        Some(&(id, _)) => Some(id),
        None => rows.last().map(|r| r.0),
    }
}

impl Editor {
    pub(super) fn start_block_selection(&mut self, body: &egui::Response, block: Id) {
        self.select_blocks(block, block);
        self.dragging = true;
        body.request_focus();
        body.ctx.request_repaint();
    }

    fn select_blocks(&mut self, anchor: Id, focus: Id) {
        self.selection = Some(Selection {
            anchor: Point {
                block: anchor,
                offset: 0,
            },
            focus: Point {
                block: focus,
                offset: 0,
            },
            scope: SelectionScope::Blocks,
        });
        self.reveal = false;
        self.bookmark_draft = None;
        self.typing = None;
        self.preedit.clear();
        self.desired_x = None;
        self.slash = None;
        self.mention = None;
        self.paste_offer = None;
    }

    pub(super) fn margin_selection(
        &mut self,
        ui: &mut Ui,
        body: &egui::Response,
        rows: &[(Id, Rect)],
    ) {
        if self.layout_depth != 0 || rows.is_empty() {
            return;
        }
        let area = ui.clip_rect();
        let writing = ui.max_rect();
        let top = rows[0].1.top().max(area.top());
        let bottom = rows.last().unwrap().1.bottom().min(area.bottom());
        for (side, left, right) in [
            ("left", area.left(), writing.left() - 22.),
            ("right", writing.right() + 2., area.right() - 7.),
        ] {
            let rect = Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom));
            if !rect.is_positive() {
                continue;
            }
            let hit = ui
                .interact(rect, body.id.with(side), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::Crosshair);
            if hit.drag_started_by(egui::PointerButton::Primary)
                && let Some(pos) = hit.interact_pointer_pos()
                && let Some(anchor) = closest(rows, pos.y)
            {
                self.start_block_selection(body, anchor);
            }
        }
    }

    pub(super) fn extend_drag(
        &mut self,
        ui: &Ui,
        page: &Page,
        rows: &[Row],
        row_rects: &[(Id, Rect)],
    ) {
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        let pos = ui
            .ctx()
            .layer_transform_from_global(ui.layer_id())
            .unwrap_or_default()
            * pos;
        let (Some(selection), Some(target)) = (self.selection, closest(row_rects, pos.y)) else {
            return;
        };
        if ui.input(|i| i.pointer.primary_down()) {
            auto_scroll(ui, pos);
        }
        // Once a drag crosses a boundary, keep the original block anchor
        // even if it reverses direction or the initial row scrolls away.
        if selection.structural() || target != selection.anchor.block {
            if !selection.structural() || selection.focus.block != target {
                self.select_blocks(selection.anchor.block, target);
                ui.ctx().request_repaint();
            }
            return;
        }
        let Some(row) = rows.iter().find(|row| row.block == target) else {
            return;
        };
        let Some(i) = index(page, row.block) else {
            return;
        };
        let offset = snap(
            &page.blocks[i].text.plain(),
            row.galley.cursor_from_pos(pos - row.rect.min).index.0,
        );
        if selection.focus.offset != offset {
            self.set_point(row.block, offset, true);
            self.reveal = false;
            ui.ctx().request_repaint();
        }
    }
}
