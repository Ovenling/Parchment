//! Sky and water share static, image-relative grids across window sizes.
//! The CPU path uses the same vertices when a shader is unavailable.
use super::{Region, Theme, append_grid};
use eframe::egui::{Mesh, Painter, Rect, TextureId, cache::FramePublisher, epaint::Vertex, pos2};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq)]
pub(super) enum Surface {
    Sky(Region),
    Water(Theme, Region),
}

// Two vec4 attributes. Both shaders and the CPU use the first three
// entries for the fixed position in the artwork and its opacity mask.
pub(super) type Point = [f32; 8];

// The GL renderer uploads one complete mesh per surface. The CPU fallback
// can omit cropped triangles before evaluating waves. Round outwards to
// roughly two editor grid cells so small resizes reuse the same geometry.
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub(super) struct Crop([u8; 4]);

impl Crop {
    const STEPS: f32 = 32.;

    pub(super) fn new(rect: Rect, clip: Rect) -> Self {
        #[cfg(not(windows))]
        if super::gpu::active() {
            return Self::default();
        }
        let clip = clip.expand(1.);
        let min = (clip.min - rect.min) / rect.size() * Self::STEPS;
        let max = (rect.max - clip.max) / rect.size() * Self::STEPS;
        Self([min.x as u8, min.y as u8, max.x as u8, max.y as u8])
    }

    fn bounds(self) -> Rect {
        let [left, top, right, bottom] = self.0.map(|n| f32::from(n) / Self::STEPS);
        Rect::from_min_max(pos2(left, top), pos2(1. - right, 1. - bottom))
    }
}

#[derive(Default)]
pub(super) struct Grid {
    pub(super) points: Vec<Point>,
    pub(super) indices: Vec<u32>,
    bounds: Option<Rect>,
}

impl Grid {
    pub(super) fn band(
        &mut self,
        columns: usize,
        rows: usize,
        sample: impl FnMut(f32, f32) -> Point,
    ) {
        append_grid(&mut self.points, &mut self.indices, columns, rows, sample);
    }

    // A triangle with a zero mask at all three corners stays transparent
    // at every time and intensity. Keep the feathered edges of its neighbors.
    fn trim(&mut self, crop: Crop) {
        let clip = crop.bounds();
        let mut remap = vec![u32::MAX; self.points.len()];
        let (triangles, _) = self.indices.as_chunks_mut::<3>();
        let mut kept = 0;
        for i in 0..triangles.len() {
            let triangle = triangles[i];
            if triangle.iter().all(|&j| self.points[j as usize][2] == 0.) {
                continue;
            }
            if crop != Crop::default() {
                let corners = triangle.map(|j| {
                    let [x, y, ..] = self.points[j as usize];
                    pos2(x, y)
                });
                if !clip.intersects(Rect::from_points(&corners)) {
                    continue;
                }
            }
            triangles[kept] = triangle;
            kept += 1;
            for j in triangle {
                remap[j as usize] = 0;
            }
        }
        self.indices.truncate(3 * kept);

        // Preserve column order so the CPU can sample each sky fold once.
        let mut count = 0;
        let mut bounds = Rect::NOTHING;
        for (i, index) in remap.iter_mut().enumerate() {
            if *index != u32::MAX {
                let point = self.points[i];
                bounds.extend_with(pos2(point[0], point[1]));
                self.points[count] = point;
                *index = count as u32;
                count += 1;
            }
        }
        self.bounds = (count > 0).then_some(bounds);
        self.points.truncate(count);
        for index in &mut self.indices {
            *index = remap[*index as usize];
        }
    }
}

pub(super) type Grids = FramePublisher<(Surface, Crop), Arc<Grid>>;

impl Surface {
    fn geometry(self, painter: &Painter, crop: Crop, make: impl FnOnce(&mut Grid)) -> Arc<Grid> {
        painter.ctx().memory_mut(|m| {
            let grids = m.caches.cache::<Grids>();
            let grid = grids.get(&(self, crop)).cloned().unwrap_or_else(|| {
                let mut grid = Grid::default();
                make(&mut grid);
                grid.trim(crop);
                Arc::new(grid)
            });
            grids.set((self, crop), grid.clone());
            grid
        })
    }

