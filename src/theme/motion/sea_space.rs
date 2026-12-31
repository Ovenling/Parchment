//! Motion in the open water and above the horizon, expressed in scene coordinates.
use super::{AQUA, HONEY, IRIS, PEARL, Region, Scene, Theme, envelope, layers};
use eframe::egui::{Color32, Mesh, Painter, Rect, TextureId, Vec2, vec2};
use std::f32::consts::{PI, TAU};

// The moving satellites replace the two stationary ones in the illustration.
// Sample parallel to the band of stars to continue the sky through each gap.
pub(super) fn behind(
    painter: &Painter,
    rect: Rect,
    texture: TextureId,
    theme: Theme,
    region: Region,
) {
    let (size, bounds, offset) = match (theme, region) {
        (Theme::Orbit, Region::Editor) => (
            vec2(1173., 793.),
            [831., 303., 973., 375.],
            vec2(159., -36.),
        ),
        (Theme::Orbit, Region::Sidebar) => {
            (vec2(397., 793.), [208., 116., 313., 182.], vec2(-130., 75.))
        }
        _ => return,
    };
    let mut sky = Mesh::with_texture(texture);
    layers::patch(&mut sky, rect, size, bounds, offset, 14.);
    painter.add(sky);
}

impl Scene {
    pub(super) fn sea_space(&mut self, theme: Theme, region: Region, lively: bool) {
        let t = self.time;
        match theme {
            Theme::DeepSea => {
                let ai = region == Region::Ai;
                let light = if ai { IRIS } else { AQUA };
                let (shoal, school, jelly) = match region {
                    Region::Sidebar => (0.34, 0.69, 0.44),
                    Region::Ai => (0.51, 0.75, 0.64),
                    _ => (0.46, 0.68, 0.81),
                };
                self.swim(shoal, 1., light, lively);
                if lively {
                    self.swim(school, -1., light, lively);
                    self.jellyfish(1. - jelly, 0.39, 0.68, light, lively);
                }
                self.jellyfish(jelly, 0., 1., light, lively);
                // Drifting bands of refracted light on the reef.
                for i in 0..if lively { 12 } else { 6 } {
                    let n = i as f32;
                    let phase = t * (0.56 + n * 0.031) + 5.7 * n;
                    let p = self.at(
                        (n * 0.618 + 0.06).fract(),
                        0.72 + (0.391 * n).fract() * 0.24,
                    );
                    let span = self.rect.width() * 0.13;
                    self.ribbon(12, |v| {
                        let wave = phase - 4. * v;
                        let offset = vec2(
                            v - 0.5 + 0.27 * wave.sin(),
                            0.15 * wave.cos() + 0.065 * (2.5 * wave).sin(),
                        );
                        let strength = 0.22 * envelope(v) * (0.55 + 0.45 * (phase - v).cos());
                        (
                            p + offset * span,
                            vec2(0., 0.09 * span),
                            light.additive().gamma_multiply(strength),
                        )
                    });
                }
            }
            Theme::Orbit => {
                // The smaller craft trails by half an orbit, so the wide
                // editor still has a visible pass when the other sets.
                let orbit = t / if lively { 24. } else { 38. };
                match region {
                    Region::Sidebar => self.orbiter(orbit + 0.14, 0.208, -0.28, 0.13),
                    Region::Ai => self.orbiter(orbit + 0.27, 0.16, 0.19, 0.043),
                    _ => {
                        self.orbiter(orbit + 0.56, 0.46, -0.21, 0.061);
                        if lively {
                            self.orbiter(orbit + 0.06, 0.324, 0.046, 0.022);
                        }
                    }
                }
                match region {
                    Region::Sidebar => {
                        // A sunlit streak follows the curve of the planet's rings.
                        let u = (t / 7.4).fract();
                        let rect = self.rect;
                        self.ribbon(24, |v| {
                            let x = 0.39 + 0.62 * u - 0.22 * v;
                            let d = 1. - x;
                            let p = rect.lerp_inside(vec2(x, 0.493 + 0.15 * d + 0.135 * d * d));
                            (
                                p,
                                vec2(1., 4.),
                                PEARL
                                    .additive()
                                    .gamma_multiply(envelope(u) * (1. - v) * 0.68),
                            )
                        });
                        self.beacon(0.294, 0.574, HONEY);
                    }
                    Region::Ai => {
                        self.beacon(0.909, 0.53, HONEY);
                        // Thin dust gusts move along the valley floor below the outpost.
                        for n in 0..if lively { 6 } else { 3 } {
                            let n = n as f32;
                            let u = (n * 0.384 + t / (8. + n)).fract();
                            let p = self.at(1.4 * u - 0.2, 0.698 + 0.033 * n - 0.06 * u);
                            let size = self.rect.size();
                            self.ribbon(18, |v| {
                                let wind = 6. * v - 2. * t + n;
                                let d = vec2(0.5 - v, 0.022 * wind.sin() + 0.07 * v);
                                let color = Color32::from_rgb(255, 170, 92);
                                (
                                    p + d * size,
                                    vec2(0., size.y * 0.033),
                                    color.gamma_multiply(0.29 * envelope(v) * envelope(u)),
                                )
                            });
                        }
                    }
                    _ => self.city_lights(lively),
                }
            }
            _ => {}
        }
    }

