//! Time-sampled overlays for the illustrated backgrounds. All effects live
//! in the artwork's coordinates, so cropping, scrolling a long note, or
//! skipping a frame never reseeds a scene.
mod aurora;
mod butterfly;
mod daylight;
mod festival;
mod flight;
mod foliage;
#[cfg(not(windows))]
mod gpu;
#[cfg(not(windows))]
pub(crate) use gpu::shutdown_renderer;
mod insects;
mod lagoon;
mod layers;
mod lights;
mod scenes;
mod sea_space;
mod smoke;
mod surface;
mod water;
mod weather;
mod windmill;

use super::{Region, Theme, appearance::AnimationLevel};
use eframe::egui::{
    Color32, LayerId, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2, cache::FramePublisher,
    epaint::Vertex, load::SizedTexture, vec2,
};
use std::{
    f32::consts::{PI, TAU},
    sync::{Arc, LazyLock},
};

const HONEY: Color32 = Color32::from_rgb(255, 182, 79);
const PEARL: Color32 = Color32::from_rgb(194, 222, 255);
const ROSE: Color32 = Color32::from_rgb(255, 164, 191);
const AQUA: Color32 = Color32::from_rgb(86, 239, 222);
const IRIS: Color32 = Color32::from_rgb(196, 160, 255);

// Hold the daylight flock in a resting pose without starting a clock.
pub(super) fn still(painter: &Painter, rect: Rect, theme: Theme) {
    if matches!(theme, Theme::Wildflower | Theme::Riviera) {
        let mut scene = Scene::new(rect, 0.);
        scene.flock(theme, Region::Ai, AnimationLevel::Off);
        painter.with_clip_rect(rect).add(scene.mesh);
    }
}

// A regular grid shares the vertices between neighboring triangles.
fn grid(mesh: &mut Mesh, columns: usize, rows: usize, vertex: impl FnMut(f32, f32) -> Vertex) {
    append_grid(&mut mesh.vertices, &mut mesh.indices, columns, rows, vertex);
}

fn append_grid<T>(
    vertices: &mut Vec<T>,
    indices: &mut Vec<u32>,
    columns: usize,
    rows: usize,
    mut vertex: impl FnMut(f32, f32) -> T,
) {
    let stride = columns as u32 + 1;
    vertices.reserve((columns + 1) * (rows + 1));
    indices.reserve(columns * rows * 6);
    for row in 0..=rows {
        for col in 0..=columns {
            let i = vertices.len() as u32;
            vertices.push(vertex(
                col as f32 / columns as f32,
                row as f32 / rows as f32,
            ));
            if row > 0 && col > 0 {
                indices.extend([i - stride - 1, i - stride, i - 1, i - 1, i - stride, i]);
            }
        }
    }
}

