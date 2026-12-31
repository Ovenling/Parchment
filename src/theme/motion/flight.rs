//! Rigged flights for the daylight scenes. Use projected lengths for the
//! wing joints, so a bird can bank or glide without changing its body size.
use super::{AnimationLevel, HONEY, Region, Scene, Theme, envelope};
use eframe::egui::{Color32, Pos2, Vec2, vec2};
use std::f32::consts::{PI, TAU};

const HALF_SPAN: usize = 18;

// A single strip from tip to tip. Both wings share the middle section,
// embedded in the breast. Integrating the projected joint angles keeps
// each wing's thickness perpendicular to its motion through the stroke.
fn gull_wings(
    shoulder: Pos2,
    right: Vec2,
    view: f32,
    beat: f32,
    burst: f32,
) -> [[Pos2; 2]; 2 * HALF_SPAN + 1] {
    let size = right.length();
    let down = -right.rot90();
    let inner = -0.34 - 0.57 * burst * beat.cos();
    let outer = 0.24 - 0.79 * burst * (beat - 0.92).cos();
    let foreshortening = (1. - view * view).sqrt();
    let ease = |s: f32| {
        let u = s.clamp(0., 1.);
        u * u * (3. - 2. * u)
    };
    let tangent = |s: f32| {
        let angle = inner * ease(s / 0.24) + (outer - inner) * ease((s - 0.31) / 0.4);
        let (sin, cos) = angle.sin_cos();
        vec2(foreshortening * cos, sin)
    };
    let mut sections = [[shoulder; 2]; 2 * HALF_SPAN + 1];
    let step = 1. / HALF_SPAN as f32;
    let mut offset = Vec2::ZERO;
    for i in 0..=HALF_SPAN {
        let s = i as f32 * step;
        if i > 0 {
            offset += tangent(s - 0.5 * step) * step;
        }
        // Taper through the primaries. Avoid a subpixel pinch on distant
        // birds without making the inner edge fold over at the shoulder.
        let width = (0.078 + 0.027 * (s * PI).sin()) * (1. - s * s).powf(0.72);
        let half = (width * size).max(0.74_f32.min(0.115 * size) * (1. - s.powi(9)));
        let direction = tangent(s).normalized();
        for (section, side) in [(HALF_SPAN - i, -1.), (HALF_SPAN + i, 1.)] {
            let p = shoulder + right * (side * offset.x) + down * offset.y;
            let normal = (down * direction.x - right * (side * direction.y)) * (half / size);
            sections[section] = [p - normal, p + normal];
        }
    }
    sections
}