    // The tail wave travels from nose to fork. Neighbors lag one another
    // through the turn and flash their silver flanks at different angles.
    fn swim(&mut self, depth: f32, dir: f32, light: Color32, lively: bool) {
        let t = self.time;
        let speed = if lively { 0.064 } else { 0.044 };
        let u = (t * speed + if dir > 0. { 0.63 } else { 0.14 }).fract();
        let path = self.rect.width();
        let size = (path * 0.046).clamp(21., 57.);
        let count: u32 = if lively && dir > 0. { 8 } else { 5 };
        for i in (0..count).rev() {
            let n = i as f32;
            let lane = i.div_ceil(2) as f32;
            let phase = 1.09 * t - 0.64 * lane + dir;
            let stagger = lane + if i % 2 == 0 && i > 0 { 0.44 } else { 0. };
            let lateral = if i % 2 == 0 { -1. } else { 1. };
            let travel = u * (path + size * 5.5) - stagger * size * 0.93;
            let length = size * (0.86 + 0.14 * (n * 2.65).cos()) * if dir > 0. { 1. } else { 0.68 };
            let head = self.at(if dir > 0. { 0. } else { 1. }, depth)
                + vec2(
                    dir * travel,
                    size * (0.84 * phase.sin() + 0.51 * lane * lateral),
                );
            if !self.visible(head, 1.2 * length) {
                continue;
            }
            let forward = vec2(dir, 0.18 * phase.cos()).normalized() * length;
            let down = -dir * forward.rot90();
            let beat = (6.4 + 0.25 * n) * t - 0.71 * n;
            let spine =
                |v: f32| head - forward * v + down * (0.107 * v * v * (beat - 5.1 * v).sin());
            let opacity = envelope(u) * (0.82 - 0.047 * lane);
            let flash = (0.5 + 0.5 * (phase * 2.1 + 0.4 * n).sin()).powi(3);
            let back = light.lerp_to_gamma(PEARL, flash).gamma_multiply(opacity);
            let belly = light
                .lerp_to_gamma(Color32::from_rgb(2, 27, 55), 0.76)
                .gamma_multiply(opacity);
            self.strip(10, [back, belly], |v| {
                let center = spine(v * 0.78);
                let width = 0.17 * (PI * v).sin().max(0.).sqrt() * (1. - 0.55 * v) + v * 0.022;
                [center - down * width, center + down * width]
            });
            for side in [-1., 1.] {
                self.strip(4, [back, belly], |v| {
                    let edge = down * (side * v * 0.15);
                    [spine(0.73 + 0.27 * v) + edge, spine(0.87 + 0.13 * v) + edge]
                });
            }
            self.ribbon(6, |v| {
                (
                    spine(0.13 + 0.58 * v),
                    down * 0.039,
                    PEARL
                        .additive()
                        .gamma_multiply(opacity * flash * envelope(v)),
                )
            });
            self.halo(
                spine(0.147) - down * 0.027,
                Vec2::splat(length * 0.047),
                PEARL,
                opacity,
            );
        }
    }