// Premultiplied color permits local emission as well as attenuation.
// At unit gain a stationary point has exactly the underlying color.
fn lit_vertex(rect: Rect, position: Vec2, sample: Vec2, gain: [f32; 3], alpha: f32) -> Vertex {
    let [r, g, b] = gain.map(|c| (alpha * c * 255.).round() as u8);
    Vertex {
        pos: rect.lerp_inside(position.clamp(Vec2::ZERO, Vec2::splat(1.))),
        uv: sample.clamp(Vec2::ZERO, Vec2::splat(1.)).to_pos2(),
        color: Color32::from_rgba_premultiplied(r, g, b, (alpha * 255.).round() as u8),
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Sample {
    rect: Rect,
    clip: Rect,
    image: SizedTexture,
    theme: Theme,
    time: f32,
    level: AnimationLevel,
    // A successful probe or a renderer failure switches paths even if
    // the clock is paused on the same frame.
    #[cfg(not(windows))]
    accelerated: bool,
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
    let clip = rect.intersect(painter.clip_rect());
    if !clip.is_positive() || !rect.is_finite() || !time.is_finite() || !painter.is_visible() {
        return;
    }
    let painter = painter.with_clip_rect(clip);
    // The inspector uses a different crop of the editor's scene.
    let region = if region == Region::Inspector {
        Region::Editor
    } else {
        region
    };
    let sample = Sample {
        rect,
        clip,
        image,
        theme,
        time,
        level,
        #[cfg(not(windows))]
        accelerated: gpu::active(),
    };
    if painter.opacity() < 1. {
        draw(&painter, region, sample);
        return;
    }
    // A 120 Hz display can paint the same sample four times; typing pauses
    // the clock for even longer. Only retain the last sample per surface.
    type Frames = FramePublisher<(LayerId, Region, [u32; 2]), (Sample, Arc<[Shape]>)>;
    let layer = painter.layer_id();
    let key = (layer, region, [clip.min.x.to_bits(), clip.min.y.to_bits()]);
    let ctx = painter.ctx();
    let cached = ctx.memory_mut(|m| {
        let frames = m.caches.cache::<Frames>();
        let (_, shapes) = frames.get(&key).filter(|(last, _)| *last == sample)?;
        let shapes = shapes.clone();
        frames.set(key, (sample, shapes.clone()));
        // Replaying the shapes bypasses Surface::paint. Keep the source
        // grids alive too, or the next animation tick has to rebuild them.
        if theme == Theme::Aurora
            || (theme, region) == (Theme::Lagoon, Region::Ai)
            || !water::channel(theme, region).is_empty()
        {
            let grids = m.caches.cache::<surface::Grids>();
            let crop = surface::Crop::new(rect, clip);
            let mut retain = |surface| {
                if let Some(grid) = grids.get(&(surface, crop)) {
                    grids.set((surface, crop), grid.clone());
                }
            };
            if theme == Theme::Aurora {
                retain(surface::Surface::Sky(region));
            }
            retain(surface::Surface::Water(theme, region));
        }
        Some(shapes)
    });
    if let Some(shapes) = cached {
        painter.extend(shapes.iter().cloned());
        return;
    }
    let start = ctx.graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
    draw(&painter, region, sample);
    // Copy only shape handles from the motion pass. Mesh storage stays
    // shared and all overlays on this surface use the same clip rectangle.
    let shapes = ctx.graphics(|g| {
        g.get(layer).map(|list| {
            list.all_entries()
                .skip(start)
                .map(|entry| {
                    debug_assert_eq!(entry.clip_rect, clip);
                    entry.shape.clone()
                })
                .collect::<Arc<[_]>>()
        })
    });
    if let Some(shapes) = shapes {
        ctx.memory_mut(|m| m.caches.cache::<Frames>().set(key, (sample, shapes)));
    }
}

fn draw(painter: &Painter, region: Region, sample: Sample) {
    let Sample {
        rect,
        image,
        theme,
        time,
        level,
        ..
    } = sample;
    let texture = image.id;
    foliage::paint(painter, rect, image, theme, region, time, level);
    layers::behind(painter, rect, texture, theme, region);
    lights::paint(painter, rect, texture, theme, region, time, level);
    sea_space::behind(painter, rect, texture, theme, region);
    if theme == Theme::DeepSea {
        sea_space::fins(
            painter,
            rect,
            texture,
            region,
            time,
            level == AnimationLevel::Lively,
        );
    }
    if theme == Theme::Aurora {
        aurora::paint(painter, rect, texture, region, time, level);
    }
    if theme == Theme::Lagoon {
        lagoon::paint(painter, rect, texture, region, time, level);
    }
    water::paint(painter, rect, texture, theme, region, time, level);
    daylight::paint(painter, rect, texture, theme, region, time, level);
    if theme == Theme::Wildflower && region == Region::Editor && level == AnimationLevel::Lively {
        windmill::paint(painter, rect, texture, time);
    }
    let mesh = render(rect, sample.clip, theme, region, time, level);
    if !mesh.is_empty() {
        painter.add(mesh);
    }
    if theme == Theme::Moonlit && region == Region::Sidebar {
        cat_tail(painter, rect, time);
    }
}

// Artwork landmarks in the native 402 x 793 coordinate system of moonlit-sidebar.
// The upper and lower bricks overlap the stationary silhouette. Complete that
// small section of the chimney before drawing the moving tail over it.
fn cat_tail(painter: &Painter, rect: Rect, time: f32) {
    let scale = rect.size() / vec2(402., 793.);
    let at = |x, y| rect.min + vec2(x, y) * scale;
    let brick = Color32::from_rgb(82, 43, 83);
    let mortar = Color32::from_rgb(27, 17, 55);
    let rim = Color32::from_rgb(109, 57, 89);
    for (x0, y0, x1, y1, color) in [
        (115., 535., 141., 558., brick),
        (115., 557., 132., 563., mortar),
        (112., 563., 130., 585., brick),
        (143., 575., 157., 585., brick),
        (114., 585., 157., 587., rim),
        (117., 587., 155., 604., Color32::from_rgb(63, 40, 79)),
        (145., 587., 147., 604., mortar),
    ] {
        painter.rect_filled(Rect::from_min_max(at(x0, y0), at(x1, y1)), 0., color);
    }

    // Integrate the tangent along a chain of fixed-length segments. The base
    // stays anchored, while a smaller delayed curl reaches the tip.
    let angles = [-0.65, -0.51, -0.3, -0.08, 0.03, 0.54, 1.39, 2.13, 3.33];
    let mut joint = at(134., 531.);
    let mut path = Vec::with_capacity(33);
    path.push(joint);
    for i in 0..32 {
        let s = (i as f32 + 0.5) / 32.;
        let bend = 0.34 * (time * 0.72 - 2.3 * s).sin() + 0.19 * (time * 1.23 - 1.75 * s).sin();
        let curl = 0.38 * (time * 2.1 - 4.2 * s).sin();
        let j = i / 4;
        let angle = angles[j]
            + (angles[j + 1] - angles[j]) * (s * 8.).fract()
            + s * bend
            + s.powi(3) * curl;
        joint += vec2(angle.sin(), angle.cos()) * 3. * scale;
        path.push(joint);
    }
    let fur = Color32::from_rgb(13, 14, 36);
    let width = 10.6 * (scale.x * scale.y).sqrt();
    painter.line(path, Stroke::new(width, fur));
    painter.circle_filled(joint, 0.5 * width, fur);
}

// A shared travelling gust keeps the branches and hanging lamps in step
// across adjacent panes. The lamps and branches apply their own inertia.
fn breeze(time: f32, x: f32) -> f32 {
    let t = time - 1.3 * x;
    0.59 * (1.31 * t).sin() + 0.27 * (2.27 * t + 0.8).sin() + 0.14 * (3.42 * t - 0.54).cos()
}

fn render(
    rect: Rect,
    clip: Rect,
    theme: Theme,
    region: Region,
    raw_time: f32,
    level: AnimationLevel,
) -> Mesh {
    // Stagger the surfaces rather than mirroring particle positions.
    let time = raw_time
        + match region {
            Region::Editor | Region::Inspector => 0.,
            Region::Sidebar => 2.3,
            Region::Ai => 5.7,
        };
    let mut art = Scene::new(rect, time);
    art.clip = clip;
    let editor = matches!(region, Region::Editor | Region::Inspector);
    let ai = matches!(region, Region::Ai);
    let lively = level == AnimationLevel::Lively;
    art.lights(theme, region, lively, raw_time);
    art.sea_space(theme, region, lively);
    match theme {
        Theme::Moonlit | Theme::Orbit => {
            art.stars();
            if editor {
                art.meteor();
                if matches!(theme, Theme::Moonlit) {
                    art.lamp(0.86, 0.59, HONEY);
                } else {
                    art.lamp(0.794, 0.606, HONEY);
                }
            } else if matches!(theme, Theme::Moonlit) {
                if ai {
                    art.lamp(0.92, 0.76, HONEY);
                } else {
                    art.lamp(0.7, 0.68, HONEY);
                    art.lamp(0.95, 0.77, HONEY);
                }
            }
        }
        Theme::Woodland => art.fireflies(if ai {
            AQUA
        } else {
            Color32::from_rgb(254, 237, 99)
        }),
        Theme::Sakura => {
            art.drift(if ai { IRIS } else { ROSE });
            if ai {
                art.lamp(0.44, 0.43, PEARL);
            } else if editor {
                art.lamp(0.9, 0.41, HONEY);
            }
        }
        Theme::DeepSea => {
            art.bubbles(if ai { IRIS } else { AQUA });
            if ai {
                art.lamp(0.65, 0.67, IRIS);
            }
        }
        Theme::Ember => {
            if ai {
                art.snow();
            } else if editor {
                art.drift(HONEY);
                art.steam(0.841, 0.729, 0.14, 0.40, lively);
                art.chimney(theme, lively);
            } else {
                art.flame(0.67, 0.59);
            }
        }
        Theme::Aurora => {
            if ai {
                art.lamp(0.2, 0.68, HONEY);
                art.steam(0.89, 0.761, 0.094, 0., lively);
            } else {
                if editor {
                    art.chimney(theme, lively);
                }
                art.snow();
            }
        }
        Theme::Witchcraft => {
            art.fireflies(if ai { AQUA } else { IRIS });
            if !editor && !ai {
                art.lamp(0.81, 0.51, HONEY);
                art.lamp(0.7, 0.58, HONEY);
            } else if ai {
                art.lamp(0.34, 0.65, AQUA);
            }
        }
        Theme::Matcha => {
            if ai {
                art.drift(IRIS);
            } else if editor {
                art.drift(Color32::from_rgb(211, 232, 120));
                art.mist(0.54, -0.035);
            } else {
                art.steam(0.395, 0.615, 0.223, -0.042, lively);
            }
        }
        Theme::Synthwave => {
            if ai {
                art.lamp(0.84, 0.56, AQUA);
                art.lamp(0.2, 0.59, ROSE);
            } else if editor {
                art.traffic();
            } else {
                art.lamp(0.4, 0.744, ROSE);
                art.lamp(0.65, 0.744, ROSE);
                art.stars();
            }
        }
        Theme::Riviera => art.flock(theme, region, level),
        Theme::Wildflower if ai => {
            art.flock(theme, region, level);
            if lively {
                art.fireflies(Color32::from_rgb(255, 230, 167));
            }
        }
        Theme::Wildflower => art.butterflies(editor, lively),
        Theme::KoiGarden => art.koi_garden(region, lively),
        Theme::Snowbound => art.snowbound(region, lively),
        Theme::Lavender => art.lavender(region, lively),
        Theme::Honeycomb => art.honeycomb(region, lively),
        Theme::Lagoon => art.lagoon(region, lively),
        Theme::Saffron => art.saffron(region, lively),
        Theme::Midway | Theme::Glowstone | Theme::AirMail | Theme::Maple | Theme::Patisserie => {
            art.festival(theme, region, lively);
        }
        Theme::CloudNine => {
            if editor {
                art.flock(theme, region, level);
                if lively {
                    art.rays(vec2(0.39, 0.72), vec2(0.40, 0.38), HONEY);
                }
            } else if ai {
                art.lamp(0.755, 0.31, Color32::WHITE);
                if lively {
                    art.paper_trail();
                }
            } else {
                art.lamp(0.48, 0.61, HONEY);
                if lively {
                    art.balloon();
                }
            }
        }
        Theme::Graphite
        | Theme::Oled
        | Theme::Porcelain
        | Theme::Linen
        | Theme::SeaGlass
        | Theme::Indigo
        | Theme::Pine
        | Theme::Aubergine
        | Theme::Cinder
        | Theme::Rosewood
        | Theme::Slate
        | Theme::Mist
        | Theme::Petal
        | Theme::Almond
        | Theme::Lilac
        | Theme::Sage => {}
    }
    art.daylight(theme, region, lively);
    if lively {
        art.lively(theme, region);
    }
    art.mesh
}

struct Scene {
    rect: Rect,
    clip: Rect,
    time: f32,
    scale: f32,
    mesh: Mesh,
}

// Fade a particle out before its periodic path wraps.
fn envelope(u: f32) -> f32 {
    (u.min(1. - u) * 6.).clamp(0., 1.).powi(2)
}

impl Scene {
    fn new(rect: Rect, time: f32) -> Self {
        Self {
            rect,
            clip: rect,
            time,
            scale: (rect.size().min_elem() / 320.).clamp(0.65, 1.55),
            mesh: Mesh::default(),
        }
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.rect.lerp_inside(vec2(x, y))
    }

    // Test the whole subject before building its wings, fins or petals.
    // Include the soft fringe of the silhouette drawn by strip().
    fn visible(&self, center: Pos2, radius: f32) -> bool {
        self.clip.expand(radius + 1.).contains(center)
    }

    // A soft ellipse, including the feathered edge, in one triangle fan.
    // Interpolating in the mesh avoids the snap of pixel-aligned primitives.
    fn halo(&mut self, p: Pos2, radius: Vec2, color: Color32, intensity: f32) {
        let light = color.additive().gamma_multiply(intensity);
        if light == Color32::TRANSPARENT || !self.clip.expand2(radius).contains(p) {
            return;
        }
        static RING: LazyLock<[Vec2; 12]> =
            LazyLock::new(|| std::array::from_fn(|i| Vec2::angled(i as f32 * TAU / 12.)));
        let center = self.mesh.vertices.len() as u32;
        self.mesh.colored_vertex(p, light);
        for (i, &d) in RING.iter().enumerate() {
            let i = i as u32;
            self.mesh
                .colored_vertex(p + d * radius, Color32::TRANSPARENT);
            self.mesh
                .add_triangle(center, center + i + 1, center + (i + 1) % 12 + 1);
        }
    }

    fn spark(&mut self, p: Pos2, radius: f32, color: Color32, intensity: f32) {
        self.halo(p, Vec2::splat(radius * 4.), color, 0.26 * intensity);
        self.halo(p, Vec2::splat(radius), color, intensity);
    }

    // Emit a lit band with feathered sides. Consecutive cross sections share
    // their edge, even where the trail doubles back.
    fn ribbon(&mut self, steps: u32, point: impl Fn(f32) -> (Pos2, Vec2, Color32)) {
        for i in 0..=steps {
            let (p, normal, color) = point(i as f32 / steps as f32);
            let j = self.mesh.vertices.len() as u32;
            self.mesh.colored_vertex(p - normal, Color32::TRANSPARENT);
            self.mesh.colored_vertex(p, color);
            self.mesh.colored_vertex(p + normal, Color32::TRANSPARENT);
            if i > 0 {
                for k in [j, j + 1] {
                    self.mesh.add_triangle(k - 3, k - 2, k);
                    self.mesh.add_triangle(k, k - 2, k + 1);
                }
            }
        }
    }

    // A shaded silhouette with a soft fringe on both edges. Filtering at
    // the outline prevents tiny wing veins and feather tips flickering
    // between adjacent pixels on lower-density displays.
    fn strip(&mut self, steps: u32, colors: [Color32; 2], section: impl Fn(f32) -> [Pos2; 2]) {
        let mut prev = section(0.);
        let mut current = prev;
        for i in 0..=steps {
            let next = if i < steps {
                section((i + 1) as f32 / steps as f32)
            } else {
                current
            };
            let [a, b] = current;
            let width = b - a;
            let edge = |k: usize| {
                let normal = (next[k] - prev[k]).rot90().normalized();
                let sign = if width == Vec2::ZERO {
                    normal.dot(next[1] - next[0] + (prev[1] - prev[0])).signum()
                } else {
                    normal.dot(width).signum()
                };
                normal * sign * 0.63
            };
            let (l, r) = (edge(0), edge(1));
            let coverage = (width.length() / 1.26).min(1.);
            let start = self.mesh.vertices.len() as u32;
            self.mesh.colored_vertex(a - l, Color32::TRANSPARENT);
            self.mesh
                .colored_vertex(a + l * coverage, colors[0].gamma_multiply(coverage));
            self.mesh
                .colored_vertex(b - r * coverage, colors[1].gamma_multiply(coverage));
            self.mesh.colored_vertex(b + r, Color32::TRANSPARENT);
            if i > 0 {
                for j in start..start + 3 {
                    self.mesh.add_triangle(j - 4, j - 3, j);
                    self.mesh.add_triangle(j - 3, j, j + 1);
                }
            }
            prev = current;
            current = next;
        }
    }

    fn stars(&mut self) {
        for i in 0..19 {
            let n = i as f32;
            let p = self.at((0.1 + 0.618 * n).fract(), 0.12 + 0.36 * (0.37 * n).fract());
            let phase = self.time * (0.52 + 0.047 * n) + 2.3 * n;
            let pulse = (0.5 + 0.5 * phase.sin()).powi(7);
            let color = if i % 3 == 0 { HONEY } else { PEARL };
            self.spark(p, 1.65 * self.scale, color, 0.14 + pulse * 0.69);
            let ray = vec2(0.9, self.scale * (2.2 + 3.2 * pulse));
            self.halo(p, ray, color, pulse * 0.48);
            self.halo(p, ray.yx(), color, pulse * 0.48);
        }
    }

    fn meteor(&mut self) {
        // Leave enough quiet sky between successive trails.
        let u = (self.time - 1.8).rem_euclid(15.6) / 1.9;
        if u >= 1. {
            return;
        }
        let from = self.at(0.94, 0.26);
        let path = self.at(0.62, 0.45) - from;
        let head = from + u * path;
        self.ribbon(10, |v| {
            let alpha = 0.64 * envelope(u) * (1. - v).powi(2);
            (
                head - v * 0.4 * path,
                vec2(0.5, 1.6),
                HONEY.additive().gamma_multiply(alpha),
            )
        });
        self.spark(head, 2.6 * self.scale, HONEY, envelope(u));
    }

    fn fireflies(&mut self, color: Color32) {
        for i in 0..16 {
            let n = i as f32;
            let angle = self.time * (0.38 + 0.016 * n) + n * 3.1;
            let x = (n * 0.618).fract() * 0.82 + 0.09;
            let y = (n * 0.391).fract() * 0.43 + 0.34;
            let p = self.at(x + 0.053 * angle.sin(), y + 0.067 * (angle * 1.53).cos());
            let pulse = (0.5 + 0.5 * (1.75 * angle + n).sin()).powi(2);
            self.spark(p, self.scale * (1.5 + pulse), color, pulse);
        }
    }

    // Curled petals and narrow leaves project onto a turning spine. Their
    // undersides darken as the wind rolls them edge-on.
    fn drift(&mut self, tint: Color32) {
        for i in 0..13 {
            let n = i as f32;
            let u = (n * 0.618 + self.time / (10. + 0.42 * n)).fract();
            let gust = self.time * 0.54 - 2.5 * u;
            let flutter = n + u * (10. + 0.9 * n);
            let x = (n * 0.726).fract() * 0.83 + 0.16 - u * 0.14;
            let p = self.at(
                x + gust.sin() * 0.035 + flutter.sin() * 0.046,
                0.12 + 0.78 * u + 0.022 * (flutter * 1.4).cos(),
            );
            if !self.visible(p, 14. * self.scale) {
                continue;
            }
            let axis = Vec2::angled(n + flutter.sin() * 0.86 + 2.1 * u)
                * self.scale
                * (4.5 + 2.6 * (0.792 * n).fract());
            let roll = (flutter * 2.17 + gust.cos()).cos();
            let color = tint.gamma_multiply(envelope(u) * (0.62 + 0.15 * roll));
            self.ribbon(8, |v| {
                let curve = (PI * v).sin();
                let center = p + axis * (2. * v - 1.) + axis.rot90() * (0.22 * curve);
                let width = (0.21 + roll.abs() * 0.71) * curve * (0.62 + v * 0.72);
                (center, axis.rot90() * width, color)
            });
        }
    }

    fn bubbles(&mut self, color: Color32) {
        for i in 0..16 {
            let n = i as f32;
            let u = (n * 0.381 + self.time / (9. + n * 0.52)).fract();
            let x = 0.08 + (n * 0.615).fract() * 0.83 + 0.016 * (n + 15. * u).cos();
            let p = self.at(x, 0.86 - 0.77 * u);
            let radius = self.scale * (1.1 + (n * 0.52).fract() * 3.2 + u);
            if !self.visible(p, radius + 1.3) {
                continue;
            }
            let shine = envelope(u);
            self.ribbon(16, |v| {
                let dir = Vec2::angled(TAU * v);
                let light = 0.18 - 0.1 * dir.x - 0.07 * dir.y;
                (
                    p + dir * radius,
                    dir * 0.93,
                    color.additive().gamma_multiply(shine * light),
                )
            });
            self.halo(
                p - Vec2::splat(0.61 * radius),
                Vec2::splat(1.3),
                PEARL,
                shine * 0.54,
            );
        }
    }

    fn lamp(&mut self, x: f32, y: f32, color: Color32) {
        let t = self.time + 5.8 * x;
        let pulse = 0.1 + 0.056 * (1.58 * t).sin() + 0.03 * (3.26 * t).cos();
        self.halo(self.at(x, y), Vec2::splat(34. * self.scale), color, pulse);
    }

    fn flame(&mut self, x: f32, y: f32) {
        let t = self.time;
        let pulse =
            0.12 + 0.044 * (3.1 * t).sin() + 0.023 * (6.9 * t).cos() + 0.015 * (11. * t).sin();
        self.halo(self.at(x, y), vec2(80., 65.) * self.scale, HONEY, pulse);
        for i in 0..9 {
            let n = i as f32;
            let rise = (n * 0.76 + t / (3.3 + 0.26 * n)).fract();
            let wind = 0.032 * (n + 8. * rise).sin();
            let p = self.at(x + (0.58 * n).sin() * 0.061 + wind, y - 0.31 * rise);
            self.spark(p, 1.45 * self.scale, HONEY, 0.65 * envelope(rise));
        }
    }

    // Each filament samples the same upward-travelling eddies. The column
    // spreads as it rises and dissipates before the top of the plume.
    fn steam(&mut self, x: f32, y: f32, height: f32, wind: f32, lively: bool) {
        let t = self.time * if lively { 2.65 } else { 1.28 } + x * 7.;
        let h = self.rect.height() * height;
        let source = self.at(x, y);
        let curl = if lively { 0.115 } else { 0.082 };
        let tint = Color32::from_rgb(255, 232, 193);

        for layer in 0..if lively { 7 } else { 4 } {
            let n = layer as f32;
            let haze = layer == 0;
            let width = if haze {
                0.08
            } else {
                0.012 + 0.006 * (n * 3.7).cos()
            };
            self.ribbon(42, |v| {
                let a = 13. * v - t;
                let b = 7. * v - 0.68 * t;
                let eddy = (a + 0.54 * b.cos()).sin() + 0.48 * b.cos();
                let thread = if haze {
                    0.
                } else {
                    (2.1 * n + b + 0.65 * a.sin()).cos()
                };
                let dx = wind * v.powf(1.4)
                    + curl * (1. - (-14. * v * v).exp()) * eddy
                    + (0.009 + 0.064 * v) * thread;
                let w = width * (0.44 + v * 1.8);
                let alpha = (v * 14.).min(1.)
                    * (1. - v).powf(1.3)
                    * if haze {
                        0.4
                    } else {
                        0.19 + 0.085 * (n + a).sin()
                    };
                (
                    source + h * vec2(dx, -v),
                    vec2(w * h, 0.),
                    tint.gamma_multiply(alpha),
                )
            });
        }
    }

    fn snow(&mut self) {
        for i in 0..18 {
            let n = i as f32;
            let u = (n * 0.74 + self.time / (14. + n * 0.5)).fract();
            let x = 0.11 + 0.78 * (0.39 * n).fract() + (u * 8. + n).sin() * 0.07;
            self.halo(
                self.at(x, 0.1 + 0.73 * u),
                Vec2::splat(1.9 * self.scale),
                PEARL,
                0.46 * envelope(u),
            );
        }
    }

    fn mist(&mut self, top: f32, spacing: f32) {
        for i in 0..5 {
            let n = i as f32;
            let u = (n * 0.23 + self.time / (29. + 4. * n)).fract();
            let p = self.at(u, top + n * spacing);
            self.halo(
                p,
                self.rect.size() * vec2(0.14, 0.041),
                Color32::WHITE,
                0.21 * envelope(u),
            );
        }
    }

    fn traffic(&mut self) {
        // Two connected cubic curves follow the waterfront highway around
        // the bay. As headlights approach the near bank their trails widen.
        let road = |u: f32| {
            let (a, b, c, d, v) = if u < 0.69 {
                (
                    vec2(0.252, 1.),
                    vec2(0.47, 0.866),
                    vec2(0.9, 0.788),
                    vec2(0.93, 0.75),
                    u / 0.69,
                )
            } else {
                (
                    vec2(0.93, 0.75),
                    vec2(0.978, 0.699),
                    vec2(0.8, 0.678),
                    vec2(0.67, 0.677),
                    (u - 0.69) / 0.31,
                )
            };
            let r = 1. - v;
            a * r.powi(3) + b * 3. * r * r * v + c * 3. * v * v * r + d * v.powi(3)
        };
        let rect = self.rect;
        let scale = self.scale;
        for i in 0..6 {
            let n = i as f32;
            let u = (self.time / (8. + 0.28 * n) + n * 0.376).fract();
            let (dir, tint) = if i % 2 == 0 { (1., ROSE) } else { (-1., AQUA) };
            self.ribbon(6, |j| {
                let s = (u - j * 0.038).max(0.);
                let v = if dir > 0. { s } else { 1. - s };
                let tangent = rect.size() * (road(v + 0.001) - road(v - 0.001));
                let normal = tangent.rot90().normalized() * scale;
                let alpha = 0.65 * envelope(u) * (1. - j);
                let pos = rect.lerp_inside(road(v)) + normal * dir * 2.1;
                (
                    pos,
                    normal * (2.3 - 1.15 * v),
                    tint.additive().gamma_multiply(alpha),
                )
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Shape, TextureId, pos2};

    #[test]
    fn reusing_a_sample_keeps_static_grids_until_the_scene_closes() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1088., 793.));
        let frame = |time| {
            ctx.run_ui(Default::default(), |ui| {
                if let Some(time) = time {
                    paint(
                        ui.painter(),
                        rect,
                        SizedTexture::new(TextureId::Managed(1), rect.size()),
                        Theme::Aurora,
                        Region::Inspector,
                        time,
                        AnimationLevel::Lively,
                    );
                }
            })
            .drop_without_applying_deltas();
            ctx.memory_mut(|m| {
                let grids = m.caches.cache::<surface::Grids>();
                [
                    surface::Surface::Sky(Region::Editor),
                    surface::Surface::Water(Theme::Aurora, Region::Editor),
                ]
                .map(|s| grids.get(&(s, surface::Crop::default())).cloned())
            })
        };
        let first = frame(Some(1.));
        frame(Some(1.));
        let next = frame(Some(2.));
        for (a, b) in first.into_iter().zip(next) {
            assert!(Arc::ptr_eq(&a.unwrap(), &b.unwrap()));
        }
        assert!(frame(None).iter().all(Option::is_none));
    }

    #[test]
    fn split_chat_panes_can_reuse_their_own_paused_motion() {
        let ctx = egui::Context::default();
        let frame = || {
            let output = ctx.run_ui(Default::default(), |ui| {
                for left in [0., 400.] {
                    let rect = Rect::from_min_size(pos2(left, 0.), vec2(400., 720.));
                    paint(
                        ui.painter(),
                        rect,
                        SizedTexture::new(TextureId::Managed(1), rect.size()),
                        Theme::Woodland,
                        Region::Ai,
                        1.,
                        AnimationLevel::Subtle,
                    );
                }
            });
            let particles = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Mesh(m) if m.texture_id == TextureId::default() => Some(m.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            output.drop_without_applying_deltas();
            particles
        };
        let first = frame();
        let reused = frame();
        assert_eq!(first.len(), 2);
        assert_eq!(reused.len(), 2);
        assert!(first.iter().zip(&reused).all(|(a, b)| Arc::ptr_eq(a, b)));
    }

    #[test]
    fn hidden_star_glows_skip_their_triangle_fans() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800., 600.));
        let mut scene = Scene::new(rect, 0.);
        scene.halo(rect.center(), Vec2::splat(6.), HONEY, 0.);
        scene.halo(pos2(-10., 300.), Vec2::splat(6.), HONEY, 1.);
        assert!(scene.mesh.is_empty());
        scene.halo(pos2(-4., 300.), Vec2::splat(6.), HONEY, 1.);
        assert_eq!(scene.mesh.indices.len(), 36);
    }

    fn visible_triangles(mesh: &Mesh, clip: Rect) -> Vec<[Vertex; 3]> {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|tri| tri.map(|i| mesh.vertices[i as usize]))
            .filter(|tri| Rect::from_points(&tri.map(|v| v.pos)).intersects(clip))
            .collect()
    }

    #[test]
    fn narrow_panes_skip_hidden_subjects_without_changing_visible_triangles() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1280., 840.));
        let clip = Rect::from_min_size(pos2(880., 0.), vec2(400., 840.));
        for theme in [
            Theme::Sakura,
            Theme::Snowbound,
            Theme::Riviera,
            Theme::Wildflower,
            Theme::Honeycomb,
            Theme::Lagoon,
            Theme::DeepSea,
            Theme::Lavender,
            Theme::Maple,
        ] {
            let mut saved = 0;
            for time in [0., 1.4, 3., 7., 13.] {
                let draw = |clip| {
                    render(
                        rect,
                        clip,
                        theme,
                        Region::Editor,
                        time,
                        AnimationLevel::Lively,
                    )
                };
                let full = draw(rect);
                let cropped = draw(clip);
                assert_eq!(
                    visible_triangles(&full, clip),
                    visible_triangles(&cropped, clip),
                    "{theme:?} at {time}"
                );
                saved += full.vertices.len() - cropped.vertices.len();
            }
            assert!(saved > 100, "{theme:?}: saved {saved} vertices");
        }
    }

    #[test]
    fn cpu_water_only_animates_vertices_near_the_visible_crop() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(pos2(-100., 32.), vec2(1200., 900.));
        let water = |clip| {
            let painter = Painter::new(ctx.clone(), LayerId::background(), clip);
            let mut mesh = None;
            water::paint(
                &painter,
                rect,
                TextureId::Managed(1),
                Theme::Sakura,
                Region::Editor,
                2.,
                AnimationLevel::Lively,
            );
            painter.for_each_shape(|s| {
                if let Shape::Mesh(m) = &s.shape {
                    mesh = Some(m.clone());
                }
            });
            mesh.unwrap()
        };
        let full = water(rect);
        let clip = Rect::from_min_size(pos2(260., 0.), vec2(200., 1000.));
        let crop = water(clip);
        assert!(crop.vertices.len() < full.vertices.len() / 2);
        assert_eq!(
            visible_triangles(&full, clip),
            visible_triangles(&crop, clip)
        );
        assert_eq!(full, water(rect));
    }

    #[test]
    fn motion_reuses_the_same_sample_and_invalidates_on_input_changes() {
        let ctx = egui::Context::default();
        let panel = Rect::from_min_size(Pos2::ZERO, vec2(1088., 793.));
        let frame = |clip, id, time, level| {
            let result = ctx.run_ui(Default::default(), |ui| {
                let painter = ui.painter().with_clip_rect(clip);
                paint(
                    &painter,
                    panel,
                    SizedTexture::new(TextureId::Managed(id), panel.size()),
                    Theme::Aurora,
                    Region::Editor,
                    time,
                    level,
                );
            });
            let mesh = result
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Mesh(m) if m.texture_id == TextureId::Managed(id) => Some(m.clone()),
                    _ => None,
                })
                .unwrap();
            result.drop_without_applying_deltas();
            mesh
        };
        let lively = AnimationLevel::Lively;
        let a = frame(panel, 1, 1., lively);
        let b = frame(panel, 1, 1., lively);
        assert!(Arc::ptr_eq(&a, &b));
        let c = frame(panel, 1, 2., lively);
        assert!(!Arc::ptr_eq(&b, &c));
        let d = frame(panel.shrink(20.), 1, 2., lively);
        assert!(!Arc::ptr_eq(&c, &d));
        let e = frame(panel.shrink(20.), 1, 2., AnimationLevel::Subtle);
        assert!(!Arc::ptr_eq(&d, &e));
        frame(panel.shrink(20.), 2, 2., AnimationLevel::Subtle);
    }

    #[test]
    fn only_illustrated_themes_emit_motion_in_every_panel() {
        let rect = Rect::from_min_size(pos2(20., 40.), vec2(316., 408.));
        for theme in Theme::ALL {
            for region in [
                Region::Sidebar,
                Region::Editor,
                Region::Inspector,
                Region::Ai,
            ] {
                // Include both the colored geometry and the textured
                // surfaces. An animated lake can change independently of
                // the stars and windows above it.
                let frame = |time, level| {
                    let painter =
                        Painter::new(egui::Context::default(), egui::LayerId::background(), rect);
                    paint(
                        &painter,
                        rect,
                        SizedTexture::new(TextureId::Managed(1), vec2(1200., 960.)),
                        theme,
                        region,
                        time,
                        level,
                    );
                    let mut meshes = vec![];
                    painter.for_each_shape(|s| {
                        if let Shape::Mesh(mesh) = &s.shape {
                            assert!(mesh.is_valid());
                            assert!(
                                mesh.vertices
                                    .iter()
                                    .all(|v| v.pos.is_finite() && v.uv.is_finite())
                            );
                            meshes.push(mesh.clone());
                        }
                    });
                    meshes
                };
                let mut prior = vec![];
                for level in [AnimationLevel::Subtle, AnimationLevel::Lively] {
                    let a = frame(4.25, level);
                    let b = frame(4.25 + 1. / 30., level);
                    assert_eq!(!a.is_empty(), theme.illustrated());
                    assert_eq!(
                        a != b,
                        theme.illustrated(),
                        "{theme:?} {region:?} {level:?}"
                    );
                    assert_eq!(
                        a != prior,
                        theme.illustrated(),
                        "{theme:?} {region:?} {level:?}"
                    );
                    assert!(a == frame(4.25, level));
                    let count: usize = a.iter().map(|m| m.vertices.len()).sum();
                    // Includes the sky and water grids. Independent of display resolution.
                    assert!(count < 12000, "{theme:?} {region:?} {count}");
                    prior = a;
                }
            }
        }
    }

    #[test]
    fn overlays_survive_phone_and_chat_crops() {
        let ctx = egui::Context::default();
        for theme in [
            Theme::KoiGarden,
            Theme::Snowbound,
            Theme::Lavender,
            Theme::Honeycomb,
            Theme::Lagoon,
            Theme::Saffron,
            Theme::Midway,
            Theme::Glowstone,
            Theme::AirMail,
            Theme::Maple,
            Theme::Patisserie,
        ] {
            for (region, size, focus, visible) in [
                (
                    Region::Editor,
                    vec2(1120., 800.),
                    vec2(0.84, 0.5),
                    vec2(346., 800.),
                ),
                (
                    Region::Inspector,
                    vec2(1120., 800.),
                    vec2(0.18, 0.5),
                    vec2(346., 800.),
                ),
                (
                    Region::Sidebar,
                    vec2(391., 800.),
                    vec2(0.56, 0.5),
                    vec2(205., 800.),
                ),
                (
                    Region::Ai,
                    vec2(452., 800.),
                    vec2(0.5, 0.6),
                    vec2(452., 236.),
                ),
            ] {
                let rect = Rect::from_min_size(pos2(-70., 21.), size);
                let crop = Rect::from_center_size(rect.lerp_inside(focus), visible);
                let layer =
                    egui::LayerId::new(egui::Order::Background, egui::Id::unique((theme, region)));
                let painter = Painter::new(ctx.clone(), layer, crop);
                let texture = TextureId::Managed(1);
                if region == Region::Ai {
                    still(&painter, rect, theme);
                    painter.for_each_shape(|_| panic!("unexpected resting overlay in {theme:?}"));
                }
                for level in [AnimationLevel::Subtle, AnimationLevel::Lively] {
                    for t in [0., 2.75, 8., 11.5] {
                        paint(
                            &painter,
                            rect,
                            SizedTexture::new(texture, size),
                            theme,
                            region,
                            t,
                            level,
                        );
                    }
                }
                let mut visible_frames = 0;
                painter.for_each_shape(|s| {
                    assert_eq!(s.clip_rect, crop.intersect(rect));
                    if theme == Theme::Lagoon
                        && region == Region::Ai
                        && matches!(s.shape, Shape::Callback(_))
                    {
                        return;
                    }
                    let Shape::Mesh(mesh) = &s.shape else {
                        panic!("expected a single overlay")
                    };
                    if theme != Theme::Lagoon || !matches!(region, Region::Ai | Region::Sidebar) {
                        assert_ne!(mesh.texture_id, texture);
                    }
                    if mesh
                        .vertices
                        .iter()
                        .any(|v| v.color != Color32::TRANSPARENT && crop.contains(v.pos))
                    {
                        visible_frames += 1;
                    }
                });
                assert!(
                    visible_frames >= 6,
                    "{theme:?} {region:?}: {visible_frames} of 8"
                );
            }
        }
    }

    #[test]
    fn moving_subjects_stay_registered_to_their_artwork_when_cropped() {
        let ctx = egui::Context::default();
        let panel = Rect::from_min_size(Pos2::ZERO, vec2(392., 835.));
        for (theme, region, size) in [
            (Theme::Moonlit, Region::Sidebar, vec2(402., 793.)),
            (Theme::DeepSea, Region::Sidebar, vec2(395., 793.)),
            (Theme::DeepSea, Region::Editor, vec2(1177., 793.)),
            (Theme::Lagoon, Region::Sidebar, vec2(363., 801.)),
            (Theme::Lagoon, Region::Ai, vec2(452., 801.)),
            (Theme::Matcha, Region::Sidebar, vec2(412., 783.)),
            (Theme::Orbit, Region::Editor, vec2(1173., 793.)),
            (Theme::Orbit, Region::Sidebar, vec2(397., 793.)),
            (Theme::Aurora, Region::Editor, vec2(1088., 793.)),
            (Theme::Aurora, Region::Sidebar, vec2(400., 793.)),
            (Theme::CloudNine, Region::Sidebar, vec2(351., 887.)),
            (Theme::CloudNine, Region::Ai, vec2(550., 941.)),
            (Theme::Riviera, Region::Sidebar, vec2(436., 784.)),
            (Theme::Riviera, Region::Editor, vec2(1057., 784.)),
            (Theme::Ember, Region::Editor, vec2(1048., 793.)),
            (Theme::Aurora, Region::Ai, vec2(479., 793.)),
            (Theme::Wildflower, Region::Sidebar, vec2(400., 793.)),
            (Theme::Wildflower, Region::Editor, vec2(1123., 793.)),
            (Theme::CloudNine, Region::Editor, vec2(1024., 887.)),
        ] {
            let layer =
                egui::LayerId::new(egui::Order::Background, egui::Id::unique((theme, region)));
            let painter = Painter::new(ctx.clone(), layer, panel);
            let rect = Rect::from_min_size(panel.max - size, size);
            let texture = TextureId::Managed(1);
            paint(
                &painter,
                rect,
                SizedTexture::new(texture, size),
                theme,
                region,
                0.8,
                AnimationLevel::Lively,
            );
            let mut restored = false;
            painter.for_each_shape(|s| {
                assert_eq!(s.clip_rect, rect.intersect(panel));
                if let Shape::Mesh(mesh) = &s.shape
                    && mesh.texture_id == texture
                {
                    restored = true;
                    assert!(mesh.is_valid());
                    for v in &mesh.vertices {
                        assert!(Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)).contains(v.uv));
                        assert!(rect.contains(v.pos));
                    }
                }
            });
            assert!(restored, "{theme:?} {region:?}");
        }
    }

    #[test]
    fn matcha_steam_never_replaces_the_ceramic_rim() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(412., 783.));
        let painter = Painter::new(egui::Context::default(), egui::LayerId::background(), rect);
        layers::behind(
            &painter,
            rect,
            TextureId::Managed(1),
            Theme::Matcha,
            Region::Sidebar,
        );
        let mut bottom = 0_f32;
        painter.for_each_shape(|s| bottom = bottom.max(s.shape.visual_bounding_rect().bottom()));
        // The first pixels of the lip are on row 479 of the painting.
        assert!((450.0..479.0).contains(&bottom));
    }

    #[test]
    fn aurora_has_local_ripples_without_dragging_the_ice_or_pier() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1088., 793.));
        for level in [AnimationLevel::Subtle, AnimationLevel::Lively] {
            let frame = |time| {
                let painter =
                    Painter::new(egui::Context::default(), egui::LayerId::background(), rect);
                let texture = TextureId::Managed(1);
                aurora::paint(&painter, rect, texture, Region::Editor, time, level);
                water::paint(
                    &painter,
                    rect,
                    texture,
                    Theme::Aurora,
                    Region::Editor,
                    time,
                    level,
                );
                let mut surfaces = Vec::new();
                painter.for_each_shape(|s| {
                    if let Shape::Mesh(m) = &s.shape {
                        surfaces.push(m.clone());
                    }
                });
                surfaces
            };
            let a = frame(0.);
            let b = frame(2.);
            assert_eq!(a.len(), 2);
            assert!(a[0].calc_bounds().bottom() < 530.);
            assert!(a[1].calc_bounds().top() > 590.);
            for (i, (before, after)) in a.iter().zip(b.iter()).enumerate() {
                assert_eq!(before.vertices.len(), after.vertices.len());
                let pairs = before.vertices.iter().zip(after.vertices.iter());
                assert!(pairs.clone().all(|(a, b)| a.pos == b.pos));
                if i == 0 {
                    assert!(pairs.clone().filter(|(a, b)| a.uv != b.uv).count() > 100);
                } else {
                    // Waves move the reflection by a few texels at most.
                    assert!(
                        pairs
                            .clone()
                            .filter(|(a, b)| a.uv.distance(b.uv) > 0.0006)
                            .count()
                            > 100
                    );
                    for vertex in &before.vertices {
                        let movement = rect.lerp_inside(vertex.uv.to_vec2()) - vertex.pos;
                        assert!(movement.x.abs() <= 1.5 && movement.y.abs() <= 2.8);
                    }
                    // The pier and cabin lights remain anchored.
                    assert!(
                        pairs
                            .clone()
                            .filter(|(a, _)| a.uv.x >= 0.75)
                            .all(|(a, b)| a.color == b.color && a.uv == b.uv)
                    );
                }
                assert!(pairs.filter(|(a, b)| a.color != b.color).count() > 100);
            }
        }
    }

    #[test]
    fn tail_moves_with_a_fixed_root_and_length_at_phone_scale() {
        let bounds = Rect::from_min_size(pos2(8., 21.), vec2(201., 396.5));
        let ctx = egui::Context::default();
        let painter = Painter::new(ctx, egui::LayerId::background(), bounds);
        for t in [0., 2.] {
            paint(
                &painter,
                bounds,
                SizedTexture::new(TextureId::default(), vec2(402., 793.)),
                Theme::Moonlit,
                Region::Sidebar,
                t,
                AnimationLevel::Lively,
            );
        }
        let mut tips = vec![];
        painter.for_each_shape(|s| {
            if let Shape::Path(path) = &s.shape {
                assert_eq!(path.points[0], pos2(75., 286.5));
                let length: f32 = path.points.windows(2).map(|p| p[0].distance(p[1])).sum();
                assert!((length - 48.).abs() < 0.01);
                tips.push(*path.points.last().unwrap());
            }
        });
        assert_eq!(tips.len(), 2);
        assert!(tips[0].distance(tips[1]) > 3.);
    }

    #[test]
    fn phone_crop_clips_without_rescaling_or_restarting_particles() {
        let rect = Rect::from_min_size(pos2(-135., 80.), vec2(640., 320.));
        let panel = Rect::from_min_size(Pos2::ZERO, vec2(360., 800.));
        let ctx = egui::Context::default();
        let painter = Painter::new(ctx, egui::LayerId::background(), panel);
        paint(
            &painter,
            rect,
            SizedTexture::new(TextureId::Managed(1), vec2(1031., 793.)),
            Theme::Sakura,
            Region::Editor,
            9.,
            AnimationLevel::Subtle,
        );
        paint(
            &painter,
            rect.translate(vec2(0., 900.)),
            SizedTexture::new(TextureId::Managed(1), vec2(1031., 793.)),
            Theme::Sakura,
            Region::Editor,
            9.,
            AnimationLevel::Subtle,
        );
        paint(
            &painter,
            rect,
            SizedTexture::new(TextureId::Managed(1), vec2(1031., 793.)),
            Theme::Graphite,
            Region::Editor,
            9.,
            AnimationLevel::Subtle,
        );
        let mut particles = 0;
        let mut textured = 0;
        let mut probes = 0;
        painter.for_each_shape(|s| {
            assert_eq!(s.clip_rect, panel.intersect(rect));
            if let Shape::Callback(callback) = &s.shape {
                // The first paint probes Glow while retaining a CPU mesh.
                assert_eq!(callback.rect, rect);
                probes += 1;
                return;
            }
            let Shape::Mesh(mesh) = &s.shape else {
                panic!("expected a mesh")
            };
            if mesh.texture_id == TextureId::Managed(1) {
                textured += 1;
                return;
            }
            particles += 1;
            let full = render(
                rect,
                rect,
                Theme::Sakura,
                Region::Editor,
                9.,
                AnimationLevel::Subtle,
            );
            assert_eq!(
                visible_triangles(mesh, panel),
                visible_triangles(&full, panel)
            );
        });
        // Sakura has a water surface and untextured petals.
        assert_eq!((particles, textured), (1, 1));
        assert_eq!(probes, usize::from(cfg!(not(windows))));
    }
}
