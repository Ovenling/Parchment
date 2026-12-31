//! CPU rendering for Android and Windows. The matrix, cell contours and image scaling
//! rules are shared with Cairo, including the quiet zone and logo knockout.
use super::{Attachment, Color, Shape, State, geometry, matrix, render::scaled_asset};
use anyhow::{Context as _, Result, ensure};
use resvg::tiny_skia::{
    self, ColorU8, FillRule, FilterQuality, Mask, Paint, Path, PathBuilder, PathSegment, Pixmap,
    PixmapPaint, Point, Rect, Stroke, Transform,
};

struct Pen(PathBuilder);

impl geometry::Contours for Pen {
    type Cell = Path;
    fn move_to(&mut self, x: f64, y: f64) {
        self.0.move_to(x as f32, y as f32);
    }
    fn line_to(&mut self, x: f64, y: f64) {
        self.0.line_to(x as f32, y as f32);
    }
    fn curve_to(&mut self, a: f64, b: f64, c: f64, d: f64, x: f64, y: f64) {
        self.0
            .cubic_to(a as f32, b as f32, c as f32, d as f32, x as f32, y as f32);
    }
    fn close_path(&mut self) {
        self.0.close();
    }
    fn circle(&mut self, x: f64, y: f64, radius: f64) {
        self.0.push_circle(x as f32, y as f32, radius as f32);
    }
    fn custom(data: &str, viewbox: [f64; 4]) -> Result<(Path, usize)> {
        let mut pen = Pen(PathBuilder::new());
        geometry::parse_custom(&mut pen, data, viewbox)?;
        let message = "Enter an SVG path visible in this viewBox";
        let mut path = pen.0.finish().context(message)?;
        let bounds = path.compute_tight_bounds().context(message)?;
        if bounds.left() < 0. || bounds.top() < 0. || bounds.right() > 1. || bounds.bottom() > 1. {
            path = clipped(&path).context(message)?;
        }
        ensure!(
            path.bounds().width() > 0. && path.bounds().height() > 0.,
            message
        );
        let count = path.len();
        Ok((path, count))
    }
    fn place(&mut self, cell: &Path, x: f64, y: f64, side: f64) -> Result<()> {
        let transform = Transform::from_row(side as f32, 0., 0., side as f32, x as f32, y as f32);
        let path = cell
            .clone()
            .transform(transform)
            .context("Invalid SVG cell")?;
        self.0.push_path(&path);
        Ok(())
    }
}

// Only SVGs which extend outside the cell need flattening. Subdivide each
// crossing curve once per symbol, before the per-module complexity check.
fn clipped(path: &Path) -> Option<Path> {
    let point = |p: Point| [f64::from(p.x), f64::from(p.y)];
    let mut pen = Pen(PathBuilder::new());
    let mut points = Vec::new();
    for segment in path.segments().chain([PathSegment::Close]) {
        match segment {
            PathSegment::MoveTo(p) => {
                geometry::clip_contour(&mut pen, std::mem::take(&mut points));
                points.push(point(p));
            }
            PathSegment::LineTo(p) => points.push(point(p)),
            PathSegment::CubicTo(a, b, end) => {
                let start = *points.last()?;
                let (a, b, end) = (point(a), point(b), point(end));
                for step in 1..=32 {
                    let t = f64::from(step) / 32.;
                    let u = 1. - t;
                    points.push(std::array::from_fn(|i| {
                        u * u * u * start[i]
                            + 3. * u * u * t * a[i]
                            + 3. * u * t * t * b[i]
                            + t * t * t * end[i]
                    }));
                }
            }
            PathSegment::Close => geometry::clip_contour(&mut pen, std::mem::take(&mut points)),
            PathSegment::QuadTo(..) => unreachable!("SVG quadratics are converted to cubics"),
        }
    }
    pen.0.finish()
}

fn color([r, g, b, a]: Color) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

fn paint(rgba: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color(rgba));
    paint
}

fn square(start: f64, side: f64, radius: f64) -> Result<Path> {
    let lo = start as f32;
    let hi = (start + side) as f32;
    let r = radius.clamp(0., side / 2.) as f32;
    if r == 0. {
        let rect = Rect::from_ltrb(lo, lo, hi, hi).context("Invalid QR rectangle")?;
        return Ok(PathBuilder::from_rect(rect));
    }
    let d = r * (1. - 0.552_284_8);
    let mut path = PathBuilder::new();
    path.move_to(lo + r, lo);
    path.line_to(hi - r, lo);
    path.cubic_to(hi - d, lo, hi, lo + d, hi, lo + r);
    path.line_to(hi, hi - r);
    path.cubic_to(hi, hi - d, hi - d, hi, hi - r, hi);
    path.line_to(lo + r, hi);
    path.cubic_to(lo + d, hi, lo, hi - d, lo, hi - r);
    path.line_to(lo, lo + r);
    path.cubic_to(lo, lo + d, lo + d, lo, lo + r, lo);
    path.close();
    path.finish().context("Invalid rounded QR rectangle")
}

