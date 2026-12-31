//! A travelling wave of light picks out individual bulbs on the carousel,
//! Ferris wheel and ticket booth. The sky has a separate, much slower rhythm.
use super::super::{AQUA, HONEY, ROSE, Region, Scene, envelope};
use eframe::egui::{Color32, Pos2, Vec2, vec2};
use std::f32::consts::TAU;

const BULB: Color32 = Color32::from_rgb(255, 211, 112);

impl Scene {
    pub(super) fn midway(&mut self, region: Region, lively: bool) {
        // Pixel landmarks on the 802-pixel-high panels. Only small openings
        // between the carousel poles and above the ticket booth show the sky.
        let width = match region {
            Region::Sidebar => 362.,
            Region::Ai => 437.,
            _ => 1147.,
        };
        let units = self.rect.size() / vec2(width, 802.);
        let time = self.time * if lively { 2.72 } else { 1.54 };
        match region {
            Region::Sidebar => {
                self.marquee(
                    units,
                    12.,
                    time,
                    &[
                        (8., 159.),
                        (57., 149.),
                        (107., 130.),
                        (161., 115.),
                        (215., 126.),
                        (257., 149.),
                        (294., 171.),
                        (334., 174.),
                    ],
                );
                self.marquee(
                    units,
                    5.,
                    -time * 0.83,
                    &[
                        (6., 291.),
                        (34., 299.),
                        (64., 294.),
                        (100., 291.),
                        (155., 270.),
                        (184., 266.),
                        (225., 241.),
                        (254., 233.),
                        (286., 203.),
                    ],
                );
                self.glints(
                    units,
                    &[(280., 368.), (229., 524.), (185., 555.), (99., 612.)],
                    lively,
                );
                self.firework(self.at(0.895, 0.327), 22. * units.y, ROSE, 0.32, lively);
                if lively {
                    self.firework(self.at(0.434, 0.401), 15. * units.y, BULB, 0.74, false);
                }
            }
            Region::Ai => {
                self.marquee(
                    units,
                    5.,
                    time,
                    &[
                        (74., 500.),
                        (87., 493.),
                        (106., 487.),
                        (127., 484.),
                        (152., 482.),
                        (176., 477.),
                        (201., 474.),
                        (224., 472.),
                        (245., 473.),
                        (270., 476.),
                        (292., 481.),
                        (312., 484.),
                        (329., 486.),
                        (344., 490.),
                        (356., 496.),
                    ],
                );
                self.firework(self.at(0.328, 0.259), 58. * units.y, AQUA, 0.19, lively);
                if lively {
                    self.firework(self.at(0.589, 0.162), 36. * units.y, BULB, 0.57, false);
                }
            }
            _ => {
                self.firework(self.at(0.164, 0.321), 94. * units.y, BULB, 0.13, lively);
                self.firework(self.at(0.774, 0.243), 73. * units.y, ROSE, 0.63, lively);
                if lively {
                    self.firework(self.at(0.453, 0.192), 52. * units.y, HONEY, 0.31, false);
                }
                self.marquee(
                    units,
                    3.1,
                    time,
                    &[
                        (155., 683.),
                        (171., 683.),
                        (187., 681.),
                        (205., 677.),
                        (222., 671.),
                        (238., 666.),
                        (252., 661.),
                        (259., 657.),
                        (274., 650.),
                        (289., 644.),
                        (302., 634.),
                        (316., 625.),
                        (327., 616.),
                        (338., 606.),
                        (347., 598.),
                        (355., 589.),
                        (363., 576.),
                        (372., 589.),
                        (380., 598.),
                        (388., 607.),
                        (399., 615.),
                        (409., 625.),
                        (421., 636.),
                        (433., 645.),
                        (445., 654.),
                        (457., 661.),
                        (469., 668.),
                        (484., 676.),
                        (495., 678.),
                        (507., 681.),
                        (518., 682.),
                    ],
                );
                // The chase follows the perspective of the rim. Its base
                // disappears briefly behind the two brass support struts.
                let hub = self.rect.min + units * vec2(967., 559.);
                self.ribbon(112, |v| {
                    let d = Vec2::angled(TAU * v);
                    let p = hub + units * vec2(136. * d.x - 8. * d.y, 139. * d.y);
                    let wave = (0.5 + 0.5 * (v * TAU * 3. - time).cos()).powi(5);
                    let visible = if d.y > 0.85 {
                        ((d.x.abs() - 0.34).abs() * 13.).min(1.)
                    } else {
                        1.
                    };
                    (
                        p,
                        units * d * 6.,
                        BULB.additive().gamma_multiply(0.59 * wave * visible),
                    )
                });
                self.marquee(
                    units,
                    4.,
                    time,
                    &[
                        (1110., 561.),
                        (1106., 629.),
                        (1068., 691.),
                        (952., 729.),
                        (877., 704.),
                        (840., 654.),
                        (832., 588.),
                        (855., 529.),
                        (898., 482.),
                        (962., 454.),
                        (1025., 463.),
                        (1076., 502.),
                    ],
                );
            }
        }
    }

