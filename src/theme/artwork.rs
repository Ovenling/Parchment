//! Built-in scenes sit behind the controls, outside the scrolling document.
//! The gallery keeps one extra scene warm while comparing themes.
use super::{Theme, appearance, appearance::AnimationLevel, motion, palette};
use eframe::egui::{
    self, Color32, Id, Mesh, Painter, Rect, TextureHandle, Ui, cache::FramePublisher, pos2, vec2,
};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Region {
    Sidebar,
    Editor,
    Inspector,
    Ai,
}

#[derive(Clone, Copy)]
struct Art {
    sidebar: &'static [u8],
    editor: &'static [u8],
    ai: &'static [u8],
    thumb: &'static [u8],
}

macro_rules! scene {
    ($slug:literal) => {
        Some(Art {
            sidebar: include_bytes!(concat!("../../assets/themes/", $slug, "-sidebar.webp")),
            editor: include_bytes!(concat!("../../assets/themes/", $slug, "-editor.webp")),
            ai: include_bytes!(concat!("../../assets/themes/", $slug, "-ai.webp")),
            thumb: include_bytes!(concat!("../../assets/themes/", $slug, "-thumb.webp")),
        })
    };
}

fn art(theme: Theme) -> Option<Art> {
    match theme {
        Theme::Moonlit => scene!("moonlit"),
        Theme::Woodland => scene!("woodland"),
        Theme::Sakura => scene!("sakura"),
        Theme::DeepSea => scene!("deep-sea"),
        Theme::Ember => scene!("ember"),
        Theme::Aurora => scene!("aurora"),
        Theme::Witchcraft => scene!("witchcraft"),
        Theme::Orbit => scene!("orbit"),
        Theme::Matcha => scene!("matcha"),
        Theme::Synthwave => scene!("synthwave"),
        Theme::Midway => scene!("midway"),
        Theme::Glowstone => scene!("glowstone"),
        Theme::Riviera => scene!("riviera"),
        Theme::Wildflower => scene!("wildflower"),
        Theme::CloudNine => scene!("cloud-nine"),
        Theme::KoiGarden => scene!("koi-garden"),
        Theme::Snowbound => scene!("snowbound"),
        Theme::Lavender => scene!("lavender"),
        Theme::Honeycomb => scene!("honeycomb"),
        Theme::Lagoon => scene!("lagoon"),
        Theme::Saffron => scene!("saffron"),
        Theme::AirMail => scene!("air-mail"),
        Theme::Maple => scene!("maple"),
        Theme::Patisserie => scene!("patisserie"),
        Theme::Graphite
        | Theme::Oled
        | Theme::Indigo
        | Theme::Pine
        | Theme::Aubergine
        | Theme::Cinder
        | Theme::Rosewood
        | Theme::Slate
        | Theme::Porcelain
        | Theme::Linen
        | Theme::SeaGlass
        | Theme::Mist
        | Theme::Petal
        | Theme::Almond
        | Theme::Lilac
        | Theme::Sage => None,
    }
}

fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::WebP).ok()?;
    let size = [image.width() as usize, image.height() as usize];
    // Opaque WebP decodes directly to RGB. Skip an extra full-image copy.
    Some(match image {
        image::DynamicImage::ImageRgb8(rgb) => egui::ColorImage::from_rgb(size, &rgb),
        other => egui::ColorImage::from_rgba_unmultiplied(size, &other.into_rgba8()),
    })
}

fn upload(ctx: &egui::Context, theme: Theme, image: egui::ColorImage) -> TextureHandle {
    ctx.load_texture(theme.slug(), image, egui::TextureOptions::LINEAR)
}