fn mask(pixels: u32, path: &Path) -> Result<Mask> {
    let mut mask = Mask::new(pixels, pixels).context("Invalid QR mask size")?;
    mask.fill_path(path, FillRule::Winding, true, Transform::identity());
    Ok(mask)
}

fn asset(file: &Attachment, side: f64) -> Result<Pixmap> {
    let raw = scaled_asset(file, side)?.into_rgba8();
    let mut image = Pixmap::new(raw.width(), raw.height()).context("Invalid QR image size")?;
    for (pixel, source) in image.pixels_mut().iter_mut().zip(raw.pixels()) {
        let [r, g, b, a] = source.0;
        *pixel = ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    Ok(image)
}

fn place(canvas: &mut Pixmap, image: &Pixmap, left: f64, top: f64, side: f64) {
    let w = f64::from(image.width());
    let h = f64::from(image.height());
    let scale = side / w.max(h);
    let x = left + (side - w * scale) / 2.;
    let y = top + (side - h * scale) / 2.;
    let transform = Transform::from_row(scale as f32, 0., 0., scale as f32, x as f32, y as f32);
    let style = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    canvas.draw_pixmap(0, 0, image.as_ref(), &style, transform, None);
}

pub(super) fn draw(
    state: &State,
    cell: Option<&Attachment>,
    logo: Option<&Attachment>,
) -> Result<(Vec<u8>, matrix::Matrix)> {
    let m = matrix::encode(state, logo.is_some())?;
    let w = state.width;
    let pixels = w as u32;
    let mut canvas = Pixmap::new(pixels, pixels).context("Invalid QR size")?;
    let transform = Transform::identity();
    canvas.fill(color(state.background));
    if state.border_width > 0. {
        let stroke = state.border_width;
        let mut frame = PathBuilder::new();
        frame.push_path(&square(0., w, 0.)?);
        if stroke < w / 2. {
            frame.push_path(&square(
                stroke,
                w - 2. * stroke,
                state.border_radius - stroke,
            )?);
        }
        canvas.fill_path(
            &frame.finish().context("Invalid QR frame")?,
            &paint(state.border_color),
            FillRule::EvenOdd,
            transform,
            None,
        );
    }
    if let Some((first, count)) = m.clear {
        let start = (first as f64 + state.quiet_zone) * m.pixel;
        let patch = square(start, count as f64 * m.pixel, state.center_radius)?;
        canvas.fill_path(
            &patch,
            &paint(state.center_background.unwrap_or(state.background)),
            FillRule::Winding,
            transform,
            None,
        );
    }
    if state.shape == Shape::Image {
        let side = m.pixel - state.gap;
        let image = asset(cell.context("Choose a cell image")?, side)?;
        let origin = state.quiet_zone * m.pixel + state.gap * 0.5;
        for y in 0..m.side {
            for x in 0..m.side {
                if m.dark(x, y) {
                    place(
                        &mut canvas,
                        &image,
                        origin + x as f64 * m.pixel,
                        origin + y as f64 * m.pixel,
                        side,
                    );
                }
            }
        }
    } else {
        let mut pen = Pen(PathBuilder::new());
        geometry::trace(&mut pen, state, &m)?;
        let grid = pen.0.finish().context("Empty QR grid")?;
        let clip = if logo.is_some() {
            let span = state.logo_size() + state.center_padding * 2.;
            let mut keep = mask(pixels, &square((w - span) / 2., span, 0.)?)?;
            keep.invert();
            Some(keep)
        } else {
            None
        };
        let mut ink = paint(state.foreground);
        ink.anti_alias = !matches!(state.shape, Shape::Square | Shape::Rounded)
            || state.cell_radius(m.pixel) != 0.
            || state.gap != 0.;
        canvas.fill_path(&grid, &ink, FillRule::Winding, transform, clip.as_ref());
        if state.cell_border_width > 0. {
            ink.set_color(color(state.cell_border_color));
            let stroke = Stroke {
                width: state.cell_border_width as f32,
                ..Default::default()
            };
            canvas.stroke_path(&grid, &ink, &stroke, transform, clip.as_ref());
        }
    }
    if let Some(logo) = logo {
        let side = state.logo_size();
        let start = (w - side) / 2.;
        place(&mut canvas, &asset(logo, side)?, start, start, side);
    }
    if state.border_radius > 0. {
        canvas.apply_mask(&mask(pixels, &square(0., w, state.border_radius)?)?);
    }
    Ok((canvas.encode_png()?, m))
}