    // A bell contracts to jet upwards, then coasts while it refills.
    // Tentacles trail the same pulse with a delay increasing along each arm.
    fn jellyfish(&mut self, x: f32, delay: f32, scale: f32, light: Color32, lively: bool) {
        let t = self.time;
        let u = (0.36 + delay + t / (if lively { 22. } else { 34. } + 9. * delay)).fract();
        let phase = TAU * 8. * u;
        let pulse = phase.sin();
        let drift = 7.2 * u + 6.1 * delay;
        let width = (self.rect.width() * 0.046).clamp(17., 43.) * scale;
        let bell = self.at(x + 0.086 * drift.sin(), 0.715 - 0.59 * u + 0.009 * pulse);
        let right = Vec2::angled(0.35 * drift.cos()) * width;
        let down = -right.rot90();
        let spread = 0.86 + 0.14 * pulse;
        let height = 0.66 - 0.105 * pulse;
        let alpha = envelope(u) * scale * if lively { 0.90 } else { 0.69 };
        let lit = light.additive().gamma_multiply(alpha);
        self.halo(bell, Vec2::splat(width * 1.86), light, 0.24 * alpha);
        for n in -3i32..=3 {
            let i = n as f32;
            let length = 1.7 + 0.49 * (2.74 * i).cos();
            self.ribbon(14, |v| {
                let sway = (phase - 5.6 * v + 0.41 * i).sin();
                let bend = 0.21 * v * sway + 0.42 * v * v * drift.cos();
                let at =
                    bell + right * (i * 0.227 * (spread - 0.21 * v) + bend) + down * length * v;
                let fringe = if n.abs() <= 1 {
                    0.092 + 0.05 * (30. * v + phase).sin()
                } else {
                    0.035
                };
                (at, right * fringe, lit.gamma_multiply(0.86 * (1. - v)))
            });
        }
        let rim = |x: f32| {
            bell + right * (x * spread) + down * (0.11 * (1. - x * x) + 0.024 * (x * 18.).cos())
        };
        self.strip(
            22,
            [lit.gamma_multiply(0.84), lit.gamma_multiply(0.18)],
            |v| {
                let x = 2. * v - 1.;
                [
                    bell + right * (x * spread) - down * (height * (1. - x * x).sqrt()),
                    rim(x),
                ]
            },
        );
        for n in -3i32..=3 {
            let side = n as f32 / 3.;
            self.ribbon(9, |v| {
                let (s, c) = (0.5 * PI * v).sin_cos();
                let p = bell + (rim(side) - bell) * s - down * height * c;
                (p, right * 0.044, lit.gamma_multiply(0.63))
            });
        }
        self.ribbon(22, |v| (rim(2. * v - 1.), down * 0.069, lit));
        self.halo(
            bell - down * 0.12,
            Vec2::splat(width * 0.61),
            PEARL,
            alpha * 0.68,
        );
    }

    fn beacon(&mut self, x: f32, y: f32, tint: Color32) {
        let pulse = (0.5 + 0.5 * (self.time * 3.25 + x * 4.).cos()).powi(6);
        self.spark(self.at(x, y), self.scale * 3.6, tint, pulse);
    }

