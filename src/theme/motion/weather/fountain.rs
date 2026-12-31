//! Glints follow the existing Saffron water in the painting's pixels.
//! Keep the jet, bowl and basin stationary, even on a wide crop of chat.
use super::{Color32, Scene, Vec2, envelope, vec2};

const SIZE: Vec2 = vec2(461., 801.);

// Each path is a quadratic in elapsed fall time. The jet spills out from
// its crest with no vertical speed. Below the bowl, the four thin streams
// already have some downward speed as they run over the lip.
const STREAMS: [[Vec2; 3]; 6] = [
    [vec2(265., 463.), vec2(257.8, 463.), vec2(256.5, 500.)],
    [vec2(265., 463.), vec2(272.3, 463.), vec2(273.7, 500.)],
    [vec2(221., 508.), vec2(221.8, 516.), vec2(222., 550.)],
    [vec2(238.7, 508.), vec2(239.5, 515.), vec2(239.7, 550.)],
    [vec2(291.9, 508.), vec2(291.3, 516.), vec2(290.7, 549.)],
    [vec2(309.3, 507.), vec2(310., 516.), vec2(310.3, 550.)],
];

impl Scene {
    pub(super) fn fountain(&mut self, lively: bool) {
        let origin = self.rect.min;
        let scale = self.rect.size() / SIZE;
        let strength = if lively { 0.69 } else { 0.44 };
        let t = self.time;
        let light = Color32::from_rgb(238, 255, 252);
        for (i, [a, b, c]) in STREAMS.into_iter().enumerate() {
            let n = i as f32;
            let period = 0.87 + 0.13 * (n * 2.41).sin();
            // Leave a gap between highlights. Both modes have the same
            // gravity, with fewer reflections per second in Subtle.
            let cycle = period * if lively { 1. } else { 1.61 };
            let age = (t + 0.373 * n).rem_euclid(cycle) / 0.48 - 0.21;
            self.ribbon(24, |u| {
                let left = a + (b - a) * u;
                let right = b + (c - b) * u;
                let p = left + (right - left) * u;
                let normal = (right - left).rot90().normalized() * (1.21 - 0.32 * u);
                let glint = (1. - ((u - age) / 0.19).powi(2)).max(0.).powi(2);
                let shine = envelope(u) * strength * glint;
                (
                    origin + p * scale,
                    normal * scale,
                    light.gamma_multiply(shine),
                )
            });
        }

        // Short broken highlights along the painted waterline, either side
        // of the central pedestal and clear of the glazed rim.
        for (i, (x, y, half)) in [
            (207., 554., 7.),
            (223., 550., 5.),
            (233., 557., 9.),
            (293., 551., 6.),
            (309., 556., 10.),
            (326., 553., 5.),
        ]
        .into_iter()
        .enumerate()
        {
            let n = i as f32;
            let phase = (3.7 + 0.42 * n) * t + 2.49 * n;
            self.ribbon(10, |u| {
                let p = vec2(x + half * (2. * u - 1.), y + 0.43 * (5. * u + n).sin());
                let flash = (0.5 + 0.5 * (phase - 4.1 * u).cos()).powi(2);
                let shine = envelope(u) * strength * flash * 0.77;
                (
                    origin + p * scale,
                    vec2(0., 1.19 * scale.y),
                    light.gamma_multiply(shine),
                )
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rect, pos2};

    #[test]
    fn jet_highlight_accelerates_after_leaving_the_crest() {
        let rect = Rect::from_min_size(pos2(0., 0.), SIZE);
        for lively in [false, true] {
            let [a, b, c] = [0.22, 0.34, 0.46].map(|t| {
                let mut art = Scene::new(rect, t);
                art.fountain(lively);
                art.mesh
                    .vertices
                    .iter()
                    .filter(|v| v.pos.y < 502. && v.pos.x < 265. && v.color.a() > 0)
                    .max_by_key(|v| v.color.a())
                    .unwrap()
                    .pos
                    .y
            });
            assert!(a < b && b - a < c - b);
        }
    }

    #[test]
    fn glints_stay_on_the_painted_water_and_leave_the_stone_still() {
        for lively in [false, true] {
            let rect = Rect::from_min_size(pos2(-131., -219.), SIZE * 1.65);
            let frame = |t| {
                let mut art = Scene::new(rect, t);
                art.fountain(lively);
                art.mesh
            };
            let start = frame(0.);
            let mut changes = [false; 3];
            for tick in 1..=48 {
                let mesh = frame(tick as f32 / 30.);
                assert_eq!(mesh.vertices.len(), start.vertices.len());
                for (v, initial) in mesh.vertices.iter().zip(&start.vertices) {
                    assert_eq!(v.pos, initial.pos);
                    let p = (v.pos - rect.min) / 1.65;
                    let zone = if p.y < 504. {
                        assert!((254.0..276.0).contains(&p.x));
                        0
                    } else if p.y < 548. {
                        assert!(
                            [221.5, 239.3, 291.2, 310.]
                                .iter()
                                .any(|x| (p.x - x).abs() < 2.)
                        );
                        1
                    } else {
                        assert!((198.0..245.0).contains(&p.x) || (285.0..333.0).contains(&p.x));
                        assert!(p.y < 560.);
                        2
                    };
                    changes[zone] |= v.color != initial.color;
                }
            }
            assert_eq!(changes, [true; 3]);
        }
    }
}
