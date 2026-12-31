//! Small moving subjects and light cast by objects in the paintings.
//! All positions refer to the uncropped panel, including in split panes.
mod air_mail;
mod maple;
mod midway;

use super::{AQUA, IRIS, Region, Scene, Theme, envelope};
use eframe::egui::{Color32, Vec2, vec2};
use std::f32::consts::PI;

impl Scene {
    pub(super) fn festival(&mut self, theme: Theme, region: Region, lively: bool) {
        match theme {
            Theme::Midway => self.midway(region, lively),
            Theme::Glowstone => self.glowstone(region, lively),
            Theme::AirMail => self.air_mail(region, lively),
            Theme::Maple => self.maple(region, lively),
            Theme::Patisserie => self.patisserie(region, lively),
            _ => {}
        }
    }

    // White glints with pinched tips stay legible on both gilt and porcelain.
    fn glints(&mut self, units: Vec2, points: &[(f32, f32)], lively: bool) {
        for (i, &(x, y)) in points.iter().enumerate() {
            let n = i as f32;
            let p = self.rect.min + units * vec2(x, y);
            let phase = self.time * (0.93 + 0.119 * n) + n * 2.36;
            let strength = (0.5 + 0.5 * phase.cos()).powi(if lively { 6 } else { 10 });
            let size = (3. + 6.7 * strength) * units.y.min(1.7);
            let axis = Vec2::angled(0.25 * phase.sin());
            self.halo(p, Vec2::splat(size * 1.62), Color32::WHITE, 0.41 * strength);
            for ray in [axis * 0.71, axis.rot90()] {
                self.ribbon(8, |v| {
                    let s = 2. * v - 1.;
                    let taper = (1. - s.abs()).powi(2);
                    (
                        p + ray * (size * s),
                        ray.rot90() * (0.65 + 1.84 * taper),
                        Color32::WHITE.gamma_multiply(strength * (1. - s.abs())),
                    )
                });
            }
        }
    }

    fn glowstone(&mut self, region: Region, lively: bool) {
        let tint = if region == Region::Ai { IRIS } else { AQUA };
        let t = self.time;
        // Run light up each crystal from its base to its tip. Nearby spore
        // streams emerge from the mushrooms and gaps between the facets.
        let (width, facets, vents): (f32, &[_], &[_]) = match region {
            Region::Sidebar => {
                for x in [0.545, 0.702] {
                    let pulse = 0.14 + 0.082 * (t * 1.56).cos();
                    self.halo(
                        self.at(x, 0.725),
                        Vec2::splat(self.scale * 28.),
                        tint,
                        pulse,
                    );
                }
                (
                    388.,
                    &[
                        (48., 521., 116., 349.),
                        (105., 550., 172., 476.),
                        (233., 514., 255., 460.),
                        (316., 667., 355., 598.),
                    ],
                    &[
                        (50., 423.),
                        (146., 490.),
                        (209., 478.),
                        (274., 511.),
                        (348., 619.),
                    ],
                )
            }
            Region::Ai => (
                436.,
                &[
                    (203., 509., 329., 214.),
                    (158., 573., 88., 373.),
                    (117., 626., 26., 518.),
                    (194., 581., 210., 514.),
                ],
                &[
                    (47., 532.),
                    (105., 422.),
                    (164., 382.),
                    (263., 615.),
                    (362., 548.),
                ],
            ),
            _ => (
                1122.,
                &[
                    (900., 667., 1027., 345.),
                    (829., 628., 821., 471.),
                    (1025., 622., 1108., 480.),
                    (749., 653., 726., 589.),
                ],
                &[
                    (54., 651.),
                    (120., 696.),
                    (204., 619.),
                    (320., 736.),
                    (574., 714.),
                    (679., 650.),
                    (771., 585.),
                    (861., 467.),
                    (968., 431.),
                    (1085., 495.),
                ],
            ),
        };
        let scale = self.rect.size() / vec2(width, 801.);
        for (i, &(x0, y0, x1, y1)) in facets.iter().enumerate() {
            let base = self.rect.min + scale * vec2(x0, y0);
            let tip = self.rect.min + scale * vec2(x1, y1);
            let normal = (tip - base).rot90();
            let phase = t * (1.04 + 0.08 * i as f32) - i as f32 * 1.63;
            let pulse = (0.5 + 0.5 * (phase - 2.57).cos()).powi(4);
            let level = if lively { 0.41 } else { 0.26 };
            self.ribbon(15, |u| {
                let wave = 0.5 + 0.5 * (phase - u * 2.57).cos();
                (
                    base.lerp(tip, u),
                    normal * (0.31 - 0.184 * u),
                    tint.additive().gamma_multiply(level * wave * envelope(u)),
                )
            });
            self.halo(
                tip,
                Vec2::splat(normal.length() * 0.19),
                tint,
                level * pulse,
            );
            self.spark(tip, 2.77 * self.scale, Color32::WHITE, pulse * 0.81);
        }
        for i in 0..vents.len() * if lively { 5 } else { 3 } {
            let n = i as f32;
            let (x, y) = vents[i % vents.len()];
            let depth = (n * 0.419).fract();
            let age = (0.37 + n * 0.618 + t / (13.43 - 4.17 * depth)).fract();
            let source = self.rect.min + scale * vec2(x, y);
            let height = scale.y * (164. + 127. * depth);
            let trail = |u: f32| {
                let sway = (n * 3.07 + u * 8.3).sin() + 0.42 * (n * 2.31 + u * 14.).sin();
                source + height * vec2(0.076 * sway + 0.142 * u * n.cos(), -u)
            };
            let radius = self.scale * (1.33 + 1.32 * depth);
            let glow = envelope(age) * (0.64 + 0.28 * (2.31 * t + n).cos());
            let color = tint.lerp_to_gamma(Color32::WHITE, 0.32 * depth);
            self.ribbon(8, |v| {
                let u = age - 0.11 * v;
                let normal = (trail(u + 0.01) - trail(u)).rot90().normalized();
                (
                    trail(u),
                    normal * radius * 0.71,
                    color
                        .additive()
                        .gamma_multiply(0.54 * glow * (1. - v).powi(2)),
                )
            });
            self.spark(trail(age), radius, color, glow);
        }
    }

