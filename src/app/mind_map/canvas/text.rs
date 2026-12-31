//! Shape each label at a fixed resolution for the display. Varying the font
//! size on each pinch tick creates a new set of glyphs in the font atlas.
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, Galley, Painter, Pos2, emath::TSTransform, text::LayoutJob,
};

#[derive(Clone, Copy)]
pub(super) struct TextScale {
    raster: f32,
    scale: f32,
}

impl TextScale {
    pub fn new(painter: &Painter, zoom: f32) -> Self {
        // Keep enough detail for enlarged labels without doubling the cost on
        // high-DPI displays. Only a DPI change requires a new raster size.
        let raster = 2. / painter.pixels_per_point().clamp(1., 2.);
        Self {
            raster,
            scale: zoom / raster,
        }
    }

    pub fn layout(self, painter: &Painter, mut job: LayoutJob) -> Arc<Galley> {
        // Widths arrive in screen points. Snap away subpixel error from the
        // map -> screen -> layout conversion so the same job hits egui's cache.
        let width = job.wrap.max_width / self.scale;
        job.wrap.max_width = (width * 4.).round() * 0.25;
        for section in &mut job.sections {
            section.format.font_id.size *= self.raster;
            if let Some(height) = &mut section.format.line_height {
                *height *= self.raster;
            }
        }
        painter.layout_job(job)
    }

    pub fn draw(
        self,
        painter: &Painter,
        at: Pos2,
        anchor: Align2,
        galley: Arc<Galley>,
        color: Color32,
    ) {
        let top_left = anchor.anchor_size(at, galley.size() * self.scale).min;
        // Transform the finished vertices, keeping the screen-space clip and
        // pointer targets. Transforming the galley itself would deep-copy it.
        let index = painter.add(egui::Shape::galley(Pos2::ZERO, galley, color));
        painter.ctx().graphics_mut(|g| {
            g.entry(painter.layer_id()).mutate_shape(index, |shape| {
                shape.transform_after_tessellation = TSTransform {
                    scaling: self.scale,
                    translation: top_left.to_vec2(),
                };
            });
        });
    }
}
