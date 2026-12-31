//! Witchcraft's anchored foliage in the painting's coordinates.
//! A gust travels across the scene; flexible tips lag behind the stem.

use super::{AnimationLevel, Region, Theme, breeze, grid, lit_vertex};
use eframe::egui::{Mesh, Painter, Rect, Vec2, load::SizedTexture, vec2};

struct Plant {
    root: Vec2,
    tip: Vec2,
    width: f32,
    sway: f32,
    field: bool,
}

impl Plant {
    const fn new(root: [f32; 2], tip: [f32; 2], width: f32, sway: f32) -> Self {
        Self {
            root: vec2(root[0], root[1]),
            tip: vec2(tip[0], tip[1]),
            width,
            sway,
            field: false,
        }
    }

    const fn field(mut self) -> Self {
        self.field = true;
        self
    }

    fn draw(&self, mesh: &mut Mesh, rect: Rect, size: Vec2, time: f32, strength: f32) {
        let stem = self.tip - self.root;
        let length = stem.length();
        let up = stem / length;
        let mut side = up.rot90();
        if side.dot(vec2(1., -0.28)) < 0. {
            side = -side;
        }
        // Leave enough room to ease back into the still background, even
        // on a thin trailing vine in the strongest part of a gust.
        let sway = self.sway.min(0.24 * self.width) * strength;
        let twist = (0.5 * length / self.width).min(1.);
        let phase = self.root.dot(vec2(0.041, 0.017));
        let delay = (length / 280.).min(0.65);
        let mut joint = self.root;
        let mut cross = side;
        let mut flutter = 0.;
        // Eight equal-length segments to the tip and two rows of feathering
        // beyond it. The trunk does not translate when a gust passes.
        grid(mesh, if self.field { 16 } else { 10 }, 10, |u, v| {
            let h = v * 1.25;
            let r = (u - 0.5) * 2.5;
            if u == 0. && h > 0. {
                let t = (h - 0.0625).min(1.);
                let wind = breeze(time - t * delay, (self.root.x + stem.x * t) / size.x);
                let leaf = (time * 2.7 + phase - 2.5 * t).sin();
                let angle = (0.84 * wind + 0.16 * leaf) * t * 2. * sway / length;
                let (sin, cos) = angle.sin_cos();
                joint += (up * cos + side * sin) * (length / 8.);
                // Wide flower beds consist of several independently rooted
                // stalks, whereas leaves on one branch turn with the stem.
                if !self.field {
                    cross = side + (side * (cos - 1.) - up * sin) * twist;
                }
                flutter = sway * t * t * if self.field { 0.32 } else { 0.10 };
            }
            let offset = r * self.width;
            let p = self.root + stem * h + side * offset;
            let bend = flutter * (time * 2.1 + phase + r * 4.8 - h * 2.9).sin();
            let moved = joint + cross * (offset + bend);
            let weight = ((1.25 - r.abs()) / 0.45).min((1.25 - h) * 4.).clamp(0., 1.);
            let alpha = (2. * weight).min(1.) * (h * 4.).min(1.);
            lit_vertex(
                rect,
                (p + (moved - p) * weight) / size,
                p / size,
                [1.; 3],
                alpha,
            )
        });
    }
}

fn plants(theme: Theme, region: Region) -> &'static [Plant] {
    match (theme, region) {
        (Theme::Witchcraft, Region::Editor | Region::Inspector) => ROAD,
        (Theme::Witchcraft, Region::Sidebar) => BOOKS,
        (Theme::Witchcraft, Region::Ai) => IVY,
        _ => &[],
    }
}

pub(super) fn paint(
    painter: &Painter,
    rect: Rect,
    image: SizedTexture,
    theme: Theme,
    region: Region,
    time: f32,
    level: AnimationLevel,
) {
    let plants = plants(theme, region);
    if plants.is_empty() {
        return;
    }
    let mut mesh = Mesh::with_texture(image.id);
    let strength = if level == AnimationLevel::Lively {
        1.
    } else {
        0.48
    };
    for plant in plants {
        let bounds = Rect::from_two_pos(
            rect.lerp_inside(plant.root / image.size),
            rect.lerp_inside(plant.tip / image.size),
        )
        .expand(
            (plant.width * 1.25 + (plant.tip - plant.root).length() * 0.25) * rect.height()
                / image.size.y,
        );
        if bounds.intersects(painter.clip_rect()) {
            plant.draw(&mut mesh, rect, image.size, time, strength);
        }
    }
    if !mesh.is_empty() {
        painter.add(mesh);
    }
}

