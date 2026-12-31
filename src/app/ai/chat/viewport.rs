//! Prefix offsets for variable-height messages. Offscreen heights are
//! estimates until they enter the margin, including after a width change.
//! Keep the previous estimates on resize so we don't lose the reading spot.
use super::*;

#[derive(Default)]
pub(in crate::app::ai) struct TranscriptRows {
    offsets: Vec<f32>,
    pub(super) trailing: f32,
}

impl TranscriptRows {
    /// Return whether the streaming reply or retry button is near the view.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        viewport: Rect,
        count: usize,
        mut draw: impl FnMut(&mut Ui, usize),
    ) -> bool {
        const MARGIN: f32 = 128.;
        if count == 0 {
            self.offsets.clear();
            return true;
        }
        let offsets = &mut self.offsets;
        if offsets.is_empty() || offsets.len() > count + 1 {
            offsets.clear();
            offsets.push(0.);
        }
        while offsets.len() <= count {
            offsets.push(offsets.last().unwrap() + 96.);
        }
        let at = |y| {
            offsets
                .partition_point(|p| *p <= y)
                .saturating_sub(1)
                .min(count - 1)
        };
        let anchor = at(viewport.top());
        let start = at(viewport.top() - MARGIN);
        let anchor_y = offsets[anchor];
        let spacing = ui.spacing().item_spacing.y;
        let bottom = offsets[count] + self.trailing - spacing;
        let pinned = viewport.bottom() >= bottom - 1.;
        let origin = ui.cursor().top();
        ui.add_space(offsets[start]);
        ui.skip_ahead_auto_ids(start);
        let mut end = start;
        let mut delta = 0.;
        while end < count
            && (end <= anchor || ui.cursor().top() - origin < viewport.bottom() + MARGIN)
        {
            ui.push_id(end, |ui| draw(ui, end));
            end += 1;
            let y = ui.cursor().top() - origin;
            delta = y - offsets[end];
            offsets[end] = y;
        }
        if delta != 0. {
            for y in &mut offsets[end + 1..] {
                *y += delta;
            }
            ui.ctx().request_repaint();
        }
        // A newly measured message just above the viewport may have grown.
        // Keep the first visible message stationary for a reader scrolling
        // through history. Let egui control the live, bottom-pinned case.
        let adjustment = anchor_y - offsets[anchor];
        if !pinned && adjustment.abs() > 0.5 {
            ui.scroll_with_delta_animation(
                vec2(0., adjustment),
                egui::style::ScrollAnimation::none(),
            );
        }
        if end < count || offsets[count] > viewport.bottom() + MARGIN {
            ui.set_min_height(offsets[count] + self.trailing - spacing);
            false
        } else {
            true
        }
    }
}

#[test]
fn large_transcripts_measure_only_nearby_rows_and_keep_the_tail_reachable() {
    let ctx = egui::Context::default();
    let mut rows = TranscriptRows::default();
    let draw = |rows: &mut TranscriptRows, top: f32, count, height| {
        let mut visible = Vec::new();
        let mut tail = false;
        ctx.run_ui(Default::default(), |ui| {
            visible.clear();
            let viewport = Rect::from_min_size(egui::pos2(0., top), vec2(400., 600.));
            tail = rows.show(ui, viewport, count, |ui, i| {
                visible.push(i);
                ui.allocate_space(vec2(100., height));
            });
        })
        .drop_without_applying_deltas();
        assert!(visible.len() < 35);
        assert!(rows.offsets.windows(2).all(|pair| pair[0] < pair[1]));
        (visible, tail)
    };
    let (first, tail) = draw(&mut rows, 0., 1_000, 56.);
    assert!(first.contains(&0) && !tail);
    let top = rows.offsets[452];
    let (middle, tail) = draw(&mut rows, top, 1_000, 56.);
    assert!(middle.contains(&452) && !tail);
    let end = rows.offsets[1_000] - 600.;
    let (last, tail) = draw(&mut rows, end, 1_000, 56.);
    assert!(last.contains(&999) && tail);
    let (short, tail) = draw(&mut rows, 0., 2, 120.);
    assert_eq!(short, [0, 1]);
    assert!(tail);
}
