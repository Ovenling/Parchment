//! The painted surface supplies the reflected colors. A pair of travelling
//! wave trains changes the sampled reflection and its brightness in concert.
//! Shorelines are measured in the full painting, before any panel cropping.
use super::{
    AnimationLevel, Region, Theme, aurora, lit_vertex,
    surface::{Grid, Surface},
};
use eframe::egui::{Painter, Rect, TextureId, vec2};

type Bank = [f32; 3]; // height, left edge, right edge

pub(super) fn channel(theme: Theme, region: Region) -> &'static [Bank] {
    use Region::{Ai, Editor, Sidebar};
    use Theme::*;
    match (theme, region) {
        (Moonlit, Editor) => &[
            [0.767, 0., 0.858],
            [0.81, 0., 0.83],
            [0.854, 0.045, 0.79],
            [0.88, 0.16, 0.716],
            [0.925, 0.30, 0.62],
            [0.946, 0.434, 0.57],
        ],
        (Sakura, Editor) => &[
            [0.719, 0.25, 0.74],
            [0.76, 0.205, 0.696],
            [0.79, 0., 0.62],
            [0.84, 0., 0.562],
            [0.91, 0., 0.492],
            [1., 0., 0.492],
        ],
        (Sakura, Sidebar) => &[
            [0.715, 0.554, 0.735],
            [0.754, 0.451, 1.],
            [0.784, 0.45, 1.],
            [0.846, 0.60, 1.],
            [0.903, 0.394, 1.],
            [1., 0., 1.],
        ],
        (Aurora, Editor) => &[
            [0.754, 0.39, 0.71],
            [0.775, 0.04, 0.72],
            [0.797, 0.038, 0.937],
            [0.84, 0.028, 0.86],
            [0.887, 0., 0.645],
            [0.935, 0., 0.556],
            [0.968, 0., 0.292],
            [1., 0., 0.183],
        ],
        (Aurora, Sidebar) => &[
            [0.662, 0.436, 0.848],
            [0.706, 0.425, 0.743],
            [0.724, 0.422, 1.],
            [0.804, 0.537, 1.],
            [0.868, 0.704, 1.],
            [0.91, 0.917, 1.],
        ],
        (Matcha, Ai) => &[
            [0.693, 0.379, 0.584],
            [0.727, 0.35, 0.696],
            [0.787, 0.234, 0.652],
            [0.884, 0.236, 0.682],
            [0.938, 0.362, 0.602],
        ],
        (Synthwave, Editor) => &[
            [0.686, 0.155, 0.63],
            [0.72, 0.184, 0.84],
            [0.751, 0.19, 0.645],
            [0.803, 0.286, 0.545],
            [0.855, 0.29, 0.391],
        ],
        (Riviera, Editor) => &[
            [0.678, 0., 0.45],
            [0.708, 0., 0.664],
            [0.735, 0., 0.823],
            [0.803, 0., 0.758],
            [0.864, 0.015, 0.634],
            [0.896, 0.142, 0.448],
            [0.947, 0.257, 0.362],
        ],
        (Riviera, Sidebar) => &[
            [0.563, 0.496, 0.636],
            [0.585, 0.495, 1.],
            [0.617, 0.488, 1.],
            [0.65, 0.5, 0.677],
        ],
        (Riviera, Ai) => &[
            [0.647, 0., 0.19],
            [0.668, 0., 0.385],
            [0.736, 0., 0.517],
            [0.776, 0., 0.653],
            [0.802, 0.278, 0.666],
            [0.875, 0.416, 0.485],
        ],
        (Woodland, Editor) => &[
            [0.825, 0.397, 0.598],
            [0.855, 0.297, 0.664],
            [0.88, 0.49, 0.721],
            [0.909, 0.604, 0.777],
        ],
        (Woodland, Sidebar) => &[
            [0.708, 0.72, 0.772],
            [0.756, 0.676, 0.936],
            [0.777, 0.717, 0.80],
        ],
        (Woodland, Ai) => &[
            [0.812, 0.286, 0.45],
            [0.827, 0.327, 0.536],
            [0.859, 0.404, 0.565],
        ],
        _ => &[],
    }
}

