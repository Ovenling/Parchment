//! Fine weather details for the alpine village, lavender fields and dunes.
mod fountain;

use super::{HONEY, Region, Scene, breeze, envelope};
use eframe::egui::{Color32, Pos2, Vec2, vec2};
use std::f32::consts::{PI, TAU};

impl Scene {
    pub(super) fn snowbound(&mut self, region: Region, lively: bool) {
        let inside = region == Region::Ai;
        if inside {
            self.steam(0.425, 0.494, 0.214, -0.13, lively);
        } else if region == Region::Editor {
            self.steam(0.734, 0.66, 0.082, 0.47, lively);
            if lively {
                self.steam(0.971, 0.593, 0.074, 0.43, lively);
            }
        }
        let count = match region {
            Region::Ai => 12,
            Region::Sidebar => 24,
            _ => 49,
        };
        let time = self.time;
        for i in 0..if lively { 2 * count } else { count } {
            let n = i as f32;
            let near = !inside && i % 8 == 3;
            let depth = if near {
                1.
            } else {
                0.19 + 0.47 * (n * 0.344).fract()
            };
            let cycle = if inside { 5.1 } else { 19. };
            let u = (n * 0.618 + time * (0.64 + depth) / cycle).fract();
            // Distribute every eighth (near) flake across the full scene.
            let lane = (n * (std::f32::consts::SQRT_2 - 1.)).fract();
            let sway = (u * 12. + n * 2.71).sin() + 0.23 * breeze(time, lane);
            let p = if inside {
                // The two panes stop at different heights above the blanket.
                let (left, right, top, height) = if i % 2 == 0 {
                    (0.531, 0.73, 0.139, 0.27)
                } else {
                    (0.828, 0.98, 0.123, 0.222)
                };
                self.at(
                    left + (right - left) * lane + 0.011 * sway,
                    top + height * u,
                )
            } else {
                self.at(lane + 0.043 * sway + 0.048 * (u - 0.5), u)
            };
            let radius = self.scale * (1.1 + 2.07 * depth);
            if !self.visible(p, if near { 2.5 * radius } else { radius }) {
                continue;
            }
            let alpha = envelope(u);
            let shadow = Color32::from_rgb(82, 136, 194).gamma_multiply(0.47 * alpha);
            let light = Color32::WHITE.gamma_multiply(0.96 * alpha);
            if near {
                self.crystal(p, radius * 2.31, n + time * 0.61, [shadow, light]);
            } else {
                self.oval(p, vec2(radius, 0.), vec2(0., radius), [light, shadow]);
            }
        }
    }

    fn crystal(&mut self, p: Pos2, size: f32, angle: f32, colors: [Color32; 2]) {
        for i in 0..6 {
            let axis = Vec2::angled(angle + i as f32 * TAU / 6.) * size;
            let cross = axis.rot90();
            self.strip(2, colors, |u| {
                let q = p + u * axis;
                [q - 0.127 * cross, q + 0.127 * cross]
            });
            for side in [-1., 1.] {
                self.ribbon(2, |u| {
                    let q = p + axis * (0.493 + 0.217 * u) + cross * (0.273 * u * side);
                    (q, (cross - axis * side) * 0.146, colors[1])
                });
            }
        }
    }

    pub(super) fn lavender(&mut self, region: Region, lively: bool) {
        let violet = Color32::from_rgb(111, 58, 170);
        let count = if lively { 12 } else { 6 };
        match region {
            Region::Sidebar => {
                // Pass above the kitten's line of sight.
                self.petals(vec2(0.618, 0.117), vec2(0.235, 0.414), 0.114, violet, count);
            }
            Region::Ai => {
                self.petals(
                    vec2(0.178, 0.253),
                    vec2(0.395, 0.317),
                    0.078,
                    violet,
                    count / 2,
                );
                self.motes(vec2(0.44, 0.414), vec2(0.353, 0.298), count);
            }
            _ => {
                // A gust carries loose florets across the rolling fields.
                self.petals(
                    vec2(0.064, 0.67),
                    vec2(0.837, 0.063),
                    0.139,
                    violet,
                    count * 2,
                );
            }
        }
    }

    // Scale and shade both faces of each petal as it rolls around a bent
    // spine. The smaller end trails as the wind lifts the broad end.
    pub(super) fn petals(
        &mut self,
        start: Vec2,
        drift: Vec2,
        spread: f32,
        tint: Color32,
        count: usize,
    ) {
        let t = self.time;
        for i in 0..count {
            let n = i as f32;
            let u = (t / (9.4 + 3.1 * (n * 2.4).cos()) + n * 0.618).fract();
            let flutter = n * 2.47 + 17. * u + 0.38 * (1.87 * t).sin();
            let tilt = n + flutter * 0.469 + flutter.sin() * 0.74;
            let roll = (1.42 * flutter).cos();
            let offset = vec2(
                0.041 * flutter.cos(),
                0.028 * flutter.sin() - 0.098 * (u * PI).sin(),
            );
            let p = self.rect.lerp_inside(
                start + u * drift + offset + drift.rot90().normalized() * spread * (n * 1.63).sin(),
            );
            if !self.visible(p, 10. * self.scale) {
                continue;
            }
            let axis = Vec2::angled(tilt) * self.scale * (4.8 + 1.71 * (n * 0.87).cos());
            let cross = axis.rot90();
            let front = tint.gamma_multiply(0.914 * envelope(u));
            let back = tint
                .lerp_to_gamma(Color32::WHITE, 0.586 + 0.21 * roll)
                .gamma_multiply(envelope(u));
            self.strip(9, [front, back], |v| {
                let arch = (PI * v).sin().max(0.);
                let center = p + axis * (2. * v - 1.) + cross * (0.238 * roll * arch);
                let width = cross * (0.08 + 0.421 * roll.abs()) * (0.67 + 0.825 * v) * arch.sqrt();
                [center - width, center + width]
            });
        }
    }