impl Scene {
    pub(super) fn flock(&mut self, theme: Theme, region: Region, level: AnimationLevel) {
        if theme != Theme::Wildflower {
            self.gulls(theme, region, level);
            return;
        }

        // Swallows fly across the meadow in profile, showing their forked tails.
        let subtle = level == AnimationLevel::Subtle;
        let count = if subtle { 2 } else { 3 };
        for i in (0..count).rev() {
            let n = i as f32;
            let t = self.time;
            let duration = if subtle { 22. } else { 10.8 };
            let u = (t / (duration + n) + [0.34, 0.623, 0.05][i]).fract();
            let phase = t * (0.72 + 0.06 * n) + 1.87 * n;
            let x = 1.17 - 1.34 * u;
            let y = 0.399 + 0.033 * phase.sin() + [0., 0.044, -0.066][i];
            let p = self.at(x, y);
            // Chat history can be several times wider than the dock.
            let unit = (self.rect.width() * 0.065).min(42.)
                * [1., 0.65, 0.48][i]
                * if subtle { 0.8 } else { 1. };
            if !self.visible(p, 3. * unit) {
                continue;
            }
            let beat = t * (14. + 0.41 * n) + n * 2.1;
            // A burst of wingbeats followed by a banked glide.
            let burst = (0.42 + 0.88 * (phase * 1.91).sin()).clamp(0., 1.);
            let pitch = -0.136 * phase.cos() + 0.037 * burst * beat.cos();
            let axis = Vec2::angled(pitch) * unit;
            let down = -axis.rot90();
            let opacity = envelope(u) * (1. - 0.135 * n);
            let ink = Color32::from_rgb(30, 47, 79);
            let blue = Color32::from_rgb(60, 109, 167);
            let pearl = Color32::from_rgb(255, 248, 221);
            let tint = |c: Color32| c.gamma_multiply(opacity);
            let shadow = tint(ink);
            let body = tint(blue);
            let pos = |x, y| p + axis * x + down * y;
            let bank = 0.54 + 0.26 * phase.sin();
            let wing = |art: &mut Self, side: f32| {
                let lift = |lag: f32| {
                    let angle = -0.16 - 0.74 * burst * (beat - lag).cos() + side * bank;
                    let (s, c) = angle.sin_cos();
                    vec2(-side * 0.34 * c, s)
                };
                let a = lift(0.);
                let b = lift(0.83);
                let elbow = vec2(-0.16, -0.08) + 0.83 * a;
                let tip = elbow + vec2(0.68 + 0.2 * burst * beat.sin(), 0.16) + b * 1.02;
                let root = vec2(-0.15, -0.02);
                let surface = if side < 0. { body } else { shadow };
                // Feather tips trail the wrist, closing together on the upstroke.
                let joint = |v: f32| {
                    let point = root * (1. - v).powi(2) + 2. * elbow * v * (1. - v) + tip * v * v;
                    pos(point.x, point.y)
                };
                let feather = axis * (0.49 - 0.09 * a.x) + down * side * 0.08;
                art.strip(11, [surface, shadow], |v| {
                    let chord = (1. - v) * (0.89 + 0.72 * (PI * v).sin());
                    [joint(v), joint(v) + feather * chord]
                });
                if unit > 9. {
                    for j in 0..5 {
                        let f = j as f32 / 5.;
                        art.strip(4, [surface, tint(pearl).gamma_multiply(0.36)], |v| {
                            let leading = joint(0.46 + v * (0.54 - 0.19 * f));
                            let q = leading + feather * (0.62 - 0.24 * v) * f;
                            [q, q + feather * 0.2 * (1. - v)]
                        });
                    }
                }
            };
            wing(self, 1.);
            for sign in [-1., 1.] {
                self.strip(5, [shadow, body], |v| {
                    let tip = pos(0.36 + v * 1.32, sign * v * (0.22 + 0.2 * bank) - v * pitch);
                    [tip, tip - down * sign * (0.23 * (1. - v))]
                });
            }
            self.strip(14, [shadow, tint(pearl)], |v| {
                let y = (PI * v).sin().max(0.).sqrt() * (1. - 0.57 * v);
                let q = pos(-0.605 + 1.33 * v, 0.);
                [q - down * 0.27 * y, q + down * 0.31 * y]
            });
            self.oval(
                pos(-0.56, -0.052),
                axis * 0.237,
                down * 0.197,
                [body, shadow],
            );
            self.oval(
                pos(-0.61, 0.043),
                axis * 0.128,
                down * 0.094,
                [tint(Color32::from_rgb(189, 57, 36)), tint(HONEY)],
            );

            self.strip(1, [shadow; 2], |v| {
                let q = pos(-0.97 + v * 0.26, -0.016);
                [q - down * 0.06 * v, q + down * 0.055 * v]
            });
            self.oval(pos(-0.67, -0.09), axis * 0.044, down * 0.044, [shadow; 2]);
            wing(self, -1.);
        }
    }

