//! The pond and orchard insects turn in the air. Their wings pivot in
//! opposing pairs, with a shorter stroke at the trailing edge.
use super::{Region, Scene};
use eframe::egui::{Color32, Pos2, Vec2, vec2};
use std::f32::consts::{PI, TAU};

// Ease into a hover at each waypoint, then turn towards the next one along
// the shorter arc. Interpolate in painting space so a crop can't change yaw.
fn dart(points: [Pos2; 4], time: f32) -> (Pos2, f32) {
    let i = time as usize % points.len();
    let a = points[i];
    let b = points[(i + 1) % points.len()];
    let c = points[(i + 2) % points.len()];
    let ease = |u: f32| 0.5 - 0.5 * (PI * u.clamp(0., 1.)).cos();
    let u = time.fract();
    let heading = (b - a).angle();
    let turn = ((c - b).angle() - heading + PI).rem_euclid(TAU) - PI;
    (
        a.lerp(b, ease(u / 0.65)),
        heading + turn * ease((u - 0.61) / 0.39),
    )
}

impl Scene {
    pub(super) fn koi_garden(&mut self, region: Region, lively: bool) {
        if region == Region::Ai {
            self.steam(0.312, 0.707, 0.18, 0.07, lively);
            // Peach blossoms from the branch above the tea service.
            self.petals(
                vec2(0.69, 0.22),
                vec2(-0.27, 0.64),
                0.25,
                Color32::from_rgb(235, 99, 67),
                if lively { 7 } else { 3 },
            );
            return;
        }
        let koi = region == Region::Sidebar;
        let t = self.time;
        let waves = if koi {
            // The first wave starts just above the koi's nose.
            [(0.76, 0.18, 0.25), (0.61, 0.57, 0.19), (0.13, 0.35, 0.14)]
        } else {
            [
                (0.764, 0.719, 0.086),
                (0.237, 0.694, 0.072),
                (0.485, 0.821, 0.107),
            ]
        };
        for (i, (x, y, radius)) in waves
            .into_iter()
            .take(if lively { 3 } else { 2 })
            .enumerate()
        {
            self.ripple(
                self.at(x, y),
                vec2(1., if koi { 0.68 } else { 0.215 }) * self.rect.width() * radius,
                (t / (if lively { 4.1 } else { 6.4 } + i as f32 * 0.41) + 0.47 * i as f32 + 0.22)
                    .fract(),
            );
        }

        let points = if koi {
            [(0.56, 0.54), (0.77, 0.45), (0.69, 0.62), (0.42, 0.58)]
        } else {
            [(0.80, 0.71), (0.69, 0.65), (0.56, 0.77), (0.75, 0.78)]
        };
        let (p, yaw) = dart(
            points.map(|(x, y)| self.at(x, y)),
            t / if lively { 2.35 } else { 4.8 },
        );
        let radius = (self.rect.height() * if koi { 0.046 } else { 0.035 }).min(55.);
        let hover = vec2((t * 2.3).cos(), (t * 3.1).sin()) * radius * 0.13;
        let axis = Vec2::angled(yaw + 0.11 * (t * 1.7).cos()) * radius;
        self.dragonfly(p + hover, axis, t * if lively { 27. } else { 19. });
    }

    fn dragonfly(&mut self, p: Pos2, forward: Vec2, beat: f32) {
        let cross = forward.rot90();
        let navy = Color32::from_rgb(21, 65, 96);
        let blue = Color32::from_rgb(31, 167, 193);
        let silver = Color32::from_rgb(171, 245, 228);
        let t = self.time;
        let tail =
            |u: f32| p - forward * (1.19 * u) + cross * (u * u * 0.086 * (t * 2.7 - 2. * u).sin());
        self.strip(12, [navy, blue], |u| {
            let w = cross * (0.061 - 0.032 * u);
            [tail(u) - w, tail(u) + w]
        });
        for i in 1..8 {
            let u = 0.147 + 0.106 * i as f32;
            self.ribbon(2, |v| {
                (tail(u) + cross * (v - 0.5) * 0.089, forward * 0.035, silver)
            });
        }
        for side in [-1., 1.] {
            for rear in [true, false] {
                let stroke = beat + side * 0.36 - if rear { 1.35 } else { 0. };
                let span = cross * side * (0.87 + 0.121 * stroke.cos());
                let sweep = if rear { -0.49 } else { 0.153 } + 0.065 * stroke.sin();
                let root = p + forward * if rear { -0.11 } else { 0.055 };
                let wing = |u: f32, v: f32| {
                    let chord = (PI * u).sin().max(0.).sqrt() * if rear { 0.157 } else { 0.118 };
                    root + span * u + forward * (u * sweep + chord * (v + u * 0.21))
                };
                let tip = navy.gamma_multiply(0.76);
                self.strip(
                    10,
                    [
                        blue.gamma_multiply(0.63),
                        Color32::WHITE.gamma_multiply(0.78),
                    ],
                    |v| [wing(v, -1.), wing(v, 1.)],
                );
                // The leading vein and dark pterostigma catch the light as
                // the translucent wing foreshortens.
                self.ribbon(10, |v| (wing(v, 0.87), forward * 0.038, tip));
                self.oval(
                    wing(0.856, 0.56),
                    span * 0.067,
                    forward * 0.038,
                    [tip, blue],
                );
            }
            self.oval(
                p + forward * 0.201 + cross * side * 0.072,
                forward * 0.088,
                cross * 0.081,
                [navy, blue],
            );
        }
        self.oval(p, forward * 0.197, cross * 0.11, [navy, blue]);
        self.oval(p, forward * 0.13, cross * 0.037, [blue, silver]);
    }