// Hold solid objects inside the water still, with a feather of approximately
// one wavelet at their edges. Coordinates are normalized to the painting.
fn clearance(theme: Theme, region: Region, x: f32, y: f32) -> f32 {
    let island = |cx: f32, cy: f32, rx: f32, ry: f32| {
        (((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) - 1.).clamp(0., 1.)
    };
    match (theme, region) {
        (Theme::Aurora, Region::Editor) => {
            // Keep the pilings and narrow reflections under the dock steady.
            let pier = ((0.726 - x) / 0.035).clamp(0., 1.);
            pier.min(island(0.10, 0.827, 0.054, 0.013))
                .min(island(0.286, 0.82, 0.119, 0.025))
                .min(island(0.424, 0.855, 0.031, 0.012))
                .min(island(0.16, 0.902, 0.133, 0.036))
        }
        (Theme::Riviera, Region::Editor) => island(0.211, 0.706, 0.051, 0.057),
        (Theme::Riviera, Region::Sidebar) => island(0.795, 0.67, 0.12, 0.058),
        (Theme::Matcha, Region::Ai) => island(0.243, 0.814, 0.147, 0.03)
            .min(island(0.482, 0.821, 0.099, 0.03))
            .min(island(0.458, 0.883, 0.127, 0.032)),
        _ => 1.,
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
    let banks = channel(theme, region);
    let (Some(first), Some(last)) = (banks.first(), banks.last()) else {
        return;
    };
    let height = last[0] - first[0];
    let water = Rect::from_min_max(
        rect.lerp_inside(vec2(0., first[0])),
        rect.lerp_inside(vec2(1., last[0])),
    );
    if !water.intersects(painter.clip_rect()) {
        return;
    }

    let lively = level == AnimationLevel::Lively;
    let strength = if lively { 1. } else { 0.54 };
    let t = time * if lively { 1. } else { 0.7 };
    let ratio = rect.aspect_ratio();
    let sea = theme == Theme::Riviera;
    let swell = if sea { 1.28 } else { 1. };
    let lake = theme == Theme::Aurora;
    let [glow_a, glow_b] = if lake {
        aurora::lake_light(region, time, lively)
    } else {
        [0.; 2]
    };
    Surface::Water(theme, region).paint(
        painter,
        rect,
        texture,
        [t, strength * swell, glow_a, glow_b],
        |mesh| shoreline(mesh, theme, region, banks, height),
        |[x, y, edge, depth, z, a, b, _]| {
            let uv = vec2(x, y);
            let angle = x * ratio;
            let cross = (angle * 20. - 0.81 * t).sin();
            let (h1, n1) = (z * 167. + angle * 8. + 0.87 * cross - 2.07 * t).sin_cos();
            let (h2, n2) = (z * 263. - angle * 19. + 1.3 * h1 - 2.83 * t).sin_cos();
            let (h3, n3) = (z * 411. + angle * 31. + 0.76 * h2 + 3.26 * t).sin_cos();
            let slope = 0.58 * n1 + 0.3 * n2 + 0.12 * n3;
            let lift = 0.58 * h1 + 0.27 * h2 + 0.15 * h3;
            let amplitude = edge * strength * swell * (0.48 + 0.52 * depth);
            if lake {
                // Short crests break the reflection vertically. The large
                // sky folds affect its light, never its horizontal position.
                let shift = vec2(0.0018 * slope / ratio, 0.0035 * lift) * amplitude;
                let light = (1. + a * glow_a + b * glow_b)
                    * (1. + amplitude * (0.145 * slope + 0.066 * n3));
                return lit_vertex(rect, uv, uv + shift, [light; 3], edge * 0.92);
            }
            let shift = vec2(0.006 * slope / ratio, 0.0029 * lift) * amplitude;
            let light = 1. + (slope * 0.145 + 0.05 * n3) * amplitude;
            lit_vertex(rect, uv, uv + shift, [light; 3], edge * 0.83)
        },
    );
}

fn shoreline(mesh: &mut Grid, theme: Theme, region: Region, banks: &[Bank], height: f32) {
    let rows = (height * 312.).ceil() as usize;
    let columns = if region == Region::Editor { 66 } else { 44 };
    let mut index = 1;
    mesh.band(columns, rows, |u, depth| {
        // Perspective compression puts the closest crests further apart.
        let y = banks[0][0] + height * depth * (0.65 + 0.35 * depth);
        while index + 1 < banks.len() && y > banks[index][0] {
            index += 1;
        }
        let [ay, ax, bx] = banks[index - 1];
        let [by, cx, dx] = banks[index];
        let v = (y - ay) / (by - ay);
        let left = ax + (cx - ax) * v;
        let right = bx + (dx - bx) * v;
        let x = left + (right - left) * u;
        let edge = (depth.min(1. - depth) * 14.)
            .min(u.min(1. - u) * 16.)
            .clamp(0., 1.)
            * clearance(theme, region, x, y);
        let [a, b] = if theme == Theme::Aurora {
            aurora::lake_weights(region, x)
        } else {
            [0.; 2]
        };
        [x, y, edge, depth, depth * height, a, b, 0.]
    });
}