    pub(super) fn motes(&mut self, center: Vec2, range: Vec2, count: usize) {
        for i in 0..count {
            let n = i as f32;
            let age = (n * 0.381 + self.time / (7.4 + 0.484 * n)).fract();
            let phase = n * 2.19 + 4.7 * age;
            let lane = (n * 0.669).fract() * 1.78 - 0.89;
            let pos = center + range * vec2(lane + 0.11 * phase.cos(), 1. - 2. * age);
            let p = self.rect.lerp_inside(pos);
            let r = self.scale * (1.7 + 0.61 * phase.sin());
            let gold = Color32::from_rgb(214, 137, 49).gamma_multiply(envelope(age) * 0.73);
            self.oval(
                p,
                vec2(r, 0.),
                vec2(0., r),
                [gold, Color32::WHITE.gamma_multiply(envelope(age))],
            );
            self.halo(p, Vec2::splat(3.4 * r), HONEY, envelope(age) * 0.29);
        }
    }

    pub(super) fn saffron(&mut self, region: Region, lively: bool) {
        let t = self.time;
        match region {
            Region::Sidebar => {
                self.rays(vec2(0.733, 0.244), vec2(0.176, 0.699), HONEY);
                self.motes(
                    vec2(0.424, 0.498),
                    vec2(0.313, 0.235),
                    if lively { 25 } else { 11 },
                );
            }
            Region::Ai => {
                self.lamp(0.538, 0.196, HONEY);
                self.fountain(lively);
            }
            _ => {
                self.desert_flock(lively);
                for i in 0..if lively { 7 } else { 4 } {
                    let n = i as f32;
                    let u = (0.618 * n + t / (10.4 + n * 0.83)).fract();
                    let origin = self.at(1.19 - u * 1.38, 0.833 + 0.018 * n);
                    let size = self.rect.size();
                    self.ribbon(27, |v| {
                        let phase = 6. * v + n * 1.41 - 1.63 * t;
                        let p = origin
                            + vec2((v - 0.5) * 0.393, v * 0.041 - 0.031 * phase.sin()) * size;
                        let dust = Color32::from_rgb(255, 241, 182);
                        (
                            p,
                            vec2(0., size.y * (0.018 + 0.009 * phase.cos())),
                            dust.gamma_multiply(envelope(u) * envelope(v) * 0.514),
                        )
                    });
                }
                self.motes(
                    vec2(0.5, 0.881),
                    vec2(0.438, 0.095),
                    if lively { 27 } else { 12 },
                );
            }
        }
    }

    fn desert_flock(&mut self, lively: bool) {
        // Migrate toward the sunrise in a loose wedge. The wingtips lag
        // behind the shoulders for a few strokes, then settle into a glide.
        let t = self.time;
        let u = (0.29 + t / if lively { 24. } else { 36. }).fract();
        for i in 0usize..if lively { 7 } else { 4 } {
            let n = i as f32;
            let row = i.div_ceil(2) as f32;
            let side = if i % 2 == 0 { -1. } else { 1. };
            let phase = t * 0.74 - 1.31 * row + 0.6 * n;
            let x = 1.06 - 1.36 * u + row * 0.054 + 0.013 * phase.sin();
            let y = 0.471 - 0.143 * x + 0.018 * row * side + 0.016 * phase.cos();
            let p = self.at(x, y);
            let radius = (self.rect.width() * 0.015).min(29.) * (1. - 0.092 * row);
            let span = Vec2::angled(0.19 * phase.sin()) * radius;
            let up = span.rot90();
            let active = (0.46 + 0.72 * (phase * 1.66).sin()).clamp(0., 1.);
            let beat = t * (8.92 + n * 0.18) + 2.37 * n;
            let tint =
                Color32::from_rgb(104, 56, 57).gamma_multiply(envelope(u) * (0.88 - 0.09 * row));
            self.oval(p, span * 0.189, up * 0.106, [tint; 2]);
            for sign in [-1., 1.] {
                self.strip(9, [tint; 2], |v| {
                    let lift = 0.26 + 0.53 * active * (beat - v * 0.78).cos();
                    let q = p
                        + span * sign * v * lift.cos()
                        + up * (lift.sin() * v + 0.137 * (PI * v).sin());
                    [q, q - up * (0.168 * (1. - v * v))]
                });
            }
        }
    }
}
