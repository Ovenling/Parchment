//! Folded paper gliders rise and dip on the warm air. Wings, creases and
//! airmail markings all project from the same folds when a plane banks.
use super::super::{Region, Scene, envelope};
use eframe::egui::{Color32, Pos2, Vec2, vec2};
use std::f32::consts::{PI, TAU};

const BLUE: Color32 = Color32::from_rgb(46, 102, 147);
const PAPER: Color32 = Color32::from_rgb(255, 251, 227);

impl Scene {
    pub(super) fn air_mail(&mut self, region: Region, lively: bool) {
        let (sky, height, period) = match region {
            Region::Sidebar => {
                self.glints(
                    self.rect.size() / vec2(362., 801.),
                    &[(104., 425.), (105., 518.)],
                    lively,
                );
                (0.276, 0.247, 11.7)
            }
            Region::Ai => {
                self.glints(
                    self.rect.size() / vec2(439., 801.),
                    &[(294., 338.), (171., 552.), (206., 439.), (359., 601.)],
                    lively,
                );
                (0.235, 0.179, 14.1)
            }
            _ => {
                self.glints(
                    self.rect.size() / vec2(1145., 801.),
                    &[(736., 696.), (820., 706.), (1070., 592.)],
                    lively,
                );
                (0.342, 0.247, 19.4)
            }
        };
        let t = self.time;
        let rect = self.rect;
        // Short, tapering wisps of high cloud pass behind the planes. Stagger
        // them across the landscape so a narrow crop still catches the breeze.
        for i in 0..if lively { 11 } else { 6 } {
            let n = i as f32;
            let u = (0.051 + n * 0.618 + t / (period * (1.47 + 0.35 * n.cos()))).fract();
            let altitude = sky + height * 0.73 * (n * 2.31 + u).sin();
            // The two lowest strands slip past either side of the postbox.
            // Keep them clear of the envelope and the raised flag.
            let (x, y) = match (region, i) {
                (Region::Ai, 1) => (0.03 + 0.103 * u, 0.615 - 0.113 * u),
                (Region::Ai, 4) => (0.846 + 0.053 * u, 0.583 - 0.064 * u),
                (Region::Sidebar, 1) => (0.374 + 0.512 * u, 0.671 + 0.043 * u),
                _ => (1.24 * u - 0.12, altitude),
            };
            let span = rect.width() * (0.073 + 0.029 * (n * 3.04).cos());
            let p = self.at(x, y);
            let opacity = 0.55 * envelope(u) * (0.67 + 0.33 * (1.04 * t + n).cos());
            for (color, shift) in [(BLUE, 1.1), (Color32::WHITE, 0.)] {
                self.ribbon(10, |v| {
                    let taper = (v * PI).sin().max(0.);
                    let q = p + vec2(v, -0.063 * v + 0.018 * taper) * span;
                    let strength = if shift > 0. { 0.39 } else { 1. };
                    (
                        q + vec2(0., shift),
                        vec2(0., 0.76 + 1.05 * taper),
                        color.gamma_multiply(strength * opacity * taper),
                    )
                });
            }
        }

        let landscape = matches!(region, Region::Editor | Region::Inspector);
        let count = 1 + usize::from(landscape) + usize::from(lively);
        for i in (0..count).rev() {
            let n = i as f32;
            let dir = if i == 1 { -1. } else { 1. };
            let u = (t / (period + 3.7 * n) + 0.314 + n * 0.443).fract();
            let phase = |v: f32| v * TAU * (1.19 + 0.16 * n) + n * 1.72;
            let path = |v: f32| {
                let x = 0.5 + dir * (v - 0.5) * 1.29;
                let y = sky + height * (0.64 - n * 0.53 - 0.56 * v + 0.218 * phase(v).sin());
                rect.lerp_inside(vec2(x, y))
            };
            let p = path(u);
            let heading = (path(u + 0.001) - path(u - 0.001)).normalized();
            let down = -heading.rot90() * dir;
            let bank = 0.62 + 0.54 * phase(u).sin() + 0.137 * (t * 1.17 - n).cos();
            let span = (rect.width() * 0.105).min(62.) * (1. - 0.18 * n);
            let opacity = envelope(u) * (0.96 - n * 0.14);
            let lag = span / (rect.width() * 1.29);
            let wake = opacity * (0.27 + 0.54 * phase(u).sin().powi(4));
            for side in [-1., 1.] {
                self.ribbon(19, |v| {
                    let s = u - lag * (0.54 + v * 2.83);
                    let spread = 0.314 * bank.sin() + 0.056 * (v * 6. - t).sin() + 0.157 * v;
                    let q = path(s) + down * (side * span * spread);
                    let normal = (path(s - 0.001) - path(s + 0.001)).rot90().normalized();
                    (
                        q,
                        normal * (1.04 + 1.21 * v),
                        PAPER.gamma_multiply(wake * (1. - v).powi(2)),
                    )
                });
            }
            self.glider(p, heading * span, down * span, bank, opacity);
        }
    }

    fn glider(&mut self, p: Pos2, forward: Vec2, down: Vec2, bank: f32, opacity: f32) {
        let (spread, lift) = bank.sin_cos();
        let nose = p + forward * 0.63;
        let keel = p - forward * 0.418 + down * (0.214 * lift);
        let fold = p - forward * 0.293;
        let far = p - forward * (0.49 - 0.132 * lift) - down * (0.435 * spread + 0.081);
        let near = p - forward * (0.49 + 0.132 * lift) + down * (0.389 * spread - 0.02);
        let edge = fold - forward * 0.102 + down * (0.046 * lift);
        let shade = PAPER.lerp_to_gamma(BLUE, 0.31 + 0.26 * lift);
        let red = Color32::from_rgb(202, 66, 45);
        let ink = BLUE.gamma_multiply(opacity);
        for (start, end, light, dark) in [
            (far, fold, PAPER, shade),
            (fold, keel, BLUE, shade),
            (keel, edge, BLUE, PAPER),
            (edge, near, shade, PAPER),
        ] {
            let colors = [light, dark].map(|c| c.gamma_multiply(opacity));
            self.strip(6, colors, |u| [nose.lerp(start, u), nose.lerp(end, u)]);
        }
        // A pair of printed stripes follows the sweep of the trailing edge.
        for (start, end) in [(far, fold), (near, edge)] {
            for (distance, color) in [(0.794, red), (0.892, BLUE)] {
                self.strip(3, [color.gamma_multiply(opacity); 2], |v| {
                    let q = start.lerp(end, v);
                    [nose.lerp(q, distance), nose.lerp(q, distance + 0.056)]
                });
            }
            for tip in [start, end] {
                let normal = (nose - tip).rot90().normalized();
                self.ribbon(3, |v| (nose.lerp(tip, v), normal, ink));
            }
        }
    }
}