    // Sunlight catches the limb of the planet. Points travel along the
    // actual illuminated paths between cities, with neighboring routes
    // phased apart to keep the night side active throughout an orbit.
    fn city_lights(&mut self, lively: bool) {
        let t = self.time;
        let sun = self.at(0.794, 0.604);
        let glow = 0.5 + 0.45 * (t * 0.86).sin();
        self.halo(sun, self.rect.size() * vec2(0.2, 0.058), HONEY, glow * 0.5);
        self.halo(
            sun,
            self.rect.size() * vec2(0.043, 0.135),
            PEARL,
            glow * 0.45,
        );
        let paths = [
            [
                vec2(669., 625.),
                vec2(770., 625.),
                vec2(815., 612.),
                vec2(872., 603.),
                vec2(962., 578.),
            ],
            [
                vec2(786., 595.),
                vec2(767., 576.),
                vec2(731., 568.),
                vec2(779., 560.),
                vec2(826., 552.),
            ],
            [
                vec2(91., 744.),
                vec2(124., 728.),
                vec2(195., 698.),
                vec2(224., 681.),
                vec2(278., 668.),
            ],
            [
                vec2(243., 727.),
                vec2(263., 711.),
                vec2(281., 683.),
                vec2(303., 660.),
                vec2(337., 651.),
            ],
        ];
        let rect = self.rect;
        for (i, path) in paths.iter().enumerate() {
            let u = (t * if lively { 0.23 } else { 0.13 } + i as f32 * 0.38).fract();
            let at = |v: f32| {
                let d = v * 4.;
                let k = (d as usize).min(3);
                rect.lerp_inside(
                    (path[k] + (path[k + 1] - path[k]) * (d - k as f32)) / vec2(1173., 793.),
                )
            };
            let head = at(u);
            self.spark(head, self.scale * 3.8, HONEY, envelope(u));
            if lively {
                self.ribbon(12, |v| {
                    let pos = at((u - 0.18 * v).max(0.));
                    (
                        pos,
                        vec2(1.4, 2.3),
                        HONEY
                            .additive()
                            .gamma_multiply(envelope(u) * (1. - v) * 0.7),
                    )
                });
            }
        }
    }

    fn orbiter(&mut self, orbit: f32, altitude: f32, slope: f32, span: f32) {
        let u = orbit.fract();
        let x = 1.31 * u - 0.155;
        let curve = 0.108 * (u - 0.5).powi(2);
        let y = altitude + slope * (u - 0.5) + curve;
        let p = self.at(x, y);
        let roll = slope - 0.13 + 0.24 * (u - 0.5) + 0.067 * (self.time * 0.54).sin();
        let half = (span * self.rect.width()).clamp(17., 113.);
        let axis = Vec2::angled(roll) * half;
        let down = -axis.rot90();
        let lit = envelope(u);
        let paint = |r, g, b| Color32::from_rgb(r, g, b).gamma_multiply(lit);
        let sun = paint(255, 224, 161);
        let steel = paint(103, 141, 173);
        let shadow = paint(25, 49, 77);
        let ivory = paint(255, 248, 223);
        // A thin metallic edge around each cell catches the sun as the
        // arrays roll independently of the bus.
        let tilt = 0.108 + 0.05 * (0.8 * self.time).sin();
        self.strip(1, [steel, sun], |v| {
            let q = p + axis * (v - 0.5);
            [q - down * 0.025, q + down * 0.025]
        });
        for side in [-1., 1.] {
            let base = p + axis * side * 0.267;
            self.strip(1, [steel, sun], |v| {
                let q = base + axis * side * 0.733 * v;
                [q - down * tilt, q + down * tilt]
            });
            for col in 0..4 {
                let d = col as f32;
                let flash = (0.5 + 0.5 * (self.time * 1.4 - side * d * 0.28).cos()).powi(12);
                let blue = paint(31, 112, 181).lerp_to_gamma(ivory, 0.4 * flash);
                for row in [-1., 1.] {
                    self.strip(1, [blue, shadow], |v| {
                        let q = base + axis * side * (0.012 + 0.18 * d + 0.167 * v);
                        [q + down * row * 0.006, q + down * row * (tilt - 0.011)]
                    });
                }
            }
            let flash = (0.5 + 0.5 * (self.time * 1.4 - side * 0.84).cos()).powi(20);
            self.spark(
                p + axis * side + down * tilt,
                half * 0.088,
                PEARL,
                lit * flash,
            );
        }
        // Central foil insulation, truss, two end caps and antenna.
        self.strip(1, [steel, ivory], |v| {
            let q = p + down * (v - 0.5) * 0.84;
            [q - axis * 0.019, q + axis * 0.019]
        });
        for side in [-1., 1.] {
            let end = p + down * side * 0.215;
            self.strip(1, [shadow, steel], |v| {
                let q = end + axis * (v - 0.5) * 0.247;
                [q - down * 0.043, q + down * 0.043]
            });
            self.strip(1, [steel, sun], |v| {
                let q = p + down * side * 0.427 + axis * (v - 0.5) * 0.325;
                [q - down * 0.021, q + down * 0.021]
            });
        }
        self.strip(1, [ivory, steel], |v| {
            let q = p + down * (v - 0.5) * 0.383;
            [q - axis * 0.145, q + axis * 0.145]
        });
        let lens = p - down * 0.069 - axis * 0.035;
        self.oval(lens, axis * 0.051, down * 0.051, [shadow, steel]);
        self.spark(
            p + down * 0.43,
            half * 0.06,
            HONEY,
            lit * (0.5 + 0.5 * (self.time * 4.).cos()).powi(3),
        );
    }
}

