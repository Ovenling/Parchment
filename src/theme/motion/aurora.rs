//! An auroral curtain is pinned to the mountain skyline. Long travelling
//! folds lift the base of the curtain; narrow field lines brighten at
//! different rates. The lake samples the very same folds, through waves.
use super::{
    AnimationLevel, Region, lit_vertex,
    surface::{Grid, Surface},
};
use eframe::egui::{Painter, Rect, TextureId, vec2};

struct Curtain {
    lift: f32,
    lean: f32,
    energy: f32,
    phase: f32,
}

impl Curtain {
    fn sample(x: f32, time: f32, lively: bool) -> Self {
        // The curtain spans the entire panorama. Keep large folds slow and
        // shallow, and let changes in light carry most of the movement.
        let (speed, strength, brightness) = if lively {
            (0.50, 0.32, 0.56)
        } else {
            (0.30, 0.12, 0.26)
        };
        let t = time * speed;
        let swell = (7.4 * x - 0.71 * t).sin();
        let fold = (17.6 * x + 1.06 * t + 1.24 * swell).sin();
        let pleat = (31. * x - 1.2 * t + fold * 1.5).sin();
        let ray = (131. * x + 2.27 * pleat + t * 2.74).sin();
        Self {
            lift: strength * (0.024 * swell + 0.013 * fold + 0.005 * pleat),
            lean: strength * (0.012 * fold + 0.005 * pleat),
            energy: brightness * (0.20 * fold + 0.14 * swell + 0.074 * ray),
            phase: brightness * (0.5 * pleat + 0.5 * (10.2 * x - 0.93 * t).cos()),
        }
    }

    fn tint(&self) -> [f32; 3] {
        let light = 0.98 + self.energy;
        [
            light + 0.15 * self.phase,
            light - 0.12 * self.phase,
            light + 0.094 * self.phase,
        ]
    }
}

// The green and violet columns follow the sky's illumination. The water
// surface supplies their much smaller, independent ripples.
fn columns(region: Region) -> [(f32, f32); 2] {
    if region == Region::Sidebar {
        [(0.686, 0.178), (0.86, 0.116)]
    } else {
        [(0.55, 0.136), (0.68, 0.065)]
    }
}

pub(super) fn lake_light(region: Region, time: f32, lively: bool) -> [f32; 2] {
    columns(region).map(|(center, _)| Curtain::sample(center, time, lively).energy * 0.34)
}

pub(super) fn lake_weights(region: Region, x: f32) -> [f32; 2] {
    columns(region).map(|(center, width)| (1. - ((x - center) / width).powi(2)).max(0.).powi(2))
}

fn ridge(x: f32, region: Region) -> f32 {
    // Conservative upper silhouette of the mountains, including trees.
    let points: &[(f32, f32)] = match region {
        Region::Editor => &[
            (0., 0.623),
            (0.139, 0.635),
            (0.29, 0.593),
            (0.415, 0.642),
            (0.5, 0.614),
            (0.57, 0.627),
            (0.653, 0.582),
            (0.8, 0.544),
            (0.963, 0.51),
            (1., 0.528),
        ],
        Region::Sidebar => &[
            (0., 0.548),
            (0.13, 0.504),
            (0.32, 0.559),
            (0.43, 0.55),
            (0.53, 0.58),
            (0.77, 0.543),
            (0.91, 0.545),
            (0.953, 0.493),
            (1., 0.514),
        ],
        _ => unreachable!(),
    };
    let i = points.partition_point(|&(u, _)| u < x).max(1);
    let (a, y) = points[i - 1];
    let (b, z) = points[i];
    y + (z - y) * (x - a) / (b - a)
}

