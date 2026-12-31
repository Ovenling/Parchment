//! Shared easing and insertion marker for draggable lists. Targets are in list coordinates.
use eframe::egui::{Pos2, Rect, Stroke, Ui, pos2};

#[derive(Clone, Copy)]
pub(crate) struct Guide {
    pub(crate) from: Rect,
    pub(crate) to: Rect,
    pub(crate) started: f64,
}

pub(crate) fn duration(ui: &Ui) -> f32 {
    #[cfg(any(target_os = "linux", windows))]
    {
        ovenling_ui::motion_duration(ui)
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        ui.style().animation_time
    }
}

pub(crate) fn progress(now: f64, start: f64, duration: f32) -> f32 {
    if duration <= 0. {
        return 1.;
    }
    let t = ((now - start) as f32 / duration).clamp(0., 1.);
    1. - (1. - t).powi(3)
}

impl Guide {
    pub(crate) fn sample(&mut self, target: Rect, now: f64, duration: f32) -> Rect {
        let rect = self
            .from
            .lerp_towards(&self.to, progress(now, self.started, duration));
        if self.to != target {
            self.from = rect;
            self.to = target;
            self.started = now;
        }
        if duration <= 0. { target } else { rect }
    }
}

pub(crate) fn line(guide: &mut Option<Guide>, ui: &Ui, origin: Pos2, target: Rect, alpha: f32) {
    let now = ui.input(|i| i.time);
    let duration = duration(ui).min(0.095);
    let guide = guide.get_or_insert(Guide {
        from: target,
        to: target,
        started: now,
    });
    let shown = guide.sample(target, now, duration);
    if shown != target {
        ui.ctx().request_repaint();
    }
    let clip = ui.clip_rect();
    if clip.height() < 6. {
        return;
    }
    let rect = shown.translate(origin.to_vec2());
    let y = rect.top().clamp(clip.top() + 3., clip.bottom() - 3.);
    let x = rect.left() + 3.;
    let color = super::palette().accent.linear_multiply(alpha);
    ui.painter()
        .hline(x..=rect.right() - 1., y, Stroke::new(2., color));
    ui.painter().circle_filled(pos2(x, y), 3., color);
}