    pub(super) fn paint(
        self,
        painter: &Painter,
        rect: Rect,
        texture: TextureId,
        _uniforms: [f32; 4],
        make: impl FnOnce(&mut Grid),
        animate: impl FnMut(Point) -> Vertex,
    ) {
        let crop = Crop::new(rect, painter.clip_rect());
        let grid = self.geometry(painter, crop, make);
        let Some(bounds) = grid.bounds else { return };
        let visible = Rect::from_min_max(
            rect.lerp_inside(bounds.min.to_vec2()),
            rect.lerp_inside(bounds.max.to_vec2()),
        );
        if !visible.intersects(painter.clip_rect()) {
            return;
        }
        #[cfg(not(windows))]
        if painter.opacity() == 1.
            && super::gpu::paint(painter, self, &grid, rect, texture, _uniforms)
        {
            return;
        }
        let mut mesh = Mesh::with_texture(texture);
        mesh.vertices = grid.points.iter().copied().map(animate).collect();
        mesh.indices.clone_from(&grid.indices);
        painter.add(mesh);
    }
}

#[test]
fn grid_is_built_once_then_evicted_after_an_absent_frame() {
    use eframe::egui::{Context, LayerId};
    let ctx = Context::default();
    let painter = Painter::new(ctx.clone(), LayerId::background(), Rect::EVERYTHING);
    let water = Surface::Water(Theme::Sakura, Region::Editor);
    let mut builds = 0;
    let mut frame = |visible| {
        ctx.run_ui(Default::default(), |_| {
            if visible {
                let grid = water.geometry(&painter, Crop::default(), |grid| {
                    builds += 1;
                    grid.band(3, 4, |_, _| [1.; 8]);
                });
                assert_eq!(grid.points.len(), 20);
                assert_eq!(grid.indices.len(), 72);
            }
        })
        .drop_without_applying_deltas();
    };
    for show in [true, true, false, true, true] {
        frame(show);
    }
    assert_eq!(builds, 2);
}

#[test]
fn keep_every_triangle_touching_visible_water_and_its_transparent_edges() {
    use eframe::egui::{Context, LayerId};
    let painter = Painter::new(Context::default(), LayerId::background(), Rect::EVERYTHING);
    let grid =
        Surface::Water(Theme::Aurora, Region::Editor).geometry(&painter, Crop::default(), |grid| {
            grid.band(1, 1, |x, y| [x, y, (1. - x) * (1. - y), 0., 0., 0., 0., 0.]);
            grid.band(1, 1, |_, _| [0.; 8]);
            grid.band(1, 1, |x, y| [x + 2., y, x * y * 0.001, 0., 0., 0., 0., 0.]);
        });
    assert_eq!(grid.indices, [0, 1, 2, 4, 3, 5]);
    let positions: Vec<_> = grid.points.iter().map(|p| (p[0], p[1])).collect();
    assert_eq!(
        positions,
        [(0., 0.), (1., 0.), (0., 1.), (3., 0.), (2., 1.), (3., 1.)]
    );
}

#[test]
fn a_crop_missing_the_visible_band_skips_both_renderers() {
    use eframe::egui::{Context, LayerId, pos2, vec2};
    let rect = Rect::from_min_size(pos2(60., 90.), vec2(300., 200.));
    let clip = Rect::from_min_size(rect.min, vec2(40., 200.));
    let painter = Painter::new(Context::default(), LayerId::background(), clip);
    Surface::Sky(Region::Editor).paint(
        &painter,
        rect,
        TextureId::Managed(1),
        [0.; 4],
        |grid| grid.band(4, 1, |x, y| [x, y, (x - 0.5).max(0.), 0., 0., 0., 0., 0.]),
        |_| panic!("an invisible band should not be animated"),
    );
    painter.for_each_shape(|_| panic!("unexpected draw or GPU probe"));
}
