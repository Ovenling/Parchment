//! A maple leaf rolls about its midrib. The side lobes fold forward as a
//! gust catches them, then settle at slightly different rates.
use super::super::{HONEY, Region, Scene, breeze, envelope};
use eframe::egui::{Color32, Pos2, Vec2, vec2};

const SCARLET: Color32 = Color32::from_rgb(192, 41, 20);
const AMBER: Color32 = Color32::from_rgb(235, 127, 18);
const RUSSET: Color32 = Color32::from_rgb(151, 51, 23);

impl Scene {
    pub(super) fn maple(&mut self, region: Region, lively: bool) {
        let lanes = match region {
            Region::Ai => {
                let pulse =
                    0.16 + 0.048 * (self.time * 2.14).cos() + 0.022 * (self.time * 4.3).sin();
                let light = self.at(0.626, 0.702);
                self.halo(light, self.rect.size() * vec2(0.134, 0.089), HONEY, pulse);
                2
            }
            Region::Sidebar => 3,
            _ => 5,
        };
        let layers = if lively { 4 } else { 2 };
        let time = self.time;
        for i in 0..layers * lanes {
            let n = i as f32;
            let lane = ((i % lanes) as f32 + 0.5) / lanes as f32;
            let depth = (i / lanes) as f32 / (layers - 1) as f32;
            let duration = 19.3 - depth * 4.6 + 2.1 * (lane * 12.).sin();
            let u = (0.21 + time / duration + 0.618 * n).fract();
            let gust = breeze(time, lane);
            let flutter = 2.47 * n + u * (11. + 3. * depth) + 0.48 * gust;
            let swing = flutter.sin();
            // The broadside of the leaf brakes its descent and swings out.
            // Each reversal turns the blade nearly edge-on.
            let (x, y) = match region {
                // Release the leaves below the canopy and let them settle
                // before they reach the sleeping fox.
                Region::Sidebar => (0.31 + 0.61 * lane, 0.169 + 0.455 * u),
                Region::Ai => (0.122 + 0.71 * lane, 0.159 + 0.614 * u),
                _ => (lane, 0.024 + 0.938 * u),
            };
            let x = x + 0.18 * (0.5 - u) + 0.057 * swing + 0.019 * gust;
            let y = y - 0.022 * (flutter * 2.).sin();
            let size = (6.6 + 5.6 * depth + 1.7 * n.cos()) * self.scale;
            let root = self.at(x, y);
            if !self.visible(root, 1.6 * size) {
                continue;
            }
            let axis = Vec2::angled(n * 1.97 + 0.36 * flutter + 0.81 * swing + 0.24 * gust);
            let roll = flutter + 0.52 * (flutter * 1.56).cos();
            let color = [SCARLET, AMBER, RUSSET, SCARLET, AMBER, SCARLET][i % 6];
            let alpha = envelope(u) * (0.69 + 0.26 * depth);
            self.maple_leaf(root, axis * size, roll, color, alpha);
        }
    }

    fn maple_leaf(&mut self, root: Pos2, axis: Vec2, roll: f32, tint: Color32, alpha: f32) {
        let (lift, face) = roll.sin_cos();
        let across = axis.rot90();
        let gold = Color32::from_rgb(255, 200, 65);
        let shade = Color32::from_rgb(110, 32, 14);
        let blade = tint.lerp_to_gamma(gold, 0.19 - 0.16 * face);
        let vein = gold.gamma_multiply(alpha * 0.72);
        let stem = shade.gamma_multiply(alpha);
        self.ribbon(5, |v| {
            let p = root - axis * (0.74 * v) + across * (0.135 * v * v * lift);
            (p, across.normalized() * (1.12 - 0.47 * v), stem)
        });
        for i in -3_i32..=3 {
            let n = i as f32;
            let length = [1.21, 1.05, 0.81, 0.45][i.unsigned_abs() as usize];
            let (s, c) = (n * 0.615).sin_cos();
            let direction = vec2(c, s);
            let fold = 0.163 * (roll - n * 0.47).sin();
            let point = |u: f32, w: f32| {
                let v = (direction * u + direction.rot90() * w) * length;
                root + axis * (v.x + 0.078 * lift * v.y) + across * (v.y * face + fold * u * u)
            };
            let ochre = blade.lerp_to_gamma(gold, 0.13 + 0.12 * lift);
            let dark = blade.lerp_to_gamma(shade, 0.34 + fold);
            let colors = [dark, ochre].map(|c| c.gamma_multiply(alpha));
            // Sawtooth edges taper to a long point on each of the seven lobes.
            let widths = [0.045, 0.106, 0.158, 0.116, 0.166, 0.101, 0.113, 0.049, 0.];
            self.strip(8, colors, |v| {
                let w = widths[(v * 8.) as usize];
                [point(v, -w), point(v, w)]
            });
            if i.abs() < 2 {
                self.ribbon(4, |v| {
                    let normal = (axis * s - across * (c * face)).normalized();
                    (point(v * 0.87, 0.), normal * (1. - 0.59 * v), vein)
                });
            }
        }
    }
}
