//! Underwater life in the navigation pane and the reef, open surf in chat.
mod turtle;

use super::{
    AnimationLevel, Region, Scene, Theme, envelope, lit_vertex,
    surface::{Grid, Point, Surface},
};
use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, TextureId, Vec2, vec2};
use std::f32::consts::{PI, TAU};

const FOAM: Color32 = Color32::from_rgb(255, 255, 235);
const TEAL: Color32 = Color32::from_rgb(26, 123, 129);

pub(super) fn paint(
    painter: &Painter,
    rect: Rect,
    texture: TextureId,
    region: Region,
    time: f32,
    level: AnimationLevel,
) {
    let lively = level == AnimationLevel::Lively;
    match region {
        Region::Sidebar => {
            let mut mesh = Mesh::with_texture(texture);
            turtle::swim(&mut mesh, rect, time, lively);
            painter.add(mesh);
        }
        Region::Ai => {
            let strength = if lively { 1. } else { 0.54 };
            let t = time * if lively { 1. } else { 0.78 };
            Surface::Water(Theme::Lagoon, region).paint(
                painter,
                rect,
                texture,
                [t, strength, 0., 0.],
                coast,
                |point| surf(rect, point, t, strength),
            );
        }
        _ => {}
    }
}

// The horizon and the conch are fixed in the 452 × 801 painting. Follow the
// visible water on either side of the umbrella pole. The breaker grows
// towards the beach, then flattens out before reaching the wet sand.
const SIZE: Vec2 = vec2(452., 801.);

fn coast(mesh: &mut Grid) {
    let coast: &[(f32, f32)] = &[
        (0., 449.),
        (145., 443.),
        (177., 440.),
        (197., 417.),
        (232., 414.),
        (257., 400.),
        (278., 387.),
        (311., 384.),
        (356., 391.),
    ];
    for (edge, cols) in [(coast, 70), (&[(391., 422.), (452., 415.)][..], 14)] {
        let start = edge[0].0;
        let end = edge.last().unwrap().0;
        mesh.band(cols, 30, |u, v| {
            let x = start + u * (end - start);
            let i = edge
                .partition_point(|&(px, _)| px < x)
                .clamp(1, edge.len() - 1);
            let (x0, y0) = edge[i - 1];
            let (x1, y1) = edge[i];
            let bottom = y0 + (y1 - y0) * (x - x0) / (x1 - x0);
            let depth = (bottom - 375.) * v;
            let uv = vec2(x, 375. + depth) / SIZE;
            let fade = (v.min(1. - v) * 7.).min(1.) * (u.min(1. - u) * 16.).min(1.);
            // Phase is a function of distance from the horizon, independent
            // of the shoreline mask. The wave fronts get wider near shore.
            let phase = 13. * (1. + depth / 20.).ln();
            [
                uv.x,
                uv.y,
                fade,
                depth,
                phase,
                x,
                0.117 * x + 0.87 * depth,
                0.,
            ]
        });
    }
}

fn surf(rect: Rect, point: Point, t: f32, strength: f32) -> super::Vertex {
    let [u, v, fade, depth, base, x, ripple, _] = point;
    let uv = vec2(u, v);
    let phase = base - 1.67 * t + 0.52 * (x * 0.039 + 0.61 * t).sin() + 0.013 * x;
    let capillary = (ripple - 2.13 * t).sin();
    let lift = strength * (0.25 + 0.03 * depth);
    let shift = vec2(0.29 * capillary, phase.sin() + 0.15 * capillary) * lift;
    let gain = 1. + (phase.cos() * 0.054 + capillary * 0.018) * strength;
    lit_vertex(rect, uv, uv - shift / SIZE, [gain; 3], fade * 0.86)
}

impl Scene {
    pub(super) fn ripple(&mut self, center: Pos2, extent: Vec2, phase: f32) {
        let width = self.scale;
        for lag in [0., 0.19] {
            let age = (phase - lag) / 0.81;
            if !(0.0..1.0).contains(&age) {
                continue;
            }
            let radius = extent * (0.045 + 0.955 * age);
            let strength = envelope(age) * (1. - age).sqrt();
            for (color, offset, alpha) in [(TEAL, 0., 0.42), (FOAM, 1., 0.92)] {
                self.ribbon(40, |v| {
                    let d = Vec2::angled(TAU * v);
                    // Gradient of the ellipse, including the shallow viewing
                    // angle across the pond. Keep the stroke width uniform.
                    let normal = (d * extent.yx()).normalized() * width;
                    let shimmer = 0.81 + 0.19 * (TAU * v * 5. - 8. * age).sin();
                    (
                        center + d * radius + normal * offset,
                        normal,
                        color.gamma_multiply(strength * alpha * shimmer),
                    )
                });
            }
        }
    }

