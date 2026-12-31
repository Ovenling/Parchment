//! The shooting star and lamps are registered to the native paintings.
//! Preserve that alignment through cover crops and sidebar resizes.
use super::{AnimationLevel, HONEY, Region, Scene, Theme, breeze, grid, layers::patch, lit_vertex};
use eframe::egui::{Color32, Mesh, Painter, Rect, TextureId, Vec2, vec2};
use std::f32::consts::{FRAC_PI_2, PI};

const SKY: Vec2 = vec2(402., 793.);
const HILLS: Vec2 = vec2(1072., 793.);

// Native artwork coordinates. The top of the moving region is the hook.
// Stop the sides inside the fixed posts and the bottom above the ground.
struct Lantern {
    hook: Vec2,
    flame: Vec2,
    bounds: [f32; 3], // left, right, bottom
    swing: f32,
}

const PAPER: Lantern = Lantern {
    hook: vec2(314., 214.),
    flame: vec2(315., 271.),
    bounds: [276., 354., 315.],
    swing: 0.078,
};
const TEA_HOUSE: Lantern = Lantern {
    hook: vec2(386., 378.),
    flame: vec2(386., 400.),
    bounds: [368., 405., 420.],
    swing: 0.073,
};
const PATH: [Lantern; 4] = [
    Lantern {
        hook: vec2(467., 592.),
        flame: vec2(466., 624.),
        bounds: [446.5, 490., 652.],
        swing: 0.062,
    },
    Lantern {
        hook: vec2(890., 527.),
        flame: vec2(890., 577.),
        bounds: [853., 928., 614.],
        swing: 0.074,
    },
    Lantern {
        hook: vec2(705., 558.),
        flame: vec2(704., 574.),
        bounds: [696., 714., 587.],
        swing: 0.051,
    },
    Lantern {
        hook: vec2(659., 515.),
        flame: vec2(658., 529.),
        bounds: [652.5, 668., 540.],
        swing: 0.046,
    },
];

fn suspended(theme: Theme, region: Region) -> Option<(Vec2, &'static [Lantern])> {
    match (theme, region) {
        (Theme::Sakura, Region::Sidebar) => Some((vec2(407., 793.), &[PAPER])),
        (Theme::Matcha, Region::Ai) => Some((vec2(482., 783.), &[TEA_HOUSE])),
        (Theme::Witchcraft, Region::Editor | Region::Inspector) => Some((HILLS, &PATH)),
        _ => None,
    }
}

impl Lantern {
    // Lag the wind with a small pendulum swing. Shorter pendants recover
    // faster. Use the same rigid rotation on the glass and its pool of light.
    fn pose(&self, size: Vec2, time: f32, lively: bool) -> impl Fn(Vec2) -> Vec2 {
        let x = self.hook.x / size.x;
        let lag = 0.21 + (self.flame.y - self.hook.y) * 0.004;
        let sway = 0.72 * breeze(time - lag, x) + 0.28 * (time / lag + x * 5.).sin();
        let angle = self.swing * sway * if lively { 1. } else { 0.48 };
        let down = vec2(angle.sin(), angle.cos());
        move |p| {
            let d = p - self.hook;
            self.hook + down.rot90() * d.x + down * d.y
        }
    }
}

pub(super) fn paint(
    painter: &Painter,
    rect: Rect,
    texture: TextureId,
    theme: Theme,
    region: Region,
    time: f32,
    level: AnimationLevel,
) {
    if let Some((size, lanterns)) = suspended(theme, region) {
        let mut mesh = Mesh::with_texture(texture);
        for lantern in lanterns {
            let [left, right, bottom] = lantern.bounds;
            let top = lantern.hook.y;
            let rotate = lantern.pose(size, time, level == AnimationLevel::Lively);
            // Blend only the narrow border around the silhouette. The lamp
            // and its suspension rotate together, leaving the bracket still.
            grid(&mut mesh, 9, 10, |u, v| {
                let p = vec2(left + (right - left) * u, top + (bottom - top) * v);
                let feather = ((u.min(1. - u) * 9.).min(v.min(1. - v) * 10.)).min(1.);
                let moved = p + (rotate(p) - p) * feather;
                lit_vertex(rect, moved / size, p / size, [1.; 3], feather)
            });
        }
        painter.add(mesh);
    }
    if (theme, region) != (Theme::Moonlit, Region::Sidebar) {
        return;
    }
    // Fill the original diagonal streak with neighboring clear sky.
    // Stay below the moonlit clouds and above the ridge below the star.
    let mut sky = Mesh::with_texture(texture);
    for (bounds, offset) in [
        ([187., 371., 217., 397.], vec2(-36., -25.)),
        ([208., 334., 279., 379.], vec2(-105., -13.)),
        ([274., 315., 342., 351.], vec2(-165., 4.)),
    ] {
        patch(&mut sky, rect, SKY, bounds, offset, 7.);
    }
    painter.add(sky);
}

