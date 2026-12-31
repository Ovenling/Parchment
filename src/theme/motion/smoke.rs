//! Smoke rises in expanding eddies, catching the warm sunset in Ember
//! and the cooler moonlight in Aurora.
use super::{Scene, Theme};
use eframe::egui::{Color32, Vec2, vec2};
use std::f32::consts::TAU;

impl Scene {
    pub(super) fn chimney(&mut self, theme: Theme, lively: bool) {
        let (source, height, wind, tint) = match theme {
            Theme::Ember => (
                self.at(856. / 1048., 384. / 793.),
                0.177,
                0.68,
                Color32::from_rgb(255, 237, 212),
            ),
            Theme::Aurora => (
                self.at(964. / 1088., 516. / 793.),
                0.115,
                0.36,
                Color32::from_rgb(177, 201, 223),
            ),
            _ => return,
        };
        let h = self.rect.height() * height;
        let t = self.time * if lively { 0.185 } else { 0.124 };
        // Let the gust propagate up the column. The mouth stays fixed
        // while the wind gradually overtakes the rising hot air.
        let center = |u: f32| {
            let a = 11. * u - 8.0 * t;
            let gust = 0.119 * (5. * t - 2.7 * u).sin() + 0.086 * (a + 0.48 * a.sin()).sin();
            let dx = wind * u.powf(1.47) + gust * u + 0.036 * (24. * u - 13. * t).sin() * u.sqrt();
            source + h * vec2(dx, -u)
        };
        for i in 0..32 {
            let u = (t + i as f32 / 32.).fract();
            let eddy = 16. * u - t * 11.;
            let radius = h * (0.032 + 0.17 * u) * (1. + 0.15 * eddy.sin());
            let opacity = (u * 38.).min(1.) * (1. - u).powf(1.65) * 0.49;
            let p = center(u);
            // A denser core and soft, curling outer lobes merge as the
            // plume cools. Smoothly taper both ends before recycling.
            let j = self.mesh.vertices.len() as u32;
            self.mesh.colored_vertex(p, tint.gamma_multiply(opacity));
            for k in 0..12 {
                let angle = k as f32 * TAU / 12.;
                let r = radius
                    * (1. + 0.21 * (3. * angle + eddy).cos() + 0.12 * (5. * angle - eddy).sin());
                let offset = Vec2::angled(angle) * r;
                self.mesh.colored_vertex(p + offset, Color32::TRANSPARENT);
                self.mesh.add_triangle(j, j + k + 1, j + (k + 1) % 12 + 1);
            }
        }
    }
}