    pub(super) fn honeycomb(&mut self, region: Region, lively: bool) {
        match region {
            Region::Ai => {
                self.petals(
                    vec2(0.43, 0.154),
                    vec2(-0.104, 0.574),
                    0.19,
                    Color32::from_rgb(247, 151, 166),
                    if lively { 9 } else { 4 },
                );
                if lively {
                    self.bee(vec2(0.422, 0.341), vec2(0.13, 0.068), 0.014, 4.);
                }
            }
            Region::Sidebar => {
                self.bee(vec2(0.466, 0.395), vec2(0.173, 0.077), 0.023, 0.);
                let glow = 0.19 + 0.085 * (1.37 * self.time).sin();
                self.halo(
                    self.at(0.488, 0.729),
                    self.rect.size() * vec2(0.25, 0.091),
                    super::HONEY,
                    glow,
                );
                if lively {
                    self.motes(vec2(0.4, 0.36), vec2(0.32, 0.22), 13);
                }
            }
            _ => {
                // Full-sized visitors to the daisies at the front, and a
                // smaller worker among the apple blossoms above the hives.
                self.bee(vec2(0.786, 0.808), vec2(0.113, 0.062), 0.017, 0.);
                self.bee(vec2(0.153, 0.796), vec2(0.076, 0.049), 0.015, 2.);
                if lively {
                    self.bee(vec2(0.696, 0.491), vec2(0.093, 0.078), 0.011, 4.);
                    self.motes(vec2(0.52, 0.72), vec2(0.437, 0.17), 22);
                }
            }
        }
    }

    // Slow down at the low point over a blossom. Follow the path tangent
    // around the turn, with a small independent bob from the wingbeats.
    fn bee(&mut self, center: Vec2, range: Vec2, size: f32, seed: f32) {
        let t = self.time;
        let phase = t * (0.92 + 0.079 * seed) + seed;
        let angle = phase + 0.67 * phase.cos();
        let (s, c) = angle.sin_cos();
        let reach = self.rect.size() * range;
        let radius = (size * self.rect.height()).min(34.);
        let p = self.rect.lerp_inside(center)
            + reach * vec2(c, s)
            + radius * vec2(0.21 * (4.3 * t + seed).cos(), 0.18 * (5.8 * t).sin());
        if !self.visible(p, 2. * radius) {
            return;
        }
        let yaw = (reach * vec2(-s, c)).angle() + 0.17 * (3.7 * t).cos();
        let forward = Vec2::angled(yaw) * radius;
        let across = forward.rot90();
        let ink = Color32::from_rgb(68, 44, 28);
        let caramel = Color32::from_rgb(173, 86, 19);
        let gold = Color32::from_rgb(255, 187, 32);
        let cream = Color32::from_rgb(255, 232, 142);
        let point = |x, y| p + forward * x + across * y;

        // The dark bands follow the changing girth of the abdomen.
        let belly = |u: f32| {
            let width = 0.434 * (PI * u).sin().max(0.).sqrt() * (1. - 0.25 * u);
            let x = -0.049 - u;
            [point(x, -width), point(x, width)]
        };
        self.strip(14, [caramel, gold], belly);
        for start in [0.21, 0.51, 0.81] {
            self.strip(4, [ink, ink], |u| belly(start + u * 0.166));
        }
        self.oval(
            point(0.408, 0.),
            forward * 0.293,
            across * 0.291,
            [ink, caramel],
        );
        self.oval(p, forward * 0.368, across * 0.37, [gold, cream]);
        for side in [-1., 1.] {
            let eye = point(0.525, side * 0.191);
            self.oval(eye, forward * 0.145, across * 0.104, [ink; 2]);
            self.ribbon(5, |u| {
                (
                    point(0.56 + 0.365 * u, side * (0.081 + 0.233 * u * u)),
                    across * 0.067,
                    ink,
                )
            });
            // Pollen baskets on the hind legs.
            self.oval(
                point(-0.339, side * 0.394),
                forward * 0.16,
                across * 0.091,
                [caramel, gold],
            );
            let beat = (t * 31. + seed + 0.25 * side).sin();
            let span = across * side * (0.914 + 0.174 * beat) - forward * (0.394 - 0.13 * beat);
            let wing = |u: f32, v: f32| {
                let width = 0.337 * (PI * u).sin().max(0.).sqrt() * (0.44 + u);
                point(0.097, 0.167 * side) + span * u + forward * (width * v)
            };
            self.strip(
                11,
                [
                    Color32::from_rgba_unmultiplied(133, 171, 198, 191),
                    Color32::WHITE.gamma_multiply(0.91),
                ],
                |u| [wing(u, -1.), wing(u, 1.)],
            );
            self.ribbon(8, |u| {
                (wing(u, 0.94), forward * 0.056, ink.gamma_multiply(0.72))
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragonfly_finishes_turning_before_the_next_dart() {
        let route = [(8., 7.), (7., 6.), (5., 7.), (7., 8.)].map(|(x, y)| Pos2::new(x, y));
        for i in 0..4 {
            let time = (i + 1) as f32;
            let (rest, _) = dart(route, time - 0.31);
            let (prior, heading) = dart(route, time - 0.001);
            let (start, next) = dart(route, time);
            assert_eq!(start, rest);
            assert_eq!(start, prior);
            assert!(Vec2::angled(heading).dot(Vec2::angled(next)) > 0.9999);
        }
    }
}