    fn patisserie(&mut self, region: Region, lively: bool) {
        let (width, points, count): (f32, &[_], _) = match region {
            Region::Sidebar => (
                385.,
                &[
                    (145., 357.),
                    (251., 361.),
                    (194., 449.),
                    (285., 497.),
                    (98., 625.),
                ],
                19,
            ),
            Region::Ai => {
                self.steam(0.508, 0.604, 0.224, -0.125, lively);
                (
                    449.,
                    &[(153., 490.), (316., 486.), (392., 501.), (275., 634.)],
                    10,
                )
            }
            _ => (
                1112.,
                &[
                    (638., 540.),
                    (814., 544.),
                    (1038., 307.),
                    (986., 510.),
                    (890., 681.),
                ],
                37,
            ),
        };
        self.glints(self.rect.size() / vec2(width, 801.), points, lively);
        // Fine grains drift together in warm eddies. The closest grains
        // fall a little faster and catch the light as they tumble.
        let t = self.time;
        for i in 0..if lively { 2 * count } else { count } {
            let n = i as f32;
            let lane = (n * 0.414 + 0.037).fract();
            let depth = (n * 0.754 + 0.185).fract();
            let u = (n * 0.618 + t / (16.2 - 6.39 * depth)).fract();
            let draft = (u * 8.62 + 2.44 * lane).sin() + 0.38 * (n + u * 15.).cos();
            let (x, y) = match region {
                Region::Ai => (0.056 + 0.57 * lane, 0.103 + 0.48 * u),
                Region::Sidebar => (0.107 + 0.79 * lane, 0.017 + 0.49 * u),
                _ => (0.034 + 0.916 * lane, 0.04 + 0.65 * u),
            };
            let p = self.at(x + 0.039 * draft, y + 0.011 * (n + t * 0.83).sin());
            let r = self.scale * (0.93 + 0.89 * depth);
            let glow = envelope(u) * (0.74 + 0.24 * (2.39 * n + t * 1.37).sin());
            let light = Color32::WHITE.gamma_multiply(glow);
            let edge = Color32::from_rgb(203, 124, 106).gamma_multiply(0.48 * glow);
            let axis = Vec2::angled(PI * n + 0.73 * t);
            self.oval(p, axis * (1.13 * r), axis.rot90() * r, [light, edge]);
            self.halo(p, Vec2::splat(2.19 * r), Color32::WHITE, glow * 0.42);
        }
    }
}