    // Gulls approach obliquely. Show a broad, banked silhouette against
    // the sky even when the wings sweep level during a long glide.
    fn gulls(&mut self, theme: Theme, region: Region, level: AnimationLevel) {
        let terrace = region == Region::Sidebar;
        let cloud = theme == Theme::CloudNine;
        let sunset = region == Region::Ai;
        let subtle = level == AnimationLevel::Subtle;
        let period = if subtle {
            23.
        } else if sunset {
            13.
        } else {
            17.
        };
        let count = if subtle || terrace { 2 } else { 3 };
        let span = match region {
            Region::Sidebar => (self.rect.width() * 0.028).clamp(13.5, 22.),
            Region::Ai => (self.rect.width() * 0.097).min(55.),
            _ => (self.rect.width() * 0.035).clamp(16., 55.),
        };
        for i in (0..count).rev() {
            let n = i as f32;
            let t = self.time;
            let phase = t * 0.69 + n * 1.47;
            let u = (t / period + [0.297, 0.588, 0.048][i] + 0.012 * phase.sin()).fract();
            let x = if terrace {
                1. - 0.48 * u
            } else {
                1.12 - 1.24 * u
            };
            let altitude = if terrace {
                0.469
            } else if cloud {
                0.627 - x * 0.237
            } else if sunset {
                0.409
            } else {
                0.49 - 0.242 * x
            };
            let wave = (2. * PI * u + phase * 0.42).sin();
            let y = altitude + (wave + [0., 1., -1.3][i]) * if terrace { 0.011 } else { 0.043 };
            let depth = [1., 0.742, 0.548][i] * if subtle { 0.76 } else { 1. };
            let size = span * depth * (0.93 + 0.09 * wave);
            let alpha = envelope(u) * (1. - n * 0.09);
            let beat = t * (9.8 + 0.71 * n) + 0.38 * (1.7 * phase).sin() + 2. * n;
            // A group of two or three beats, then a sustained glide.
            let active = ((phase * 1.54).sin() * 1.17 + 0.41).clamp(0., 1.);
            let burst = active * active * (3. - 2. * active);
            let bank = 0.225 * phase.cos() - 0.078 * wave;
            let right = Vec2::angled(bank) * size;
            let down = -right.rot90();
            let center = self.at(x, y) + down * 0.048 * burst * (beat - 0.7).cos();
            if !self.visible(center, 1.2 * size) {
                continue;
            }
            let tint = |color: Color32| color.gamma_multiply(alpha);
            let ink = tint(if cloud || sunset {
                Color32::from_rgb(84, 48, 111)
            } else {
                Color32::from_rgb(34, 62, 108)
            });
            let shade = tint(if cloud || sunset {
                Color32::from_rgb(149, 101, 156)
            } else {
                Color32::from_rgb(109, 144, 177)
            });
            let white = tint(Color32::from_rgb(255, 251, 232));
            let leading = if cloud { shade } else { white };
            let trailing = if cloud { ink } else { shade };
            let view = 0.45 + 0.12 * phase.sin();
            let tail = center + right * (0.60 * view) - down * 0.018;
            self.strip(5, [trailing, ink], |v| {
                let p = tail.lerp(center, v);
                let w = 0.073 - 0.043 * v;
                [p - down * w, p + down * w]
            });
            let wing = gull_wings(center, right, view, beat, burst);
            let span = (2 * HALF_SPAN) as u32;
            self.strip(span, [leading, trailing], |v| {
                wing[(v * span as f32).round() as usize]
            });
            // The dark wingtips follow the exact same cross sections.
            for tip in [0, 2 * HALF_SPAN - 4] {
                self.strip(4, [shade, ink], |v| wing[tip + (v * 4.).round() as usize]);
            }
            let neck = center - right * (view * 0.49) + down * 0.05;
            self.strip(12, [leading, trailing], |v| {
                let p = neck.lerp(tail, v);
                let w = 0.138 * (v * PI).sin().max(0.).sqrt() * (1. - 0.67 * v);
                [p - down * w, p + down * (w * 1.29)]
            });
            self.oval(
                neck - down * 0.021,
                right * 0.078,
                down * 0.073,
                [leading, trailing],
            );
            self.strip(3, [tint(HONEY), ink], |v| {
                let p = neck - right * (0.189 - 0.14 * v) + down * 0.012;
                [p - down * (0.028 * v), p + down * (0.026 * v)]
            });
            if size > 20. {
                self.oval(
                    neck - right * 0.024 - down * 0.04,
                    right * 0.017,
                    down * 0.017,
                    [ink; 2],
                );
            }
        }
    }

