//! Extra motion for Lively. Landmarks are fractions of the uncropped artwork.
use super::{AQUA, HONEY, IRIS, PEARL, ROSE, Region, Scene, Theme, envelope};
use eframe::egui::{Color32, Vec2, vec2};
use std::f32::consts::{PI, TAU};

impl Scene {
    pub(super) fn lively(&mut self, theme: Theme, region: Region) {
        use Region::{Ai, Editor, Inspector, Sidebar};
        use Theme::*;
        match (theme, region) {
            (Moonlit, Ai) => self.stardust(PEARL, |u| vec2(0.88 - 0.45 * u, 0.22 + 0.18 * u)),
            (Woodland, Editor | Inspector) => {
                self.cascade(0.755, 0.688, 0.041, 0.019);
                self.cascade(0.536, 0.787, -0.057, 0.036);
                self.cascade(0.722, 0.918, 0.057, 0.041);
            }
            (Woodland, Sidebar) => {
                self.rays(vec2(0.65, 0.34), vec2(0.35, 0.7), HONEY);
            }
            (Woodland, Ai) => {
                self.rays(vec2(0.61, 0.32), vec2(0.45, 0.69), PEARL);
                self.cascade(0.477, 0.854, 0.056, 0.022);
            }
            (Sakura, Ai) => self.rays(vec2(0.433, 0.43), vec2(0.66, 0.75), IRIS),
            (DeepSea, _) => {
                let (source, end, tint) = match region {
                    Ai => (vec2(0.60, 0.235), vec2(0.42, 0.69), IRIS),
                    Sidebar => (vec2(0.96, 0.29), vec2(0.21, 0.64), AQUA),
                    _ => (vec2(0.93, 0.16), vec2(0.42, 0.63), AQUA),
                };
                self.rays(source, end, tint);
            }
            (Witchcraft, Sidebar) => {
                self.fire(0.817, 0.528, 0.06, 1);
                self.fire(0.706, 0.603, 0.047, 1);
            }
            (Witchcraft, Ai) => {
                self.fire(0.335, 0.764, 0.038, 3);
                self.potion();
            }
            (Witchcraft, _) => {
                self.stardust(HONEY, |u| {
                    vec2(0.858 - 0.091 * (TAU * u - 0.11).sin(), 0.35 - u * 0.22)
                });
                self.lamp(0.43, 0.785, HONEY);
                self.lamp(0.83, 0.725, HONEY);
            }
            (Synthwave, Sidebar) => self.highway(),
            (Synthwave, Ai) => self.rain(),
            (Aurora, Ai) => self.fire(0.197, 0.705, 0.052, 4),
            (Ember, Sidebar) => self.fire(0.67, 0.611, 0.096, 7),
            (Ember, Ai) => {
                self.lamp(0.415, 0.694, HONEY);
                self.lamp(0.74, 0.596, HONEY);
                self.stardust(PEARL, |u| vec2(0.64 - 0.45 * u, 0.17 + 0.18 * u));
            }
            (Ember, _) => {
                self.lamp(0.797, 0.59, HONEY);
                self.rays(vec2(0.76, 0.366), vec2(0.39, 0.819), HONEY);
            }
            (Matcha, Sidebar) => self.rays(vec2(0.835, 0.364), vec2(0.253, 0.811), HONEY),
            (Matcha, Editor | Inspector) => {
                self.rays(vec2(0.794, 0.313), vec2(0.295, 0.839), HONEY)
            }
            _ => {}
        }
    }

    // Diffuse shafts fan out from a gap in the canopy, clouds or surface.
    pub(super) fn rays(&mut self, source: Vec2, end: Vec2, tint: Color32) {
        let origin = self.rect.lerp_inside(source);
        let reach = self.rect.lerp_inside(end) - origin;
        let cross = reach.rot90();
        for n in [-2., -1., 0., 1., 2.] {
            let phase = (0.44 + 0.036 * n) * self.time + 1.8 * n;
            let beam = reach + cross * (n * 0.132 + 0.049 * phase.sin());
            let strength = 0.107 + 0.067 * (phase * 1.46).cos();
            self.ribbon(10, |v| {
                let opacity = strength * (PI * v).sin().max(0.) * (1. - v * 0.56);
                (
                    origin + v * beam,
                    cross * (0.02 + 0.09 * v),
                    tint.additive().gamma_multiply(opacity),
                )
            });
        }
    }

    // Thin arcs of whitewater roll over the lip and break into foam.
    fn cascade(&mut self, x: f32, y: f32, width: f32, drop: f32) {
        let h = drop * self.rect.height();
        for i in 0..12 {
            let n = i as f32;
            let start = self.at(x + (n / 11. - 0.5) * width, y);
            let u = (self.time * (1.3 + 0.18 * n.cos()) + n * 0.617).fract();
            let run = width.signum() * (0.58 + n.sin() * 0.15);
            self.ribbon(8, |v| {
                let d = (u - 0.46 * v).max(0.);
                let p = start + vec2(run * d, d * d) * h;
                let light = 0.51 * envelope(u) * envelope(v);
                (
                    p,
                    vec2(0.076, -0.04 * run) * h,
                    PEARL.additive().gamma_multiply(light),
                )
            });
            let p = start + vec2(run, 1.) * h;
            let foam = 0.32 * u * u * envelope(u);
            self.halo(p, vec2(0.48, 0.19) * h, Color32::WHITE, foam);
        }
    }