    fn marquee(&mut self, scale: Vec2, size: f32, time: f32, lights: &[(f32, f32)]) {
        for (i, &(x, y)) in lights.iter().enumerate() {
            let p = self.rect.min + scale * vec2(x, y);
            let phase = 0.83 * i as f32 - time;
            let pulse = (0.5 + 0.5 * phase.cos()).powi(3);
            let radius = scale * size;
            // The painted centers are already white. Shade the cooling glass
            // slightly between waves and spill warm light onto the gilt.
            let shade = Color32::from_rgb(166, 68, 14).gamma_multiply(0.38 * (1. - pulse));
            self.oval(p, vec2(radius.x, 0.), vec2(0., radius.y), [shade; 2]);
            self.halo(p, radius * (2.6 + 1.43 * pulse), HONEY, 0.56 * pulse);
        }
    }

    fn firework(&mut self, center: Pos2, radius: f32, color: Color32, offset: f32, lively: bool) {
        let period = if lively { 6.7 } else { 10.9 };
        let cycle = self.time / period + offset;
        let age = cycle.fract() * period;
        let seed = cycle.floor() * 2.81 + offset * 27.3;
        let scale = self.scale;
        let power = if lively { 0.93 } else { 0.69 };
        let radius = radius * (0.92 + 0.08 * seed.sin());
        if age < 0.82 {
            let u = age / 0.82;
            let launch = |v: f32| center + radius * vec2(0.149 * seed.cos() * v, v * (0.72 + v));
            self.ribbon(10, |v| {
                let p = launch(1. - u + v * 0.36);
                (
                    p,
                    vec2(1.23 * scale, 0.),
                    HONEY
                        .additive()
                        .gamma_multiply(power * envelope(u) * (1. - v)),
                )
            });
            self.spark(launch(1. - u), 1.82 * scale, BULB, power * envelope(u));
            return;
        }
        let u = (age - 0.82) / 2.36;
        if u >= 1. {
            return;
        }
        let flare = (u * 24.).min(1.) * (1. - u).powi(8);
        self.halo(
            center,
            Vec2::splat(radius * 0.83),
            color,
            power * 0.49 * flare,
        );
        let count = if lively { 27 } else { 17 };
        for i in 0..count {
            let n = i as f32;
            let angle = seed + TAU * (n + 0.17 * (2.47 * n).sin()) / count as f32;
            let velocity = Vec2::angled(angle) * (0.823 + 0.163 * (n * 2.1 + seed).sin());
            // The initial radial motion slows in the air. Gravity keeps
            // pulling the embers down, curling the fading trails at the tips.
            let point = |v: f32| {
                let reach = 1. - (-3.52 * v).exp();
                center + radius * (velocity * reach + vec2(0.072, 0.54) * (v * v))
            };
            let glow = envelope(u / (0.89 + 0.11 * n.cos())) * (1. - u).sqrt();
            let alpha = power * glow * (0.86 + 0.14 * (16. * u + 2.19 * n).cos());
            let tint = color.lerp_to_gamma(BULB, (n * 0.381).fract());
            self.ribbon(9, |v| {
                let s = u - v * u.min(0.249);
                let normal = (point(s + 0.01) - point(s)).rot90().normalized();
                (
                    point(s),
                    normal * (1.08 * scale),
                    tint.additive().gamma_multiply(alpha * (1. - v).powi(2)),
                )
            });
            self.spark(point(u), scale * (1.58 + 0.37 * n.sin()), tint, alpha);
        }
    }
}