    pub(super) fn lagoon(&mut self, region: Region, lively: bool) {
        match region {
            Region::Ai => self.sunlight(lively),
            Region::Sidebar => {
                self.bubble_stream(vec2(0.828, 0.486), 0.413, if lively { 9 } else { 5 });
                self.bubble_stream(vec2(0.288, 0.454), 0.362, if lively { 7 } else { 3 });
                self.rays(vec2(0.514, 0.034), vec2(0.253, 0.607), FOAM);
                if lively {
                    self.reef_fish(0.32, 1., 3);
                }
            }
            _ => {
                self.bubble_stream(vec2(0.811, 0.557), 0.498, if lively { 10 } else { 5 });
                self.bubble_stream(vec2(0.109, 0.768), 0.611, if lively { 9 } else { 4 });
                if lively {
                    self.reef_fish(0.332, 1., 4);
                    self.rays(vec2(0.118, 0.022), vec2(0.353, 0.782), FOAM);
                }
                self.reef_fish(0.535, -1., if lively { 6 } else { 4 });
            }
        }
    }

    fn bubble_stream(&mut self, source: Vec2, rise: f32, count: usize) {
        let t = self.time;
        for i in 0..count {
            let n = i as f32;
            let u = (0.382 * n + t / (6.82 + 1.35 * (n * 2.1).sin()) + source.x).fract();
            let radius = (1.9 + 3.24 * (n * 0.62).fract() + u) * self.scale;
            let phase = 13. * u + 2.4 * n;
            let p = self.rect.lerp_inside(source - vec2(0., rise * u))
                + vec2(phase.cos() * 9. + n.sin() * 12. - 26. * u, 0.) * self.scale;
            if !self.visible(p, radius * 1.1 + 1.22) {
                continue;
            }
            let strength = envelope(u);
            let size = vec2(1., 0.97 + 0.081 * (phase * 2.).sin()) * radius;
            self.ribbon(16, |v| {
                let d = Vec2::angled(v * TAU);
                let tint = FOAM.lerp_to_gamma(TEAL, (0.49 + d.y * 0.48).max(0.));
                (p + d * size, d * 1.22, tint.gamma_multiply(strength * 0.81))
            });
            self.halo(
                p - size * vec2(0.45, 0.54),
                Vec2::splat(0.45 * radius),
                Color32::WHITE,
                strength,
            );
        }
    }

    // The lead fish rises above the sea fans as it approaches the right
    // bank. Its followers take the same route a fraction of a beat later.
    fn reef_fish(&mut self, depth: f32, dir: f32, count: usize) {
        let t = self.time;
        let width = self.rect.width();
        let near = dir < 0.;
        let unit = (width * 0.069).min(74.) * if near { 1. } else { 0.67 };
        let start = if near { 0.323 } else { 0.436 };
        let progress = (t / if near { 25. } else { 19. } + start).fract();
        for i in (0..count).rev() {
            let n = i as f32;
            let row = i.div_ceil(2) as f32;
            let side = if i % 2 == 0 { 1. } else { -1. };
            let phase = 0.84 * t - row * 0.88 + dir + 0.13 * n;
            let delay = unit * (row * 0.984 + 0.097 * phase.sin() + side * 0.14);
            let distance = progress * (width + unit * 5.6) - unit - delay;
            let x = if near {
                1. - distance / width
            } else {
                distance / width
            };
            let y = depth - if near { 0.215 * x * x } else { 0.073 * x };
            let p = self.at(x, y) + vec2(0., 0.37 * phase.sin() + side * row * 0.452) * unit;
            let length = unit * (0.91 + 0.09 * (3.4 * n).cos());
            if !self.visible(p, 1.2 * length) {
                continue;
            }
            let pitch = (if near { -0.43 * x } else { -0.073 }) * dir + 0.18 * phase.cos();
            let forward = vec2(dir, pitch).normalized() * length;
            let down = -forward.rot90() * dir;
            let beat = t * (6.9 + 0.36 * n) - 1.82 * n;
            let alpha = envelope(progress) * (if near { 0.95 } else { 0.79 } - 0.064 * row);
            let ink = Color32::from_rgb(34, 75, 92).gamma_multiply(alpha);
            let scales = if near {
                Color32::from_rgb(232, 101, 36)
            } else {
                Color32::from_rgb(33, 110, 179)
            };
            let back = scales.gamma_multiply(alpha);
            let gold = Color32::from_rgb(255, 184, 38).gamma_multiply(alpha);
            let pearl = FOAM.gamma_multiply(alpha);
            let belly = back.lerp_to_gamma(pearl, 0.44);
            // The stroke grows towards the tail. Stripes and fins attach to
            // the same flexing spine, including when the tail reverses.
            let spine = |v: f32| p - forward * v + down * (0.104 * v * v * (beat - 4.75 * v).sin());
            let flank = |v: f32, side: f32| {
                let r = 0.263 * (PI * v).sin().max(0.).sqrt() * (1. - 0.58 * v) + 0.035 * v;
                spine(0.765 * v) + down * (r * side)
            };
            for sign in [-1., 1.] {
                self.strip(7, [back, gold], |v| {
                    let edge = down * (sign * 0.205 * v);
                    [
                        spine(0.68 + 0.32 * v) + edge,
                        spine(0.906 + 0.094 * v) + edge,
                    ]
                });
            }
            self.strip(9, [back, gold], |v| {
                let base = flank(0.27 + 0.53 * v, -0.87);
                [base - down * (0.123 * (PI * v).sin()), base]
            });
            self.strip(16, [back, belly], |v| [flank(v, -1.), flank(v, 1.)]);
            for start in [0.241, 0.534, 0.813] {
                self.strip(7, [pearl, pearl.lerp_to_gamma(back, 0.24)], |u| {
                    let at = |x| flank(x + (PI * u).sin() * 0.042, u * 2. - 1.);
                    [at(start), at(start + 0.091)]
                });
            }
            let eye = spine(0.124) - down * 0.039;
            self.oval(eye, forward * 0.052, down * 0.052, [ink; 2]);
            self.halo(
                eye + forward * 0.015,
                Vec2::splat(length * 0.031),
                FOAM,
                alpha,
            );
        }
    }

