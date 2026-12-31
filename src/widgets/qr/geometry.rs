//! Vector module paths for both the screen preview and exported symbols.
use std::f64::consts::{FRAC_PI_2, TAU};

use anyhow::{Context as _, Result, ensure};
#[cfg(target_os = "linux")]
use cairo::{Context, Path, PathSegment};
use svgtypes::{SimplePathSegment as Segment, SimplifyingPathParser};

use super::{Shape, State, matrix::Matrix};

// Emit exactly the same contours for Cairo and the portable PNG renderer.
pub(super) trait Contours {
    type Cell;
    fn move_to(&mut self, x: f64, y: f64);
    fn line_to(&mut self, x: f64, y: f64);
    fn curve_to(&mut self, a: f64, b: f64, c: f64, d: f64, x: f64, y: f64);
    fn close_path(&mut self);
    fn circle(&mut self, x: f64, y: f64, radius: f64);
    fn custom(data: &str, viewbox: [f64; 4]) -> Result<(Self::Cell, usize)>;
    fn place(&mut self, cell: &Self::Cell, x: f64, y: f64, side: f64) -> Result<()>;
}

#[cfg(target_os = "linux")]
impl Contours for &Context {
    type Cell = Path;
    fn move_to(&mut self, x: f64, y: f64) {
        Context::move_to(self, x, y);
    }
    fn line_to(&mut self, x: f64, y: f64) {
        Context::line_to(self, x, y);
    }
    fn curve_to(&mut self, a: f64, b: f64, c: f64, d: f64, x: f64, y: f64) {
        Context::curve_to(self, a, b, c, d, x, y);
    }
    fn close_path(&mut self) {
        Context::close_path(self);
    }
    fn circle(&mut self, x: f64, y: f64, radius: f64) {
        self.new_sub_path();
        self.arc(x, y, radius, 0., TAU);
        self.close_path();
    }
    fn custom(data: &str, viewbox: [f64; 4]) -> Result<(Path, usize)> {
        let path = custom_path(data, viewbox)?;
        let count = path.iter().count();
        Ok((path, count))
    }
    fn place(&mut self, cell: &Path, x: f64, y: f64, side: f64) -> Result<()> {
        self.save()?;
        self.translate(x, y);
        self.scale(side, side);
        self.append_path(cell);
        self.restore()?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(super) fn modules(mut ctx: &Context, s: &State, m: &Matrix) -> Result<()> {
    trace(&mut ctx, s, m)?;
    Ok(ctx.status()?)
}

pub(super) fn trace<C: Contours>(ctx: &mut C, s: &State, m: &Matrix) -> Result<()> {
    if m.pixel == 0. || s.shape == Shape::Image {
        return Ok(());
    }
    let size = m.pixel - s.gap;
    let radius = s.cell_radius(m.pixel).min(size / 2.);
    let origin = s.quiet_zone * m.pixel;
    if s.connected() {
        outline(ctx, m, origin, radius);
        return Ok(());
    }

    // Parse and clip once, before repeating the path on every dark module.
    let custom = if matches!(s.shape, Shape::Path) {
        let (path, segments) = C::custom(&s.path, s.viewbox)?;
        let count: usize = (0..m.side)
            .map(|y| (0..m.side).filter(|&x| m.dark(x, y)).count())
            .sum();
        ensure!(
            count * segments <= 500_000,
            "Simplify the SVG path for a QR code with this many modules"
        );
        Some(path)
    } else {
        None
    };
    let offset = origin + s.gap / 2.;
    let half = size / 2.;
    for y in 0..m.side {
        for x in 0..m.side {
            if !m.dark(x, y) {
                continue;
            }
            let left = offset + x as f64 * m.pixel;
            let top = offset + y as f64 * m.pixel;
            match s.shape {
                Shape::Square | Shape::Rounded if radius == 0. => {
                    ctx.move_to(left, top);
                    ctx.line_to(left + size, top);
                    ctx.line_to(left + size, top + size);
                    ctx.line_to(left, top + size);
                    ctx.close_path();
                }
                Shape::Square | Shape::Rounded => {
                    ctx.move_to(left + radius, top);
                    corner(ctx, left + size, top, 0, 1, radius);
                    corner(ctx, left + size, top + size, 1, 2, radius);
                    corner(ctx, left, top + size, 2, 3, radius);
                    corner(ctx, left, top, 3, 0, radius);
                    ctx.close_path();
                }
                Shape::Circle => {
                    ctx.circle(left + half, top + half, half);
                }
                Shape::Path => {
                    ctx.place(custom.as_ref().unwrap(), left, top, size)?;
                }
                Shape::Image => unreachable!(),
                Shape::Diamond | Shape::Triangle | Shape::Hexagon | Shape::Star => {
                    let points = match s.shape {
                        Shape::Triangle => 3,
                        Shape::Hexagon => 6,
                        Shape::Star => 10,
                        _ => 4,
                    };
                    ctx.move_to(left + half, top);
                    for i in 1..points {
                        let angle = TAU * i as f64 / points as f64 - FRAC_PI_2;
                        let r = if points == 10 && i % 2 == 1 {
                            half * 0.46
                        } else {
                            half
                        };
                        ctx.line_to(left + half + r * angle.cos(), top + half + r * angle.sin());
                    }
                    ctx.close_path();
                }
            }
        }
    }
    Ok(())
}

// East, south, west, north in screen coordinates. Every boundary edge keeps
// dark ink to its right, so holes automatically get the opposite winding.
const DIR: [(f64, f64); 4] = [(1., 0.), (0., 1.), (-1., 0.), (0., -1.)];

fn outline(ctx: &mut impl Contours, m: &Matrix, origin: f64, radius: f64) {
    let side = m.side;
    let stride = side + 1;
    let mut edges = vec![0u8; stride * stride];
    for y in 0..side {
        for x in 0..side {
            if !m.dark(x, y) {
                continue;
            }
            let v = y * stride + x;
            if y == 0 || !m.dark(x, y - 1) {
                edges[v] |= 1 << 0;
            }
            if x + 1 == side || !m.dark(x + 1, y) {
                edges[v + 1] |= 1 << 1;
            }
            if y + 1 == side || !m.dark(x, y + 1) {
                edges[v + 1 + stride] |= 1 << 2;
            }
            if x == 0 || !m.dark(x - 1, y) {
                edges[v + stride] |= 1 << 3;
            }
        }
    }

    let pos = |v: usize| {
        (
            origin + (v % stride) as f64 * m.pixel,
            origin + (v / stride) as f64 * m.pixel,
        )
    };
    for start in 0..edges.len() {
        while edges[start] != 0 {
            let mut v = start;
            let first = edges[start].trailing_zeros() as usize;
            let (x, y) = pos(v);
            ctx.move_to(x + DIR[first].0 * radius, y + DIR[first].1 * radius);
            let mut dir = first;
            loop {
                edges[v] &= !(1 << dir);
                v = match dir {
                    0 => v + 1,
                    1 => v + stride,
                    2 => v - 1,
                    _ => v - stride,
                };
                // At a diagonal contact turn right to keep the two dark
                // corners separate. Else there is only one unvisited exit.
                let right = (dir + 1) % 4;
                let next = if v == start {
                    first
                } else if edges[v] & (1 << right) != 0 {
                    right
                } else {
                    edges[v].trailing_zeros() as usize
                };
                if next != dir {
                    let (x, y) = pos(v);
                    corner(ctx, x, y, dir, next, radius);
                }
                if v == start {
                    break;
                }
                dir = next;
            }
            ctx.close_path();
        }
    }
}

// A quadratic corner cuts in by r/4 on the diagonal. This is the same
// clearance used by the matrix builder when reserving space for a logo.
fn corner(ctx: &mut impl Contours, x: f64, y: f64, incoming: usize, outgoing: usize, r: f64) {
    let (dx, dy) = DIR[incoming];
    ctx.line_to(x - r * dx, y - r * dy);
    if r > 0. {
        let (ex, ey) = DIR[outgoing];
        ctx.curve_to(
            x - r * dx / 3.,
            y - r * dy / 3.,
            x + r * ex / 3.,
            y + r * ey / 3.,
            x + r * ex,
            y + r * ey,
        );
    }
}

pub(super) fn parse_custom(
    ctx: &mut impl Contours,
    data: &str,
    [vx, vy, w, h]: [f64; 4],
) -> Result<()> {
    ensure!(
        w > 0. && h > 0. && w.is_finite() && h.is_finite(),
        "Use a positive SVG viewBox"
    );
    ensure!(data.len() <= 8192, "SVG path exceeds 8192 bytes");
    // The simplifying parser expands arcs into a buffer before yielding the
    // first curve. Bound extreme radii and endpoints before that expansion.
    for (i, raw) in svgtypes::PathParser::from(data).enumerate() {
        ensure!(i < 256, "Use at most 256 SVG path commands");
        if let svgtypes::PathSegment::EllipticalArc { rx, ry, x, y, .. } =
            raw.context("Invalid SVG path")?
        {
            ensure!(
                [rx, ry]
                    .iter()
                    .all(|r| *r == 0. || (1e-6..=1e7).contains(&r.abs()))
                    && x.abs() <= 1e7
                    && y.abs() <= 1e7,
                "SVG arc dimensions are out of range"
            );
        }
    }

    let mut current = (0., 0.);
    let mut start = current;
    let point = |x: f64, y: f64| -> Result<(f64, f64)> {
        let u = (x - vx) / w;
        let v = (y - vy) / h;
        ensure!(
            x.abs() <= 1e7 && y.abs() <= 1e7 && u.abs() <= 64. && v.abs() <= 64.,
            "SVG coordinates are out of range for this viewBox"
        );
        Ok((u, v))
    };
    for (i, item) in SimplifyingPathParser::from(data).enumerate() {
        ensure!(i < 256, "Use a simpler SVG path");
        match item.context("Invalid SVG path")? {
            Segment::MoveTo { x, y } => {
                let (x, y) = point(x, y)?;
                ctx.move_to(x, y);
                current = (x, y);
                start = current;
            }
            Segment::LineTo { x, y } => {
                let (x, y) = point(x, y)?;
                ctx.line_to(x, y);
                current = (x, y);
            }
            Segment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                let (a, b) = point(x1, y1)?;
                let (c, d) = point(x2, y2)?;
                let (x, y) = point(x, y)?;
                ctx.curve_to(a, b, c, d, x, y);
                current = (x, y);
            }
            Segment::Quadratic { x1, y1, x, y } => {
                let (u, v) = current;
                let (a, b) = point(x1, y1)?;
                let (x, y) = point(x, y)?;
                ctx.curve_to(
                    (u + 2. * a) / 3.,
                    (v + 2. * b) / 3.,
                    (x + 2. * a) / 3.,
                    (y + 2. * b) / 3.,
                    x,
                    y,
                );
                current = (x, y);
            }
            Segment::ClosePath => {
                ctx.close_path();
                current = start;
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn custom_path(data: &str, viewbox: [f64; 4]) -> Result<Path> {
    // Use a high-resolution coordinate system for Cairo's fixed-point path
    // storage. copy_path returns the geometry in normalized user coordinates.
    let surface = cairo::RecordingSurface::create(cairo::Content::Alpha, None)?;
    let ctx = Context::new(&surface)?;
    ctx.scale(256., 256.);
    parse_custom(&mut &ctx, data, viewbox)?;
    let (left, top, right, bottom) = ctx.path_extents()?;
    if left < 0. || top < 0. || right > 1. || bottom > 1. {
        clip_to_cell(&ctx)?;
    }
    let (left, top, right, bottom) = ctx.path_extents()?;
    ensure!(
        left < right && top < bottom,
        "Enter an SVG path visible in this viewBox"
    );
    Ok(ctx.copy_path()?)
}

// Only paths crossing the viewBox need flattening. Clip each contour once
// against the four sides, retaining winding so cutouts stay transparent.
#[cfg(target_os = "linux")]
fn clip_to_cell(mut ctx: &Context) -> Result<()> {
    let path = ctx.copy_path_flat()?;
    ctx.new_path();
    let mut points = Vec::new();
    for cmd in path.iter().chain([PathSegment::ClosePath]) {
        if let PathSegment::LineTo((x, y)) = cmd {
            points.push([x, y]);
            continue;
        }
        clip_contour(&mut ctx, std::mem::take(&mut points));
        if let PathSegment::MoveTo((x, y)) = cmd {
            points.push([x, y]);
        }
    }
    Ok(ctx.status()?)
}

pub(super) fn clip_contour(ctx: &mut impl Contours, mut points: Vec<[f64; 2]>) {
    for (axis, limit) in [(0, 0.), (0, 1.), (1, 0.), (1, 1.)] {
        let Some(mut prev) = points.last().copied() else {
            break;
        };
        let inside = |p: [f64; 2]| {
            if limit == 0. {
                p[axis] >= 0.
            } else {
                p[axis] <= 1.
            }
        };
        let mut clipped = Vec::with_capacity(points.len());
        for p in points {
            if inside(p) != inside(prev) {
                let t = (limit - prev[axis]) / (p[axis] - prev[axis]);
                let other = 1 - axis;
                let mut hit = [limit; 2];
                hit[other] = prev[other] + t * (p[other] - prev[other]);
                clipped.push(hit);
            }
            if inside(p) {
                clipped.push(p);
            }
            prev = p;
        }
        points = clipped;
    }
    if let [[x, y], rest @ ..] = points.as_slice()
        && rest.len() >= 2
    {
        ctx.move_to(*x, *y);
        for [x, y] in rest {
            ctx.line_to(*x, *y);
        }
        ctx.close_path();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::{Rounding, matrix::encode};
    use super::*;

    fn draw(s: &State, logo: bool) -> Result<(Context, Matrix)> {
        let surface = cairo::RecordingSurface::create(cairo::Content::Alpha, None)?;
        let ctx = Context::new(&surface)?;
        let m = encode(s, logo)?;
        modules(&ctx, s, &m)?;
        Ok((ctx, m))
    }

    fn example() -> State {
        State {
            value: "hello".into(),
            width: 290.,
            ..Default::default()
        }
    }

    #[test]
    fn connected_corners_keep_holes_and_diagonals_open() -> Result<()> {
        for radius in [3., 30.] {
            let s = State {
                radius: Some(radius),
                ..example()
            };
            let (ctx, m) = draw(&s, false)?;
            assert_eq!(m.pixel, 10.);
            assert!(!ctx.in_fill(40.5, 40.5)?);
            assert!(ctx.in_fill(50.5, 50.5)?);
            assert!(!ctx.in_fill(55., 55.)?);
            assert!(!ctx.in_stroke(50., 45.)?);
            let mut diagonals = 0;
            for y in 0..m.side {
                for x in 0..m.side {
                    let cx = 45. + x as f64 * 10.;
                    let cy = 45. + y as f64 * 10.;
                    assert_eq!(ctx.in_fill(cx, cy)?, m.dark(x, y));
                    if m.dark(x, y) != m.dark(x + 1, y)
                        && m.dark(x, y) == m.dark(x + 1, y + 1)
                        && m.dark(x + 1, y) == m.dark(x, y + 1)
                    {
                        diagonals += 1;
                        for dx in [4.5, 5.5] {
                            for dy in [4.5, 5.5] {
                                assert!(!ctx.in_fill(cx + dx, cy + dy)?);
                            }
                        }
                    }
                }
            }
            assert!(diagonals > 0);
        }
        Ok(())
    }

    #[test]
    fn logo_knockout_preserves_concave_quadratic_corners() -> Result<()> {
        let s = State {
            value: "https://layercake.test".into(),
            width: 280.,
            radius: Some(3.),
            center_size: Some(30.),
            center_padding: 2.,
            ..Default::default()
        };
        let (ctx, m) = draw(&s, true)?;
        let (first, _) = m.clear.unwrap();
        let corner = (first as f64 + s.quiet_zone) * m.pixel;
        assert!(ctx.in_fill(corner + 0.4, corner + 0.4)?);
        assert!(!ctx.in_fill(corner + 2.8, corner + 2.8)?);
        assert!(
            ctx.copy_path()?
                .iter()
                .any(|s| matches!(s, PathSegment::CurveTo(..)))
        );
        Ok(())
    }

    #[test]
    fn separate_cells_keep_their_own_borders_and_gaps() -> Result<()> {
        let mut s = State {
            rounding: Rounding::Cell,
            radius: Some(3.),
            ..example()
        };
        let (ctx, _) = draw(&s, false)?;
        assert!(ctx.in_stroke(50., 45.)?);
        assert!(!ctx.in_fill(50.5, 50.5)?);
        s.gap = 2.;
        s.path = "M0 0H2V1H0Z".into();
        for shape in [
            Shape::Square,
            Shape::Rounded,
            Shape::Circle,
            Shape::Diamond,
            Shape::Triangle,
            Shape::Hexagon,
            Shape::Star,
            Shape::Path,
        ] {
            s.shape = shape;
            let (ctx, _) = draw(&s, false)?;
            assert!(ctx.in_fill(45., 45.)?, "{shape:?}");
            assert!(!ctx.in_fill(50., 45.)?, "{shape:?}");
            assert!(!ctx.in_fill(115., 45.)?, "{shape:?}");
        }
        Ok(())
    }

    #[test]
    fn svg_preserves_curves_and_bounds_parse_work() -> Result<()> {
        let path = custom_path("M10 25q5 -10 10 0a5 5 0 0 1 -10 0z", [10., 20., 10., 10.])?;
        assert!(path.iter().any(|s| matches!(s, PathSegment::CurveTo(..))));
        let view = [0., 0., 1., 1.];
        for invalid in ["", "M0", "M0 0A1e200 1 0 0 0 1 1", "M9 9h1v1z"] {
            assert!(custom_path(invalid, view).is_err());
        }
        assert!(custom_path(&"M0 0H1V1Z".repeat(100), view).is_err());
        Ok(())
    }
}