// Keep the swimming stroke local to the fins. The shell, the body of the
// ray, and all distant scenery remain registered to the background.
pub(super) fn fins(
    painter: &Painter,
    rect: Rect,
    texture: TextureId,
    region: Region,
    time: f32,
    lively: bool,
) {
    let strength = if lively { 1. } else { 0.5 };
    let mut mesh = Mesh::with_texture(texture);
    if region == Region::Sidebar {
        // Shoulder and wrist rotate in sequence. The trailing edge follows
        // the power stroke with a slight delay on the recovery.
        let shoulder = vec2(272., 464.);
        let wrist = vec2(258., 507.);
        let t = time * 1.45;
        let turn = |offset: Vec2, angle: f32| {
            let arm = Vec2::angled(angle);
            arm * offset.x - arm.rot90() * offset.y
        };
        layers::rig(
            &mut mesh,
            rect,
            vec2(395., 793.),
            &[
                [442., 268., 289.],
                [464., 250., 294.],
                [493., 238., 293.],
                [524., 226., 276.],
                [545., 216., 252.],
                [569., 208., 233.],
                [582., 208., 233.],
                [588., 208., 233.],
            ],
            19.,
            |p| {
                let travel = ((p.y - 467.) / 40.).clamp(0., 1.);
                let elbow = ((p.y - 493.) / 53.).clamp(0., 1.);
                let fold = strength * 0.072 * (t - 1.26).sin() * elbow;
                let joint = wrist + turn(p - wrist, fold);
                shoulder + turn(joint - shoulder, strength * 0.063 * t.sin() * travel)
            },
        );
    } else if region == Region::Editor {
        let size = vec2(1177., 793.);
        // Cross-sections from one wingtip to the other. The wave moves
        // from the torso outwards and from leading to trailing edge.
        let span = [
            [591., 502., 532.],
            [603., 503., 531.],
            [612., 499., 531.],
            [635., 492., 509.],
            [683., 486., 509.],
            [710., 477., 516.],
            [752., 440., 518.],
            [782., 428., 523.],
            [815., 432., 529.],
            [862., 442., 540.],
            [889., 441., 499.],
            [913., 432., 483.],
            [934., 412., 468.],
            [948., 398., 449.],
            [959., 378., 425.],
            [965., 374., 417.],
            [974., 374., 412.],
        ];
        for (i, [x, top, bottom]) in span.into_iter().enumerate() {
            for (k, frac) in [-1., -0.56, 0., 0.5, 1., 1.56, 2.].into_iter().enumerate() {
                let v = f32::clamp(frac, 0., 1.);
                let y = top + (bottom - top) * v + 22. * (frac - v);
                let out = ((x - 791. - 66. * v) / 202.).abs().min(1.);
                let angle = 0.061 * strength * out * (time * 1.61 - 1.95 * out - 0.72 * v).sin();
                let offset = vec2(x - 795. - 66. * v, y - 471.);
                let stroke = Vec2::angled(angle * offset.x.signum());
                let p = vec2(x, y);
                let moved = p - offset + stroke * offset.x - stroke.rot90() * offset.y;
                let end = i == 0 || k == 0 || i + 1 == span.len() || k == 6;
                let j = mesh.vertices.len() as u32;
                mesh.vertices.push(super::lit_vertex(
                    rect,
                    moved / size,
                    p / size,
                    [1.; 3],
                    if end { 0. } else { 1. },
                ));
                if i > 0 && k > 0 {
                    mesh.add_triangle(j - 8, j - 7, j);
                    mesh.add_triangle(j - 8, j, j - 1);
                }
            }
        }
    } else {
        return;
    }
    painter.add(mesh);
}