    fn sunlight(&mut self, lively: bool) {
        let t = self.time;
        // Small flashes follow the painted column of sunlight.
        for i in 0..if lively { 15 } else { 7 } {
            let n = i as f32;
            let pulse = (0.5 + 0.5 * ((1.82 + n * 0.08) * t + 13.73 * n).sin()).powi(4);
            let p = self.at(
                0.107 + 0.302 * (n * 0.614).fract(),
                0.476 + 0.044 * (n * 0.359).fract(),
            );
            self.halo(p, vec2(5.4, 1.45) * self.scale, FOAM, pulse * 0.73);
        }
        // A patch of reflected sunlight travels along the pearl lip of
        // the conch. Wide chat windows can crop out the sea altogether.
        let u = 0.5 + 0.5 * (t * 0.82).sin();
        let p = self.at(0.41 + 0.4 * u, 0.763 - 0.096 * u - 0.009 * (PI * u).sin());
        let shine = 0.29 + 0.22 * (t * 1.81).cos();
        self.halo(p, self.rect.size() * vec2(0.067, 0.022), FOAM, shine);
        if lively {
            self.spark(p, self.scale * 3.2, FOAM, shine);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surf_uses_the_shared_water_renderer_and_skips_inland_crops() {
        use eframe::egui::{Context, LayerId, Shape};
        let ctx = Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(452., 801.));
        let water = Surface::Water(Theme::Lagoon, Region::Ai);
        let frame = |clip| {
            let output = ctx.run_ui(Default::default(), |_| {
                let p = Painter::new(ctx.clone(), LayerId::background(), clip);
                paint(
                    &p,
                    rect,
                    TextureId::Managed(1),
                    Region::Ai,
                    1.,
                    AnimationLevel::Lively,
                );
            });
            let count = output
                .shapes
                .iter()
                .filter(|s| matches!(s.shape, Shape::Callback(_) | Shape::Mesh(_)))
                .count();
            output.drop_without_applying_deltas();
            count
        };
        assert_eq!(frame(rect), 1 + usize::from(cfg!(not(windows))));
        assert!(ctx.memory_mut(|m| {
            m.caches
                .cache::<super::super::surface::Grids>()
                .get(&(water, Default::default()))
                .is_some()
        }));
        assert_eq!(frame(Rect::from_min_size(Pos2::ZERO, vec2(452., 300.))), 0);
    }

    #[test]
    fn waves_travel_within_the_water_without_crossing_the_conch_or_pole() {
        let rect = Rect::from_min_size(Pos2::ZERO, SIZE);
        let mut grid = Grid::default();
        coast(&mut grid);
        for lively in [false, true] {
            let mut movement = [0_f32; 2];
            for frame in 0..60 {
                let t = frame as f32 / 15. * if lively { 1. } else { 0.78 };
                let strength = if lively { 1. } else { 0.54 };
                let vertices = grid
                    .points
                    .iter()
                    .map(|&point| surf(rect, point, t, strength));
                for vertex in vertices.filter(|v| v.color.a() != 0) {
                    let sample = vertex.uv.to_vec2() * SIZE;
                    let point = vertex.pos.to_vec2();
                    for p in [point, sample] {
                        assert!((374.0..450.).contains(&p.y));
                        assert!(p.x < 358. || p.x > 390.);
                        if (196.0..358.).contains(&p.x) {
                            assert!(p.y < 419.);
                        }
                        if (276.0..355.).contains(&p.x) {
                            assert!(p.y < 394.);
                        }
                    }
                    let side = usize::from(point.x > 390.);
                    let lift = (point.y - sample.y).abs();
                    assert!(lift < 2.9);
                    movement[side] = movement[side].max(lift);
                }
            }
            assert!(movement.into_iter().all(|lift| lift > 0.65));
        }
    }
}
