use super::Scene;
use eframe::egui::{Color32, Pos2, Vec2, vec2};
use std::f32::consts::PI;

// Hover point, flight range and wing radius in the original meadow. The
// foreground poppies are 130–150 pixels across. Keep their butterflies at
// the same depth, with a smaller one over the flowers across the path.
const MEADOW_SIZE: Vec2 = vec2(1123., 793.);
const MEADOW: [(Vec2, Vec2, f32); 3] = [
    (vec2(782., 582.), vec2(38., -101.), 34.),
    (vec2(442., 626.), vec2(54., -80.), 13.),
    (vec2(994., 580.), vec2(37., -107.), 37.),
];
const HARE: [(Vec2, Vec2, f32); 1] = [(vec2(283., 278.), vec2(47., -82.), 39.)];

impl Scene {
    pub(super) fn butterflies(&mut self, meadow: bool, lively: bool) {
        // Follow a flower head for a moment before lifting off. Keep the
        // sidebar butterfly close to the hare's gaze even on tall displays.
        let (size, paths) = if meadow {
            (MEADOW_SIZE, &MEADOW[..])
        } else {
            (vec2(400., 793.), &HARE[..])
        };
        let paths = if lively { paths } else { &paths[..1] };
        let reach = if lively { 1. } else { 0.34 };
        // Scale with the uncropped painting, including on wide screens.
        let scale = self.rect.size() / size;
        for (i, &(anchor, range, radius)) in paths.iter().enumerate() {
            let n = i as f32;
            let t = self.time * (0.54 + n * 0.1) + n * 4.59;
            let breeze = (1.26 * t).cos() + 0.24 * (3.24 * t).sin();
            let lift = (0.5 + 0.5 * (t * 1.71).sin()).powi(2);
            let drift = vec2(breeze, lift - 0.35) * reach;
            let center = self.rect.min + (anchor + drift * range) * scale;
            let radius = radius * scale.min_elem();
            let bob = vec2((3.1 * t).cos(), (4.7 * t).sin()) * radius * 0.14;
            let tilt = -0.38 + 0.28 * (2.1 * t).cos() + 0.29 * reach * (1.26 * t).sin();
            let beat = self.time * (9.6 + n) + 1.4 * (3. * t).sin() + n * 3.5;
            let flap = 0.5 + 0.5 * beat.cos();
            let fold = 0.24 + (0.46 + lift * 0.45) * flap * if lively { 1. } else { 0.69 };
            self.monarch(center + bob, radius, tilt, fold, 0.24 * (2.7 * t).sin());
        }
    }

    fn monarch(&mut self, p: Pos2, radius: f32, tilt: f32, fold: f32, bank: f32) {
        if !self.visible(p, 2. * radius) {
            return;
        }
        let right = Vec2::angled(tilt) * radius;
        let down = -right.rot90();
        let ink = Color32::from_rgb(61, 40, 32);
        let edge = Color32::from_rgb(95, 53, 25);
        let cream = Color32::from_rgb(255, 248, 203);
        let large = radius > 14.;
        for side in [-1., 1.] {
            // A second, shorter lobe trails each forewing. Project the
            // dihedral angle onto the page, including a slight forward lean.
            let hinge = |a: f32| right * (side * a.cos()) - down * (0.24 * a.sin());
            for hind in [true, false] {
                let angle = fold + side * bank - if hind { 0.09 } else { 0. };
                let span = hinge(angle);
                let shade = (angle.sin() * 0.27).abs();
                let amber = Color32::from_rgb(255, 184, 46).lerp_to_gamma(edge, shade);
                let red = Color32::from_rgb(239, 105, 22).lerp_to_gamma(edge, shade);
                // Taper both the root and the tip. The two curves define
                // the margins of the wing at any distance from the body.
                let point = |v: f32, across: f32| {
                    let arc = (v * PI).sin().max(0.);
                    let (reach, y, width) = if hind {
                        (0.805, 0.105 + 0.225 * v + 0.098 * arc, 0.381 * arc.sqrt())
                    } else {
                        (
                            1.085,
                            -0.13 - 0.644 * v * v,
                            0.429 * arc.sqrt() * (0.76 + 0.51 * v),
                        )
                    };
                    p + span * (v * reach) + down * (y + width * across)
                };
                self.strip(13, [ink, edge], |v| [point(v, -1.), point(v, 1.)]);
                // Amber cells separated by tapered brown veins.
                let cells = if large { 4 } else { 2 };
                for j in 0..cells {
                    let h = 1.79 / cells as f32;
                    let y = -0.895 + h * (j as f32 + 0.5);
                    let end = if hind { 0.86 } else { 0.787 } - 0.052 * y;
                    self.strip(8, [red, amber], |v| {
                        let w = h * 0.469 * (v * PI).sin().max(0.).powf(0.23);
                        let u = 0.074 + end * v;
                        [point(u, y - w), point(u, y + w)]
                    });
                }
                if large {
                    for i in 0..5 {
                        let v = 0.92 - 0.063 * i as f32;
                        let width = if hind { 0.027 } else { 0.032 };
                        self.oval(
                            point(v, if hind { 0.88 } else { -0.85 }),
                            span * width,
                            down * 0.03,
                            [cream; 2],
                        );
                    }
                }
            }
            self.ribbon(8, |v| {
                let at = p - down * (0.29 + 0.37 * v) + right * side * (0.018 + 0.169 * v * v);
                (at, right * 0.036, ink)
            });
        }
        self.oval(p + down * 0.065, right * 0.062, down * 0.436, [ink, edge]);
        self.oval(p - down * 0.308, right * 0.069, down * 0.081, [edge, ink]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rect, pos2};

    #[test]
    fn butterfly_tracks_the_poppy_scale_across_crops() {
        for time in [0., 1.5, 4.5, 7.] {
            let size_in_painting = |scale: f32| {
                let rect = Rect::from_min_size(pos2(-170., -75.), MEADOW_SIZE * scale);
                let mut scene = Scene::new(rect, time);
                scene.butterflies(true, false);
                scene.mesh.calc_bounds().size() / scale
            };
            let native = size_in_painting(1.);
            for scale in [0.45, 1.5, 2., 3.] {
                // Allow for the fixed antialiasing fringe at the wing tips.
                let delta = size_in_painting(scale) - native;
                assert!(delta.abs().max_elem() < 3., "{time}, {scale}: {delta:?}");
            }
        }
    }
}