pub(super) fn thumbnail(ui: &Ui, theme: Theme, rect: Rect) {
    let key = Id::unique(("theme-thumbnail", theme));
    let texture = ui.data(|d| d.get_temp::<TextureHandle>(key)).or_else(|| {
        let texture = upload(ui.ctx(), theme, decode(art(theme)?.thumb)?);
        ui.data_mut(|d| d.insert_temp(key, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        // Crop the preview when the gallery caps the tile height.
        let aspect = rect.aspect_ratio() / texture.aspect_ratio();
        let uv =
            Rect::from_center_size(pos2(0.5, 0.5), vec2(aspect.min(1.), aspect.recip().min(1.)));
        egui::Image::from_texture(&texture)
            .uv(uv)
            .corner_radius(6)
            .paint_at(ui, rect);
    }
}

// Each visible panel has one active texture. While the gallery is open,
// hold the previous or anticipated tile as well. FramePublisher drops it when
// the gallery stops refreshing it, including after a cancelled press.
type Visible = FramePublisher<Region, ()>;
type Alternate = FramePublisher<Region, SceneTexture>;
const PANELS: [Region; 3] = [Region::Editor, Region::Sidebar, Region::Ai];

impl Region {
    fn slot(self) -> Id {
        Id::unique(("theme-art", self))
    }
}

#[derive(Clone)]
struct SceneTexture {
    theme: Theme,
    result: Arc<OnceLock<Option<TextureHandle>>>,
}

impl SceneTexture {
    fn start(ctx: &egui::Context, theme: Theme, region: Region) -> Option<Self> {
        let sources = art(theme)?;
        let bytes = match region {
            Region::Editor | Region::Inspector => sources.editor,
            Region::Sidebar => sources.sidebar,
            Region::Ai => sources.ai,
        };
        let result = Arc::new(OnceLock::new());
        let ticket = Arc::downgrade(&result);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("theme-art".into())
            .spawn(move || {
                let pixels = decode(bytes);
                // Don't upload stale work after a rapid change of selection.
                if let Some(slot) = ticket.upgrade() {
                    let _ = slot.set(pixels.map(|image| upload(&ctx, theme, image)));
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self { theme, result })
    }
}

pub(super) fn gallery(ctx: &egui::Context, candidate: Option<Theme>) {
    ctx.memory_mut(|m| {
        for region in PANELS {
            if m.caches.cache::<Visible>().get(&region).is_none() {
                continue;
            }
            let cache = m.caches.cache::<Alternate>();
            let previous = cache.get(&region);
            let next = match candidate {
                Some(theme) if previous.is_none_or(|p| p.theme != theme) => {
                    SceneTexture::start(ctx, theme, region)
                }
                _ => previous.cloned(),
            };
            if let Some(next) = next {
                cache.set(region, next);
            }
        }
    });
}

pub(super) fn select(ctx: &egui::Context, theme: Theme) {
    ctx.memory_mut(|m| {
        let cache = m.caches.cache::<Alternate>();
        for region in PANELS {
            let id = region.slot();
            let old = m.data.get_temp::<SceneTexture>(id);
            if old.as_ref().is_some_and(|scene| scene.theme == theme) {
                continue;
            }
            if let Some(next) = cache.get(&region).filter(|scene| scene.theme == theme) {
                m.data.insert_temp(id, next.clone());
            } else {
                m.data.remove::<SceneTexture>(id);
            }
            if let Some(old) = old {
                cache.set(region, old);
            }
        }
    });
}

fn texture(ui: &Ui, theme: Theme, region: Region) -> Option<TextureHandle> {
    let region = if region == Region::Inspector {
        Region::Editor
    } else {
        region
    };
    let id = region.slot();
    let active = ui.memory_mut(|m| {
        m.caches.cache::<Visible>().set(region, ());
        m.data.get_temp::<SceneTexture>(id)
    });
    if let Some(scene) = active.filter(|scene| scene.theme == theme) {
        return scene.result.get()?.clone();
    }
    let scene = SceneTexture::start(ui.ctx(), theme, region)?;
    ui.data_mut(|d| d.insert_temp(id, scene));
    None
}

const STEP: f64 = 1. / 30.;

#[derive(Default, Clone, Copy)]
struct Clock {
    last: Option<f64>,
    elapsed: f64,
    quiet_until: f64,
    sample: Option<(u64, f32)>,
}

impl Clock {
    // Sample once per tick even if several split panes render at 120 Hz.
    fn advance(&mut self, now: f64, visible: bool, typing: bool) -> (f32, Option<Duration>) {
        if typing {
            self.quiet_until = now + 0.85;
        }
        // Only count the active part of an interval, even when a window
        // has spent minutes in the background without receiving a frame.
        if visible && let Some(last) = self.last {
            self.elapsed += (now - last.max(self.quiet_until)).clamp(0., 0.1);
        }
        self.last = visible.then_some(now);
        // A tick less than a nanosecond away can round to Duration::ZERO,
        // which egui treats as a request for two immediate repaints.
        let sample = ((self.elapsed + 1e-9) / STEP).floor() * STEP;
        let next = (self.quiet_until - now).max(0.) + (sample + STEP - self.elapsed);
        (
            sample as f32,
            visible.then(|| Duration::from_secs_f64(next)),
        )
    }
}

fn motion_time(ui: &Ui) -> f32 {
    let pass = ui.ctx().cumulative_pass_nr();
    let key = Id::unique("ambient-clock");
    let mut clock = ui.data(|d| d.get_temp::<Clock>(key)).unwrap_or_default();
    if let Some((painted, time)) = clock.sample
        && painted == pass
    {
        return time;
    }
    let (now, visible, typing) = ui.input(|i| {
        (
            i.time,
            i.focused
                && i.viewport().minimized != Some(true)
                && i.viewport().occluded != Some(true),
            i.raw.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Text(_)
                        | egui::Event::Ime(_)
                        | egui::Event::Key { pressed: true, .. }
                )
            }),
        )
    });
    let (time, delay) = clock.advance(now, visible, typing);
    clock.sample = Some((pass, time));
    ui.data_mut(|d| *d.get_temp_mut_or_default::<Clock>(key) = clock);
    if let Some(delay) = delay {
        ui.ctx().request_repaint_after(delay);
    }
    time
}

// Scale once to cover the entire panel. Keep the uncropped rectangle for
// the painting and its animation so both use exactly the same coordinates.
fn placement(panel: Rect, ratio: f32, theme: Theme, region: Region) -> Rect {
    let (w, h) = (panel.width(), panel.height());
    let size = vec2(w.max(h * ratio), h.max(w / ratio));
    // Center the important part of the artwork when there is enough
    // overflow. Stop at the edge before exposing any unpainted space.
    let focus = match region {
        Region::Sidebar => match theme {
            // Keep the cat and the moon or lantern together when
            // possible. Favor the cat as the visible slice narrows.
            Theme::Moonlit | Theme::Sakura => {
                vec2((0.16 + 0.6 * w / size.x).clamp(0.4, 0.58), 0.59)
            }
            // Show as much of the diagonal tail as the crop allows without losing the head.
            Theme::KoiGarden => vec2((0.79 - 0.3 * w / size.x).max(0.5), 0.30),
            // Keep the carousel horse's face in the crop as its pole slides out.
            Theme::Midway => vec2(0.84 - 0.27 * w / size.x, 0.51),
            Theme::CloudNine => vec2(0.47, 0.59),  // balloon
            Theme::Wildflower => vec2(0.53, 0.59), // hare and butterfly
            Theme::Orbit => vec2(0.4, 0.59),       // astronaut
            Theme::DeepSea => vec2(0.56, 0.59),    // sea turtle
            Theme::Snowbound => vec2(0.56, 0.51),  // ermine
            Theme::Lavender => vec2(0.58, 0.57),   // kitten
            Theme::Lagoon => vec2(0.65, 0.58),     // turtle
            Theme::Saffron => vec2(0.58, 0.71),    // fennec
            Theme::Glowstone => vec2(0.60, 0.73),  // stone creature
            Theme::AirMail => vec2(0.44, 0.61),    // windsock
            Theme::Maple => vec2(0.56, 0.74),      // fox under the maple
            Theme::Patisserie => vec2(0.50, 0.51), // strawberries and top tier
            _ => vec2(0.5, 0.59),
        },
        Region::Editor => match theme {
            Theme::Midway => vec2(0.84, 0.70),     // Ferris wheel
            Theme::AirMail => vec2(0.71, 0.82),    // biplane
            Theme::Patisserie => vec2(0.80, 0.76), // berries and mixing bowl
            _ => vec2(0.84, 0.63),
        },
        // Use the other side of the landscape for the record panel so
        // that adjacent narrow panes don't repeat the same subject.
        Region::Inspector => match theme {
            Theme::Midway => vec2(0.32, 0.82),     // tent
            Theme::AirMail => vec2(0.18, 0.78),    // coast
            Theme::Patisserie => vec2(0.22, 0.82), // tea towel
            _ => vec2(0.18, 0.63),
        },
        Region::Ai => match theme {
            Theme::CloudNine => vec2(0.65, 0.40),  // paper plane
            Theme::Wildflower => vec2(0.5, 0.5),   // swallows above the fields
            Theme::Moonlit => vec2(0.60, 0.50),    // telescope and moon
            Theme::Sakura => vec2(0.52, 0.46),     // moon and paper crane
            Theme::KoiGarden => vec2(0.55, 0.66),  // teapot and bowl
            Theme::Lagoon => vec2(0.5, 0.68),      // conch
            Theme::Saffron => vec2(0.56, 0.63),    // fountain
            Theme::Midway => vec2(0.57, 0.61),     // booth and balloons
            Theme::Glowstone => vec2(0.56, 0.52),  // amethyst
            Theme::AirMail => vec2(0.5, 0.63),     // mailbox
            Theme::Maple => vec2(0.61, 0.70),      // stone lantern
            Theme::Patisserie => vec2(0.47, 0.67), // teacup
            _ => vec2(0.5, 0.57),
        },
    };
    let offset = (size * focus - 0.5 * panel.size()).clamp(egui::Vec2::ZERO, size - panel.size());
    Rect::from_min_size(panel.min - offset, size)
}

// A nested inspector or chat owns its own illustration. Record only the
// occupied component bounds drawn on this surface, never glyphs or popups.
struct Surface {
    layer: egui::LayerId,
    elements: Vec<Rect>,
}

thread_local! {
    static SURFACE: std::cell::RefCell<Option<Surface>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn shade_rect(ui: &Ui, rect: Rect) {
    SURFACE.with_borrow_mut(|surface| {
        if let Some(surface) = surface
            && surface.layer == ui.layer_id()
        {
            let visible = rect.intersect(ui.clip_rect());
            if visible.is_positive() {
                surface.elements.push(visible);
            }
        }
    });
}

// Occupied rows in a top-down layout, excluding the trailing spacing and
// any height reserved for a scroll area, drop target, or empty canvas.
pub(crate) fn shade_rows(ui: &Ui, top: f32) {
    let bottom = ui.cursor().top() - ui.spacing().item_spacing.y;
    shade_rect(
        ui,
        Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=bottom),
    );
}

fn shade(painter: &Painter, region: Region, color: Color32, draw: impl FnOnce()) {
    let rect = painter.clip_rect();
    if !rect.is_positive() {
        return draw();
    }
    let index = painter.add(egui::Shape::Noop);
    let outer = SURFACE.replace(Some(Surface {
        layer: painter.layer_id(),
        elements: Vec::new(),
    }));
    draw();
    let surface = SURFACE.replace(outer).expect("active theme surface");
    // The artwork moves under a stationary document. Reuse the contrast
    // mesh until the actual occupied bounds change (including scrolling).
    type Shades = FramePublisher<(egui::LayerId, Region, [u32; 2]), Arc<Shade>>;
    let key = (
        surface.layer,
        region,
        [rect.min.x.to_bits(), rect.min.y.to_bits()],
    );
    let cached = painter
        .ctx()
        .memory_mut(|m| m.caches.cache::<Shades>().get(&key).cloned());
    let shade = cached
        .filter(|s| s.rect == rect && s.color == color && s.elements == surface.elements)
        .unwrap_or_else(|| {
            let mesh = contrast(rect, region, color, &surface.elements);
            Arc::new(Shade {
                rect,
                color,
                elements: surface.elements,
                mesh: Arc::new(mesh),
            })
        });
    painter.set(index, egui::Shape::Mesh(shade.mesh.clone()));
    painter
        .ctx()
        .memory_mut(|m| m.caches.cache::<Shades>().set(key, shade));
}

struct Shade {
    rect: Rect,
    color: Color32,
    elements: Vec<Rect>,
    mesh: Arc<Mesh>,
}

fn contrast(rect: Rect, region: Region, color: Color32, elements: &[Rect]) -> Mesh {
    // Merge adjoining rows at the maximum opacity. Empty cells and gaps
    // within a component get the same contrast as its occupied cells.
    let cols = (rect.width() / 36.).ceil().clamp(4., 64.) as usize;
    let rows = (rect.height() / 28.).ceil().clamp(4., 48.) as usize;
    let step = rect.size() / vec2(cols as f32, rows as f32);
    let mut coverage = vec![0f32; (cols + 1) * (rows + 1)];
    for bounds in elements {
        let bounds = bounds.intersect(rect);
        if !bounds.is_positive() {
            continue;
        }
        let min = (bounds.min - rect.min) / step;
        let max = (bounds.max - rect.min) / step;
        for row in (min.y - 2.).max(0.) as usize..=((max.y + 2.).ceil() as usize).min(rows) {
            let dy = (min.y - row as f32).max(row as f32 - max.y).max(0.);
            for col in (min.x - 2.).max(0.) as usize..=((max.x + 2.).ceil() as usize).min(cols) {
                let dx = (min.x - col as f32).max(col as f32 - max.x).max(0.);
                let distance = dx.max(dy);
                let value = &mut coverage[row * (cols + 1) + col];
                *value = value.max((2. - distance).clamp(0., 1.0) * 0.78);
            }
        }
    }
    // Keep the scene visible all the way to the edges. Only increase
    // contrast where content is actually painted over it.
    let (bottom, top): (f32, f32) = match region {
        Region::Sidebar => (0.06, 0.30),
        Region::Editor => (0.10, 0.42),
        Region::Ai => (0.15, 0.38),
        Region::Inspector => (0.24, 0.47),
    };
    // Keep both sides of each horizontal transition. Anywhere the
    // coverage is constant, a single pair of triangles spans the run
    // with the same vertical gradient, including across empty pages.
    let columns: Vec<_> = (0..=cols)
        .filter(|&x| {
            x == 0
                || x == cols
                || coverage
                    .chunks_exact(cols + 1)
                    .any(|row| row[x - 1] != row[x] || row[x] != row[x + 1])
        })
        .collect();
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(columns.len() * (rows + 1));
    mesh.indices.reserve((columns.len() - 1) * rows * 6);
    for (y, row) in coverage.chunks_exact(cols + 1).enumerate() {
        let tint = egui::lerp(top..=bottom, y as f32 / rows as f32);
        for &x in &columns {
            let pos = rect.min + step * vec2(x as f32, y as f32);
            let i = mesh.vertices.len() as u32;
            mesh.colored_vertex(pos, color.gamma_multiply(tint.max(row[x])));
            if x > 0 && y > 0 {
                let above = i - columns.len() as u32;
                mesh.indices
                    .extend([above - 1, above, i - 1, i - 1, above, i]);
            }
        }
    }
    mesh
}

pub(crate) fn background(ui: &mut Ui, panel: Rect, region: Region, draw: impl FnOnce(&mut Ui)) {
    if !panel.is_positive() || !panel.is_finite() {
        return draw(ui);
    }
    let painter = ui.painter().with_clip_rect(panel);
    if !painter.clip_rect().is_positive() || painter.opacity() == 0. || !painter.is_visible() {
        return draw(ui);
    }
    let settings = appearance(ui);
    let colors = palette();
    let base = match region {
        Region::Sidebar => colors.sidebar,
        Region::Editor | Region::Ai => colors.paper,
        Region::Inspector => colors.inspector,
    };
    // Each opaque WebP covers the panel. Keep the base color only
    // while the scene is loading or the entire panel is fading.
    let texture = texture(ui, settings.theme, region);
    if texture.is_none() || painter.opacity() < 1. {
        painter.rect_filled(panel, 0, base);
    }
    let Some(texture) = texture else {
        return draw(ui);
    };
    let rect = placement(panel, texture.aspect_ratio(), settings.theme, region);
    let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
    painter.image(texture.id(), rect, uv, Color32::WHITE);
    let level = settings.animations;
    #[cfg(any(target_os = "linux", windows))]
    let duration = ovenling_ui::motion_duration(ui);
    #[cfg(not(any(target_os = "linux", windows)))]
    let duration = ui.style().animation_time;
    if level != AnimationLevel::Off && duration > 0. {
        motion::paint(
            &painter,
            rect,
            (&texture).into(),
            settings.theme,
            region,
            motion_time(ui),
            level,
        );
    } else if region == Region::Ai {
        motion::still(&painter, rect, settings.theme);
    }
    shade(&painter, region, base, || draw(ui));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Appearance, ai_surface, with_palette};

    #[test]
    fn every_region_is_covered_without_changing_the_artwork_proportions() {
        for region in [
            Region::Sidebar,
            Region::Editor,
            Region::Inspector,
            Region::Ai,
        ] {
            for ratio in [351. / 887., 550. / 941., 1024. / 887., 1177. / 793.] {
                for size in [
                    vec2(340., 1388.), // desktop sidebar
                    vec2(390., 844.),  // phone
                    vec2(640., 320.),  // landscape drawer
                    vec2(1090., 921.),
                    vec2(2220., 1349.),
                    vec2(3100., 1401.),
                    vec2(2220., 480.), // horizontal split
                ] {
                    let panel = Rect::from_min_size(pos2(340., 39.), size);
                    let scene = placement(panel, ratio, Theme::CloudNine, region);
                    assert!(scene.expand(0.001).contains_rect(panel));
                    assert!((scene.aspect_ratio() - ratio).abs() < 1e-5);
                    assert!((scene.width() - size.x).min(scene.height() - size.y).abs() < 0.001);
                    if region == Region::Editor {
                        assert!(panel.contains(scene.lerp_inside(vec2(0.84, 0.63))));
                    } else if region == Region::Inspector {
                        assert!(panel.contains(scene.lerp_inside(vec2(0.18, 0.63))));
                    }
                }
            }
        }
    }

    #[test]
    fn sidebar_subjects_survive_tall_and_landscape_crops() {
        for (theme, focus) in [
            (Theme::KoiGarden, vec2(0.79, 0.23)),
            (Theme::Snowbound, vec2(0.65, 0.45)),
            (Theme::Lavender, vec2(0.65, 0.52)),
            (Theme::Honeycomb, vec2(0.43, 0.64)),
            (Theme::Lagoon, vec2(0.74, 0.52)),
            (Theme::Saffron, vec2(0.65, 0.74)),
            (Theme::Midway, vec2(0.84, 0.49)),
            (Theme::Glowstone, vec2(0.62, 0.72)),
            (Theme::AirMail, vec2(0.38, 0.59)),
            (Theme::Maple, vec2(0.58, 0.74)),
            (Theme::Patisserie, vec2(0.50, 0.45)),
        ] {
            let image = decode(art(theme).unwrap().sidebar).unwrap();
            let ratio = image.width() as f32 / image.height() as f32;
            for size in [vec2(220., 1400.), vec2(340., 1388.), vec2(640., 320.)] {
                let panel = Rect::from_min_size(pos2(0., 0.), size);
                let scene = placement(panel, ratio, theme, Region::Sidebar);
                assert!(
                    panel.contains(scene.lerp_inside(focus)),
                    "{theme:?} {size:?}"
                );
            }
        }
    }

    #[test]
    fn biplane_stays_in_view_on_phones_and_horizontal_splits() {
        let image = decode(art(Theme::AirMail).unwrap().editor).unwrap();
        let ratio = image.width() as f32 / image.height() as f32;
        for size in [vec2(390., 844.), vec2(2220., 480.)] {
            let panel = Rect::from_min_size(pos2(0., 0.), size);
            let scene = placement(panel, ratio, Theme::AirMail, Region::Editor);
            // Opposite corners of the plane from the upper wing to the tail and wheels.
            assert!(panel.contains(scene.lerp_inside(vec2(0.58, 0.80))));
            assert!(panel.contains(scene.lerp_inside(vec2(0.84, 0.95))));
        }
    }

    #[test]
    fn even_contrast_only_needs_the_two_outer_columns() {
        let rect = Rect::from_min_size(pos2(21., 14.), vec2(1920., 1080.));
        let width = Rect::from_min_size(rect.min, vec2(1920., 180.));
        for elements in [&[][..], &[width][..]] {
            let mesh = contrast(rect, Region::Editor, Color32::BLACK, elements);
            assert!(mesh.is_valid());
            assert_eq!(mesh.vertices.len(), 2 * (39 + 1));
            for pair in mesh.vertices.chunks_exact(2) {
                assert_eq!(pair[0].color, pair[1].color);
                assert_eq!(pair[0].pos.x, rect.left());
                assert!((pair[1].pos.x - rect.right()).abs() < 0.001);
            }
        }
    }

    #[test]
    fn full_rows_get_even_contrast_without_dimming_the_empty_canvas() {
        let ctx = egui::Context::default();
        let panel = Rect::from_min_size(pos2(0., 0.), vec2(720., 700.));
        let painter = Painter::new(ctx.clone(), egui::LayerId::background(), panel);
        let rows = Rect::from_min_max(pos2(12., 18.), pos2(701., 290.));
        let output = ctx.run_ui(Default::default(), |ui| {
            shade(&painter, Region::Editor, Color32::BLACK, || {
                shade_rect(ui, rows);
                // A nested block must not double the shading.
                shade_rect(ui, rows.shrink(60.));
            });
        });
        let tint = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            })
            .unwrap();
        assert!(tint.vertices.iter().all(|v| v.color.a() < 255));
        // The crop is within one grid cell of both sides, so the
        // feathered coverage reaches both edges of the panel.
        let mut covered = tint
            .vertices
            .iter()
            .filter(|v| rows.y_range().contains(v.pos.y));
        let alpha = covered.next().unwrap().color.a();
        assert!(alpha > 180);
        assert!(covered.all(|v| v.color.a() == alpha));
        assert!(
            tint.vertices
                .iter()
                .filter(|v| v.pos.y > 450.)
                .all(|v| v.color.a() < 100)
        );
        output.drop_without_applying_deltas();
    }

    #[test]
    fn contrast_mesh_tracks_geometry_instead_of_ambient_time() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(pos2(0., 0.), vec2(550., 800.));
        let painter = Painter::new(ctx.clone(), egui::LayerId::background(), rect);
        let mut adjacent = painter.clone();
        adjacent.set_clip_rect(rect.translate(vec2(rect.width(), 0.)));
        let draw = |y, color| {
            let result = ctx.run_ui(Default::default(), |ui| {
                shade(&painter, Region::Ai, color, || {
                    shade_rect(ui, Rect::from_min_size(pos2(8., y), vec2(480., 38.)));
                });
                // Two chat panes may occupy the same layer.
                shade(&adjacent, Region::Ai, color, || {});
            });
            let mesh = result
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(m) => Some(m.clone()),
                    _ => None,
                })
                .unwrap();
            result.drop_without_applying_deltas();
            mesh
        };
        let a = draw(20., Color32::BLACK);
        let b = draw(20., Color32::BLACK);
        assert!(Arc::ptr_eq(&a, &b));
        let scrolled = draw(70., Color32::BLACK);
        assert_ne!(b, scrolled);
        assert_ne!(scrolled, draw(70., Color32::WHITE));
    }

    #[test]
    fn ai_draft_does_not_change_the_backdrop_under_the_composer() {
        let ctx = egui::Context::default();
        let panel = Rect::from_min_size(pos2(0., 0.), vec2(380., 680.));
        let frame = Rect::from_min_size(pos2(8., 570.), vec2(364., 100.));
        let paper = Theme::Synthwave.ai_palette().paper;
        let painter = Painter::new(ctx.clone(), egui::LayerId::background(), panel);
        let tint = |draft: &str| {
            let output = ctx.run_ui(Default::default(), |ui| {
                shade(&painter, Region::Ai, paper, || {
                    shade_rect(ui, Rect::from_min_size(pos2(8., 24.), vec2(364., 100.)));
                    painter.rect_filled(frame, 10, paper);
                    painter.text(
                        frame.min + vec2(12., 12.),
                        egui::Align2::LEFT_TOP,
                        draft,
                        egui::FontId::proportional(15.),
                        Color32::WHITE,
                    );
                });
            });
            let mesh = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh.clone()),
                    _ => None,
                })
                .unwrap();
            output.drop_without_applying_deltas();
            mesh
        };
        let empty = tint("");
        assert_eq!(
            empty,
            tint("How much did Desk lamp cost?\nPlease break down the costs.")
        );
        assert!(
            empty
                .vertices
                .iter()
                .filter(|v| v.pos.y > 480.)
                .all(|v| v.color.a() < 100)
        );
    }

    #[test]
    fn every_illustrated_theme_has_offline_art_and_a_compact_preview() {
        for light in [false, true] {
            let count = Theme::ALL
                .iter()
                .filter(|t| t.light() == light && t.illustrated())
                .count();
            assert_eq!(count, 12);
        }
        for theme in Theme::ALL {
            assert_eq!(art(theme).is_some(), theme.illustrated());
            let Some(art) = art(theme) else { continue };
            for (i, data) in [art.sidebar, art.editor, art.ai, art.thumb]
                .into_iter()
                .enumerate()
            {
                let image =
                    image::load_from_memory(data).unwrap_or_else(|e| panic!("{theme:?}: {e}"));
                let (w, h) = (image.width(), image.height());
                if i != 3 {
                    assert!(!image.color().has_alpha(), "{theme:?} panel {i}");
                }
                match i {
                    1 => assert!(w > h && w >= 900),
                    3 => assert_eq!((w, h), (288, 144)),
                    _ => assert!(h > w && h >= 700),
                }
            }
        }
    }

    #[test]
    fn one_clock_samples_at_30_hz_and_rests_while_inactive_or_typing() {
        let mut clock = Clock::default();
        let mut previous = 0.;
        let mut changes = 0;
        for i in 0..=1200 {
            let now = i as f64 / 120.;
            let tick = clock.advance(now, true, false);
            // A second background painted this pass uses exactly the same sample.
            assert_eq!(clock.advance(now, true, false), tick);
            assert!(!tick.1.unwrap().is_zero(), "immediate repaint at {now}");
            assert!(tick.1.unwrap().as_secs_f64() <= STEP + 1e-6);
            if tick.0 != previous {
                changes += 1;
            }
            previous = tick.0;
        }
        assert_eq!(changes, 300);
        assert_eq!(clock.advance(10.3, false, false), (previous, None));
        assert_eq!(clock.advance(90., true, false).0, previous);
        let (held, delay) = clock.advance(91., true, true);
        assert_eq!(held, previous);
        assert!(delay.unwrap().as_secs_f32() > 0.8);
        assert_eq!(clock.advance(91.3, true, false).0, held);
        assert_eq!(clock.advance(91.85, true, false).0, held);
        assert!(clock.advance(91.85 + STEP, true, false).0 > held);
    }

    #[test]
    fn all_visible_panes_share_one_repaint_request_per_pass() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let ctx = egui::Context::default();
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = requests.clone();
        ctx.set_repaint_observer(move |request| {
            if !request.delay.is_zero() {
                counter.fetch_add(1, Ordering::Relaxed);
            }
        });
        for _ in 0..2 {
            ctx.run_ui(Default::default(), |ui| {
                requests.store(0, Ordering::Relaxed);
                let sample = motion_time(ui);
                assert_eq!(sample, motion_time(ui));
                assert_eq!(requests.load(Ordering::Relaxed), 1);
            })
            .drop_without_applying_deltas();
        }
    }

    #[test]
    fn gallery_reuses_visible_panels_and_releases_the_spare_on_exit() {
        let ctx = egui::Context::default();
        let active = || ctx.data(|d| d.get_temp::<SceneTexture>(Region::Editor.slot()));
        let spare =
            |region| ctx.memory_mut(|m| m.caches.cache::<Alternate>().get(&region).cloned());
        ctx.run_ui(Default::default(), |ui| {
            // An inspector and its main editor need just one panorama.
            texture(ui, Theme::Graphite, Region::Inspector);
            gallery(&ctx, Some(Theme::Sakura));
            let first = spare(Region::Editor).unwrap();
            assert!(spare(Region::Sidebar).is_none());
            assert!(spare(Region::Ai).is_none());
            assert!(active().is_none());

            select(&ctx, Theme::Sakura);
            texture(ui, Theme::Sakura, Region::Editor);
            assert!(Arc::ptr_eq(&first.result, &active().unwrap().result));

            // Passing over a different tile cannot replace the selected scene.
            gallery(&ctx, Some(Theme::Aurora));
            assert_eq!(active().unwrap().theme, Theme::Sakura);
            select(&ctx, Theme::Aurora);
            let second = active().unwrap();
            assert_eq!(second.theme, Theme::Aurora);

            gallery(&ctx, Some(Theme::Sakura));
            select(&ctx, Theme::Sakura);
            assert!(Arc::ptr_eq(&first.result, &active().unwrap().result));
            assert!(Arc::ptr_eq(
                &second.result,
                &spare(Region::Editor).unwrap().result
            ));
        })
        .drop_without_applying_deltas();

        ctx.run_ui(Default::default(), |ui| {
            texture(ui, Theme::Sakura, Region::Editor);
        })
        .drop_without_applying_deltas();
        assert!(spare(Region::Editor).is_none());
        assert_eq!(active().unwrap().theme, Theme::Sakura);
    }

    fn install_editor_texture(ctx: &egui::Context, theme: Theme) {
        let texture = ctx.load_texture(
            "test",
            egui::ColorImage::filled([6, 4], Color32::WHITE),
            Default::default(),
        );
        let result = Arc::new(OnceLock::from(Some(texture)));
        ctx.data_mut(|d| d.insert_temp(Region::Editor.slot(), SceneTexture { theme, result }));
    }

    #[test]
    fn hidden_panels_still_run_layout_without_ticking_and_opaque_art_needs_no_fill() {
        let ctx = egui::Context::default();
        let mut settings = Appearance::default();
        settings.theme = Theme::Sakura;
        settings.animations = AnimationLevel::Subtle;
        settings.apply(&ctx);
        install_editor_texture(&ctx, settings.theme);
        for (opacity, clipped) in [(0., false), (1., true), (1., false), (0.5, false)] {
            let mut laid_out = false;
            let output = ctx.run_ui(Default::default(), |ui| {
                ui.set_opacity(opacity);
                if clipped {
                    ui.shrink_clip_rect(Rect::NOTHING);
                }
                background(ui, ui.max_rect(), Region::Editor, |_| laid_out = true);
            });
            let filled = output
                .shapes
                .iter()
                .any(|s| matches!(s.shape, egui::Shape::Rect(_)));
            output.drop_without_applying_deltas();
            assert!(laid_out);
            let visible = opacity > 0. && !clipped;
            assert_eq!(
                ctx.data(|d| d.get_temp::<Clock>(Id::unique("ambient-clock")))
                    .is_some(),
                visible
            );
            assert_eq!(filled, visible && opacity < 1.);
        }
    }

    #[test]
    fn toggling_motion_and_switching_to_plain_release_the_scene() {
        let ctx = egui::Context::default();
        let mut settings = Appearance::default();
        settings.theme = Theme::Sakura;
        settings.apply(&ctx);
        let art_key = Region::Editor.slot();
        let clock_key = Id::unique("ambient-clock");
        install_editor_texture(&ctx, settings.theme);
        let draw = |reduced_motion: bool| {
            ctx.run_ui(Default::default(), |ui| {
                if reduced_motion {
                    ui.style_mut().animation_time = 0.;
                }
                background(ui, ui.max_rect(), Region::Editor, |ui| {
                    ui.label("Test");
                });
            })
            .drop_without_applying_deltas();
        };
        for (level, reduced, ticks) in [
            (AnimationLevel::Off, false, false),
            (AnimationLevel::Subtle, false, true),
            (AnimationLevel::Lively, true, false),
            (AnimationLevel::Lively, false, true),
        ] {
            settings.animations = level;
            settings.apply(&ctx);
            ctx.data_mut(|d| d.remove::<Clock>(clock_key));
            draw(reduced);
            assert_eq!(
                ctx.data(|d| d.get_temp::<Clock>(clock_key)).is_some(),
                ticks
            );
        }
        settings.theme = Theme::Linen;
        settings.apply(&ctx);
        ctx.data_mut(|data| data.remove::<Clock>(clock_key));
        draw(false);
        assert!(ctx.data(|d| d.get_temp::<SceneTexture>(art_key)).is_none());
        assert!(ctx.data(|d| d.get_temp::<Clock>(clock_key)).is_none());
    }

    #[test]
    fn chat_colors_are_scoped_to_their_view_even_in_split_layouts() {
        let ctx = egui::Context::default();
        let mut settings = Appearance::default();
        for theme in Theme::ALL {
            settings.theme = theme;
            settings.apply(&ctx);
            with_palette(theme.palette(), || {
                ctx.run_ui(Default::default(), |ui| {
                    let original = ui.visuals().clone();
                    assert_eq!(original.panel_fill, theme.palette().paper);
                    ai_surface(ui, |ui| {
                        assert_eq!(palette(), theme.ai_palette());
                        assert_eq!(ui.visuals().panel_fill, theme.ai_palette().paper);
                        assert_eq!(ui.visuals().dark_mode, !theme.light());
                    });
                    assert_eq!(ui.visuals(), &original);
                    assert_eq!(palette(), theme.palette());
                })
                .drop_without_applying_deltas();
            });
        }
    }
}