// The stems beside the path stop short of lantern brackets and crystals.
const ROAD: &[Plant] = &[
    Plant::new([56., 793.], [105., 626.], 49., 4.2),
    Plant::new([31., 786.], [4., 670.], 34., 3.1),
    Plant::new([121., 791.], [172., 709.], 24., 3.),
    Plant::new([404., 698.], [398., 633.], 26., 2.8),
    Plant::new([500., 690.], [499., 647.], 18., 1.8).field(),
    Plant::new([491., 549.], [497., 457.], 40., 1.4),
    Plant::new([732., 417.], [742., 335.], 32., 1.3),
    Plant::new([1044., 372.], [1045., 233.], 27., 2.1),
    Plant::new([657., 792.], [603., 719.], 18., 3.2),
    Plant::new([664., 792.], [673., 646.], 34., 4.5).field(),
    Plant::new([695., 784.], [712., 691.], 19., 3.2),
    Plant::new([835., 710.], [744., 634.], 24., 3.8),
    Plant::new([846., 719.], [810., 566.], 30., 4.3),
    Plant::new([1009., 677.], [1004., 493.], 32., 4.7).field(),
    Plant::new([1026., 620.], [1058., 445.], 19., 4.),
    Plant::new([996., 669.], [955., 583.], 20., 2.8),
];
const BOOKS: &[Plant] = &[
    Plant::new([379., 208.], [300., 240.], 19., 1.9),
    Plant::new([376., 221.], [371., 342.], 20., 2.4),
    Plant::new([1., 491.], [29., 551.], 17., 1.2),
];
const IVY: &[Plant] = &[
    Plant::new([66., 205.], [31., 262.], 29., 1.3),
    Plant::new([18., 281.], [69., 359.], 31., 1.5),
    Plant::new([33., 333.], [35., 470.], 19., 2.3),
    Plant::new([114., 262.], [130., 346.], 15., 1.7),
    Plant::new([195., 197.], [163., 289.], 24., 1.9),
    Plant::new([225., 211.], [243., 265.], 23., 1.4),
    Plant::new([278., 175.], [311., 235.], 26., 1.5),
    Plant::new([407., 163.], [430., 230.], 26., 1.6),
    Plant::new([2., 692.], [61., 710.], 27., 1.3),
    Plant::new([157., 784.], [140., 731.], 44., 1.4).field(),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hanging_and_upright_stems_bend_from_a_fixed_root_in_both_modes() {
        let size = vec2(320., 320.);
        let rect = Rect::from_min_size(Default::default(), size);
        for plant in [
            Plant::new([150., 250.], [140., 70.], 40., 4.),
            Plant::new([150., 65.], [160., 250.], 14., 4.),
            Plant::new([150., 250.], [150., 130.], 100., 4.).field(),
        ] {
            for strength in [0.48, 1.] {
                let mut max_travel = 0_f32;
                for frame in 0..150 {
                    let mut mesh = Mesh::default();
                    plant.draw(&mut mesh, rect, size, frame as f32 / 30., strength);
                    for v in &mesh.vertices {
                        let source = v.uv.to_vec2() * size;
                        let travel = (v.pos.to_vec2() - source).length();
                        if (source - plant.root).length() < 0.01 {
                            assert!(travel < 0.001);
                        }
                        if (source - plant.tip).length() < 0.01 {
                            max_travel = max_travel.max(travel);
                        }
                    }
                }
                assert!((1.5..5.).contains(&(max_travel / strength)));
            }
        }
    }

    #[test]
    fn only_witchcraft_has_swaying_foliage() {
        for theme in Theme::ALL {
            for region in [
                Region::Sidebar,
                Region::Editor,
                Region::Inspector,
                Region::Ai,
            ] {
                assert_eq!(
                    !plants(theme, region).is_empty(),
                    theme == Theme::Witchcraft
                );
            }
        }
    }

    #[test]
    fn foliage_stays_unfolded_in_a_gust() {
        let size = Vec2::splat(2048.);
        let rect = Rect::from_min_size(Default::default(), size);
        for region in [Region::Sidebar, Region::Editor, Region::Ai] {
            for plant in plants(Theme::Witchcraft, region) {
                // Include the feathering outside the frame in the check.
                let padding = Vec2::splat(384.);
                let padded = Plant {
                    root: plant.root + padding,
                    tip: plant.tip + padding,
                    ..*plant
                };
                for time in [0.25, 1., 1.75, 2.5, 3.25, 4., 5.] {
                    let mut mesh = Mesh::default();
                    padded.draw(&mut mesh, rect, size, time, 1.);
                    for tri in mesh.indices.chunks_exact(3) {
                        let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[tri[i] as usize]);
                        let before = (b.uv - a.uv).rot90().dot(c.uv - a.uv);
                        let after = (b.pos - a.pos).rot90().dot(c.pos - a.pos);
                        assert!(before * after > 0., "{region:?} at {:?}", plant.root);
                    }
                }
            }
        }
    }
}