    pub(super) fn stardust(&mut self, tint: Color32, path: impl Fn(f32) -> Vec2) {
        let u = (self.time / 5.6).fract();
        let size = self.scale;
        let rect = self.rect;
        self.ribbon(24, |v| {
            let p = path((u - v * 0.27).max(0.));
            let opacity = envelope(u) * (1. - v) * 0.77;
            (
                rect.lerp_inside(p),
                vec2(0., 2.4) * size,
                tint.additive().gamma_multiply(opacity),
            )
        });
        for i in 0..16 {
            let n = i as f32;
            let lag = (self.time * 0.64 + n * 0.618).fract();
            let p = path((u - 0.27 * lag).max(0.));
            let drift = Vec2::angled(2.4 * n) * size * lag * 11.;
            self.spark(
                rect.lerp_inside(p) + drift,
                1.3 * size,
                tint,
                (1. - lag) * envelope(u),
            );
        }
        let p = rect.lerp_inside(path(u));
        self.spark(p, size * 3.4, tint, envelope(u));
        self.halo(p, vec2(1.2, 7.) * size, PEARL, envelope(u));
    }

    fn fire(&mut self, x: f32, y: f32, height: f32, count: usize) {
        let h = self.rect.height() * height;
        let t = self.time * 4.3 + x * 43.;
        let base = self.at(x, y);
        self.halo(
            base - vec2(0., 0.35 * h),
            Vec2::splat(h * 1.4),
            HONEY,
            0.18 + 0.096 * t.cos(),
        );
        for i in 0..count {
            let side = (i as f32 + 0.5) / count as f32 - 0.5;
            let phase = t + i as f32 * 1.73;
            let length =
                (1. - side.abs()) * (1. + 0.19 * phase.sin() + 0.11 * (phase * 2.31).sin());
            self.ribbon(14, |v| {
                let sway = (phase - v * 6.).sin() * 0.067 + (0.61 * phase).cos() * 0.073;
                let p = base + vec2(side * 1.17 + sway * v, -length * v) * h;
                let width = (1. - v) * h * (0.16 + 0.17 * (v * PI).sin());
                let light = (1. - v * 0.78) * envelope(v);
                (p, vec2(width, 0.), HONEY.additive().gamma_multiply(light))
            });
        }
    }

    fn potion(&mut self) {
        for n in 0..12 {
            let i = n as f32;
            let u = (self.time / (1.26 + i * 0.078) + i * 0.418).fract();
            let center = self.at(
                0.335 + 0.106 * (3.8 * i).sin() + 0.012 * (i + 7. * u).cos(),
                0.686 - 0.076 * u,
            );
            let radius = self.scale * (2. + i * 0.26) * u.sqrt();
            self.ribbon(12, |v| {
                let dir = Vec2::angled(TAU * v);
                (
                    center + dir * radius,
                    dir,
                    Color32::WHITE
                        .additive()
                        .gamma_multiply(envelope(u) * (0.48 - 0.38 * dir.y)),
                )
            });
        }
    }

    fn highway(&mut self) {
        // Project the road lines out from the vanishing point and keep
        // their moving highlights outside the silhouette of the car.
        let rect = self.rect;
        for sign in [-1., 1.] {
            for i in 0..6 {
                let u = (self.time * 0.61 + i as f32 / 6.).fract();
                self.ribbon(6, |v| {
                    let d = 0.07 + 0.93 * (u - 0.065 * v).max(0.).powi(2);
                    let p = rect
                        .lerp_inside(vec2(0.539 + sign * (0.213 + 0.211 * d), 0.786 + 0.214 * d));
                    let strength = envelope(u) * (1. - v) * 0.89;
                    (
                        p,
                        vec2(1., 0.) * rect.width() * (0.01 + 0.018 * d),
                        ROSE.additive().gamma_multiply(strength),
                    )
                });
            }
        }
    }

    fn rain(&mut self) {
        for i in 0..64 {
            let n = i as f32;
            let u = (self.time / (0.96 + 0.74 * (n * 0.717).fract()) + n * 0.612).fract();
            let p = self.at((n * 0.371).fract() + 0.045 - 0.09 * u, 0.17 + 0.78 * u);
            let length = vec2(1., -14.) * self.scale;
            self.ribbon(2, |v| {
                (
                    p + v * length,
                    vec2(0.94, 0.),
                    PEARL
                        .additive()
                        .gamma_multiply(0.32 * (1. - v) * envelope(u)),
                )
            });
        }
    }
}