impl Scene {
    pub(super) fn lights(&mut self, theme: Theme, region: Region, lively: bool, time: f32) {
        match (theme, region) {
            (Theme::Moonlit, Region::Sidebar) => self.falling_star(lively),
            (Theme::Witchcraft, Region::Editor | Region::Inspector) => {
                self.road_lamps(lively, time)
            }
            _ => {
                if let Some((size, lanterns)) = suspended(theme, region) {
                    for lantern in lanterns {
                        let at = lantern.pose(size, time, lively)(lantern.flame) / size;
                        self.lamp(at.x, at.y, HONEY);
                    }
                }
            }
        }
    }

    fn falling_star(&mut self, lively: bool) {
        let (period, flight) = if lively { (5.8, 4.3) } else { (9.2, 5.4) };
        let u = self.time.rem_euclid(period) / flight;
        if u >= 1. {
            return;
        }
        // Gravity bends the trail through the painted head (200, 385).
        // The star vanishes behind the ridge before it reaches the cat.
        let rect = self.rect;
        let path =
            |s: f32| rect.lerp_inside(vec2(396. - 300. * s, 300. + s * (90. + 63. * s)) / SKY);
        let fade = |s: f32| (s * 9.).clamp(0., 1.) * ((0.89 - s) * 7.).clamp(0., 1.);
        let unit = rect.width() / SKY.x;
        let length = if lively { 0.47 } else { 0.34 };
        let gold = Color32::from_rgb(255, 205, 86);
        let tail = |v: f32| {
            let s = u - v * length;
            let brightness = fade(s) * (1. - v).powi(2) * ((1. - u) * 5.).min(1.);
            (path(s), brightness)
        };
        for (width, light) in [(9., 0.20), (3., 0.98)] {
            self.ribbon(28, |v| {
                let (p, brightness) = tail(v);
                (
                    p,
                    vec2(0., unit * width * (1. - 0.67 * v)),
                    gold.additive().gamma_multiply(brightness * light),
                )
            });
        }
        // Sparks separate from the moving head, drift and burn out rather
        // than following the star in a rigid cluster.
        for i in 0..if lively { 36 } else { 16 } {
            let n = i as f32;
            let age = (self.time * (0.58 + 0.16 * n.cos()) + n * 0.618).fract();
            let (p, brightness) = tail(age);
            let wind = vec2(8. * n.sin(), 28. * (n * 2.4).cos() + 8. * age);
            self.spark(
                p + wind * age * unit,
                unit * (1.8 + 0.7 * n.sin()),
                HONEY,
                brightness * (age * 7.).min(1.),
            );
        }

        let head = path(u);
        let alpha = fade(u);
        let radius = unit * (11.8 + 0.75 * (self.time * 5.).sin());
        self.halo(head, Vec2::splat(2.5 * radius), HONEY, 0.55 * alpha);
        // Five golden points with a luminous core and an antialiased rim.
        let center = self.mesh.vertices.len() as u32;
        self.mesh
            .colored_vertex(head, Color32::from_rgb(255, 245, 176).gamma_multiply(alpha));
        for i in 0..10 {
            let dir = Vec2::angled(i as f32 * PI / 5. - FRAC_PI_2 + 0.86 * (u - 0.65));
            let r = radius * if i % 2 == 0 { 1. } else { 0.46 };
            let a = center + 1 + 2 * i;
            let b = center + 1 + (2 * i + 2) % 20;
            self.mesh
                .colored_vertex(head + dir * (r - 0.55), gold.gamma_multiply(alpha));
            self.mesh
                .colored_vertex(head + dir * (r + 1.), Color32::TRANSPARENT);
            self.mesh.add_triangle(center, a, b);
            self.mesh.add_triangle(a, a + 1, b);
            self.mesh.add_triangle(a + 1, b, b + 1);
        }
    }