    pub(super) fn oval(&mut self, p: Pos2, x: Vec2, y: Vec2, colors: [Color32; 2]) {
        self.strip(8, colors, |v| {
            let (s, c) = (v * PI).sin_cos();
            let q = p + x * c;
            [q - y * s, q + y * s]
        });
    }

    // Follow the painted gold loop up to the tip of the paper plane.
    pub(super) fn paper_trail(&mut self) {
        self.stardust(Color32::WHITE, |v| {
            let (a, b, c, d, t) = if v < 0.41 {
                (
                    vec2(0., 0.499),
                    vec2(0.21, 0.489),
                    vec2(0.45, 0.403),
                    vec2(0.395, 0.365),
                    v / 0.41,
                )
            } else if v < 0.64 {
                (
                    vec2(0.395, 0.365),
                    vec2(0.366, 0.34),
                    vec2(0.241, 0.396),
                    vec2(0.301, 0.421),
                    (v - 0.41) / 0.23,
                )
            } else {
                (
                    vec2(0.301, 0.421),
                    vec2(0.388, 0.453),
                    vec2(0.678, 0.375),
                    vec2(0.74, 0.334),
                    (v - 0.64) / 0.36,
                )
            };
            let u = 1. - t;
            a * u * u * u + b * 3. * u * u * t + c * 3. * u * t * t + d * t * t * t
        });
    }

    pub(super) fn balloon(&mut self) {
        let burn = (self.time * 0.78).sin().max(0.).powi(4);
        let p = self
            .rect
            .lerp_inside(super::daylight::basket(vec2(0.486, 0.59), self.time));
        self.halo(p, vec2(0.17, 0.106) * self.rect.size(), HONEY, 0.62 * burn);
        let blink = ((self.time * 0.154).fract() * TAU).sin().max(0.).powi(420);
        for x in [0.505, 0.547] {
            let radius = self.rect.size() * vec2(0.013, 0.0058);
            let tint = Color32::from_rgb(20, 17, 23).gamma_multiply((blink * 1.7).min(1.));
            self.oval(
                self.rect
                    .lerp_inside(super::daylight::basket(vec2(x, 0.672), self.time)),
                vec2(radius.x, 0.),
                vec2(0., radius.y),
                [tint; 2],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gull_wings_stay_joined_and_do_not_fold_through_a_full_stroke() {
        let shoulder = Pos2::new(60., 60.);
        for size in [6.25, 14., 55.] {
            for view in [0.33, 0.45, 0.57] {
                for burst in [0., 0.5, 1.] {
                    for frame in 0..96 {
                        let phase = frame as f32 * TAU / 96.;
                        let right = Vec2::angled(phase.sin() * 0.3) * size;
                        let wing = gull_wings(shoulder, right, view, phase, burst);
                        let [a, b] = wing[HALF_SPAN];
                        assert!(a.lerp(b, 0.5).distance(shoulder) < 0.001);
                        for (i, &[a, b]) in wing.iter().enumerate() {
                            let span = i.abs_diff(HALF_SPAN);
                            if span <= HALF_SPAN - 3 {
                                assert!(
                                    a.distance(b) > 1.,
                                    "pinch at {i}, size {size}, phase {phase}"
                                );
                            }
                            if span < HALF_SPAN {
                                // Both triangle edges have to advance across
                                // the chord, even at maximum wrist flexion.
                                let tangent = (b - a).rot90();
                                for (side, &p) in wing[i].iter().enumerate() {
                                    assert!((p - wing[i - 1][side]).dot(tangent) > 0.);
                                    assert!((wing[i + 1][side] - p).dot(tangent) > 0.);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