pub(super) fn paint(
    painter: &Painter,
    rect: Rect,
    texture: TextureId,
    region: Region,
    time: f32,
    level: AnimationLevel,
) {
    let lively = level == AnimationLevel::Lively;
    let mut column = 0.;
    let mut storm = None;
    Surface::Sky(region).paint(
        painter,
        rect,
        texture,
        [time, f32::from(lively), 0., 0.],
        |mesh| sky(mesh, region),
        |[x, y, fade, v, left, right, top, floor]| {
            // The clear sky above the curtain is trimmed, so a column
            // can start partway down a field line.
            if x != column {
                column = x;
                storm = None;
            }
            let storm = storm.get_or_insert_with(|| Curtain::sample(x, time, lively));
            let altitude = (1. - v) * (floor - top);
            let range =
                (altitude / 0.07).min(1.) * fade * if region == Region::Ai { 0.38 } else { 1. };
            let origin = vec2(x, y);
            let lift = storm.lift + (v - 0.6) * storm.lean;
            let emission = origin + range * vec2(storm.lean * (0.6 + v), lift);
            let sample = vec2(emission.x.clamp(left, right), emission.y.clamp(top, floor));
            lit_vertex(rect, origin, sample, storm.tint(), fade * 0.87)
        },
    );
}

fn sky(mesh: &mut Grid, region: Region) {
    let mut floor = 0.;
    let mut ceiling = 0.;
    let mut band = |left: f32, right: f32, top: f32, bottom: f32, columns| {
        let window = region == Region::Ai;
        let edge = if window { 0.004 } else { 0.035 };
        mesh.band(if window { 16 } else { 28 }, columns, |v, u| {
            let x = left + (right - left) * u;
            if v == 0. {
                floor = if window { bottom } else { ridge(x, region) };
                // Follow the upper limit of the luminous band so the stars
                // in the clear sky above it don't travel with the curtain.
                ceiling = match region {
                    Region::Editor => 0.438 - 0.265 * x * x,
                    Region::Sidebar => 0.336 - 0.155 * x,
                    _ => top,
                };
            }
            let y = top + (floor - top) * v;
            let fade = (v.min(1. - v) * 6.)
                .min((y - ceiling) / if window { 0.009 } else { 0.083 })
                .min(u.min(1. - u) * (right - left) / edge)
                .clamp(0., 1.);
            [x, y, fade, v, left, right, top, floor]
        });
    };
    if region == Region::Ai {
        // Separate panes keep the window frame stationary.
        for (left, right) in [(0.32, 0.40), (0.42, 0.536), (0.56, 0.72)] {
            band(left, right, 0.382, 0.437, 24);
            band(left, right, 0.466, 0.543, 24);
        }
    } else {
        band(
            0.,
            1.,
            0.12,
            if region == Region::Editor { 0.66 } else { 0.58 },
            if region == Region::Editor { 156 } else { 106 },
        );
    }
}

#[test]
fn trimming_clear_sky_preserves_the_light_in_each_column() {
    use eframe::egui::{Context, LayerId, Pos2, Shape};
    let region = Region::Editor;
    let time = 2.25;
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(1088., 793.));
    let painter = Painter::new(Context::default(), LayerId::background(), rect);
    let mut full = Grid::default();
    sky(&mut full, region);
    paint(
        &painter,
        rect,
        TextureId::Managed(1),
        region,
        time,
        AnimationLevel::Lively,
    );
    let mut painted = false;
    painter.for_each_shape(|shape| {
        let Shape::Mesh(mesh) = &shape.shape else {
            return;
        };
        painted = true;
        assert!(mesh.vertices.len() < full.points.len() * 2 / 3);
        assert!(mesh.indices.len() < full.indices.len() * 2 / 3);
        let expected = full.points.iter().map(|&[x, y, fade, ..]| {
            let origin = vec2(x, y);
            let tint = Curtain::sample(x, time, true).tint();
            let vertex = lit_vertex(rect, origin, origin, tint, fade * 0.87);
            (vertex.pos, vertex.color)
        });
        let actual = mesh.vertices.iter().map(|v| (v.pos, v.color));
        assert!(
            expected
                .filter(|(_, c)| c.a() > 0)
                .eq(actual.filter(|(_, c)| c.a() > 0))
        );
    });
    assert!(painted);
}