    fn road_lamps(&mut self, lively: bool, time: f32) {
        // Flame center, glass radius, and the pool of light on the stones.
        let lamps = [
            (PATH[0].flame, 13., vec2(447., 667.)),
            (PATH[1].flame, 18., vec2(907., 624.)),
            (PATH[2].flame, 5.8, vec2(702., 593.)),
            (PATH[3].flame, 5.2, vec2(666., 546.)),
            (vec2(796., 508.), 4.1, vec2(805., 515.)),
            (vec2(837., 486.), 4.5, vec2(832., 501.)),
            (vec2(791., 471.), 3., vec2(795., 479.)),
            (vec2(730., 451.), 3.6, vec2(733., 461.)),
            (vec2(764., 437.), 3.2, vec2(768., 446.)),
            (vec2(789., 441.), 1.6, vec2(790., 444.)),
        ];
        let scale = self.rect.size() / HILLS;
        for (i, (origin, radius, ground)) in lamps.into_iter().enumerate() {
            // The painting supplies the steady flame. Vary only the
            // warm light around it so even the deepest dip stays lit.
            let glow = lamp_glow(self.time, i, lively);
            let drift = PATH.get(i).map_or(Vec2::ZERO, |lamp| {
                lamp.pose(HILLS, time, lively)(origin) - origin
            });
            let flame = self.rect.min + (origin + drift) * scale;
            let pool = self.rect.min + (ground + 0.5 * drift) * scale;
            let r = scale * radius;
            self.halo(flame, r * 3.4, HONEY, glow);
            self.halo(pool, r * vec2(4., 1.33), HONEY, 0.52 * glow);
        }
    }
}

fn lamp_glow(time: f32, index: usize, lively: bool) -> f32 {
    let n = index as f32;
    let phase = time * (1. + 0.09 * (n * 4.7).cos()) + n * 3.7;
    let wick = 0.58 * (2.8 * phase).sin() + 0.18 * (5.7 * phase).sin();
    let breeze = 0.24 * (1.3 * time - n * 0.42).cos();
    0.105 + (wick + breeze) * if lively { 0.078 } else { 0.04 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Pos2;

    #[test]
    fn suspended_lamps_keep_their_hook_and_length_as_they_swing() {
        for (theme, region) in [
            (Theme::Witchcraft, Region::Editor),
            (Theme::Sakura, Region::Sidebar),
            (Theme::Matcha, Region::Ai),
        ] {
            let (size, lamps) = suspended(theme, region).unwrap();
            for lamp in lamps {
                let length = (lamp.flame - lamp.hook).length();
                for lively in [false, true] {
                    let mut reach = 0_f32;
                    for frame in 0..360 {
                        let rotate = lamp.pose(size, frame as f32 / 30., lively);
                        assert_eq!(rotate(lamp.hook), lamp.hook);
                        let at = rotate(lamp.flame);
                        assert!(((at - lamp.hook).length() - length).abs() < 0.001);
                        reach = reach.max((at.x - lamp.flame.x).abs());
                    }
                    assert!(reach > 0.02 && reach < 5.);
                }
            }
        }
    }

    #[test]
    fn lantern_glow_is_bounded_and_changes_gently_at_30_hz() {
        for lively in [false, true] {
            for i in 0..10 {
                let mut last = lamp_glow(0., i, lively);
                for frame in 1..900 {
                    let next = lamp_glow(frame as f32 / 30., i, lively);
                    assert!((0.02..0.19).contains(&next));
                    assert!((next - last).abs() < 0.01);
                    last = next;
                }
            }
        }
    }

    #[test]
    fn the_star_itself_descends_in_both_modes() {
        for lively in [false, true] {
            let head = |time| {
                let mut scene = Scene::new(Rect::from_min_size(Pos2::ZERO, SKY), time);
                scene.falling_star(lively);
                // Only the head is opaque. The tail and sparks add light.
                scene
                    .mesh
                    .vertices
                    .iter()
                    .find(|v| v.color.a() == 255)
                    .unwrap()
                    .pos
            };
            let (a, b, c) = (head(1.), head(2.), head(3.));
            assert!(a.x > b.x && b.x > c.x);
            assert!(a.y < b.y && b.y - a.y < c.y - b.y);
        }
    }
}
