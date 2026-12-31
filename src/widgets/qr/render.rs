#[cfg(any(target_os = "android", windows))]
use super::raster::draw;
use super::{Attachment, MAX_WIDTH, State, matrix};
#[cfg(target_os = "linux")]
use super::{Color, Shape, geometry};
#[cfg(target_os = "linux")]
use anyhow::Context as _;
use anyhow::{Result, ensure};
#[cfg(target_os = "linux")]
use cairo::{Context, ImageSurface};
#[cfg(target_os = "linux")]
use std::f64::consts::FRAC_PI_2;

#[cfg(target_os = "linux")]
fn color(ctx: &Context, rgba: Color) {
    let [r, g, b, a] = rgba.map(|byte| f64::from(byte) / 255.);
    ctx.set_source_rgba(r, g, b, a);
}

#[cfg(target_os = "linux")]
fn square(ctx: &Context, start: f64, side: f64, radius: f64) {
    let r = radius.min(side * 0.5);
    if r == 0. {
        ctx.rectangle(start, start, side, side);
        return;
    }
    let low = start + r;
    let high = start + side - r;
    ctx.new_sub_path();
    for (index, (x, y)) in [(high, low), (high, high), (low, high), (low, low)]
        .into_iter()
        .enumerate()
    {
        let angle = index as f64 * FRAC_PI_2;
        ctx.arc(x, y, r, angle - FRAC_PI_2, angle);
    }
    ctx.close_path();
}

// Resample an attachment once per render, even if it appears in hundreds
// of cells. Both the logo and image cells use contain, preserving aspect.
pub(super) fn scaled_asset(file: &Attachment, side: f64) -> Result<image::DynamicImage> {
    let decoded = crate::images::decode(&file.bytes.load()?, 16384)?;
    let size = (side * 2.).ceil().clamp(1., MAX_WIDTH) as u32;
    Ok(if decoded.width().max(decoded.height()) > size {
        decoded.thumbnail(size, size)
    } else {
        decoded
    })
}

#[cfg(target_os = "linux")]
fn asset(file: &Attachment, side: f64) -> Result<ImageSurface> {
    crate::images::cairo_surface(scaled_asset(file, side)?)
}

#[cfg(target_os = "linux")]
fn place(ctx: &Context, image: &ImageSurface, x: f64, y: f64, side: f64) -> Result<()> {
    if side == 0. {
        return Ok(());
    }
    let w = f64::from(image.width());
    let h = f64::from(image.height());
    let scale = side / w.max(h);
    ctx.save()?;
    ctx.translate(x + (side - w * scale) * 0.5, y + (side - h * scale) * 0.5);
    ctx.scale(scale, scale);
    ctx.set_source_surface(image, 0., 0.)?;
    ctx.source().set_extend(cairo::Extend::Pad);
    ctx.rectangle(0., 0., w, h);
    ctx.fill()?;
    ctx.restore()?;
    Ok(())
}

pub(crate) trait QrRender {
    fn png(&self, cell: Option<&Attachment>, logo: Option<&Attachment>) -> Result<Vec<u8>>;
}

impl QrRender for State {
    fn png(&self, cell: Option<&Attachment>, logo: Option<&Attachment>) -> Result<Vec<u8>> {
        let (bytes, _) = self.render(cell, logo)?;
        Ok(bytes)
    }
}

pub(super) trait Render {
    fn render(
        &self,
        cell: Option<&Attachment>,
        logo: Option<&Attachment>,
    ) -> Result<(Vec<u8>, matrix::Matrix)>;
}

impl Render for State {
    fn render(
        &self,
        cell: Option<&Attachment>,
        logo: Option<&Attachment>,
    ) -> Result<(Vec<u8>, matrix::Matrix)> {
        ensure!(!self.value.is_empty(), "Enter text or a URL");
        let mut state = self.clone();
        super::limits::apply(&mut state, logo.is_some());
        draw(&state, cell, logo)
    }
}

#[cfg(target_os = "linux")]
fn draw(
    state: &State,
    cell: Option<&Attachment>,
    logo: Option<&Attachment>,
) -> Result<(Vec<u8>, matrix::Matrix)> {
    let m = matrix::encode(state, logo.is_some())?;
    let w = state.width;
    let pixels = w.round() as i32;
    let surface = ImageSurface::create(cairo::Format::ARgb32, pixels, pixels)?;
    let ctx = Context::new(&surface)?;
    let scale = f64::from(pixels) / w;
    ctx.scale(scale, scale);

    color(&ctx, state.background);
    ctx.paint()?;
    if state.border_width > 0. {
        let stroke = state.border_width.min(w / 2.);
        // Extend the frame to the canvas edge. Only the inside edge is
        // rounded here so a translucent frame still blends over the paper.
        ctx.set_fill_rule(cairo::FillRule::EvenOdd);
        ctx.rectangle(0., 0., w, w);
        if stroke < w / 2. {
            square(
                &ctx,
                stroke,
                w - 2. * stroke,
                (state.border_radius - stroke).max(0.),
            );
        }
        color(&ctx, state.border_color);
        ctx.fill()?;
        ctx.set_fill_rule(cairo::FillRule::Winding);
    }
    if let Some((first, count)) = m.clear {
        let start = (first as f64 + state.quiet_zone) * m.pixel;
        square(&ctx, start, count as f64 * m.pixel, state.center_radius);
        color(&ctx, state.center_background.unwrap_or(state.background));
        ctx.fill()?;
    }

    if state.shape == Shape::Image {
        let side = m.pixel - state.gap;
        let image = asset(cell.context("Choose a cell image")?, side)?;
        let origin = state.quiet_zone * m.pixel + state.gap * 0.5;
        for y in 0..m.side {
            for x in 0..m.side {
                if m.dark(x, y) {
                    place(
                        &ctx,
                        &image,
                        origin + x as f64 * m.pixel,
                        origin + y as f64 * m.pixel,
                        side,
                    )?;
                }
            }
        }
    } else {
        ctx.save()?;
        if logo.is_some() {
            // The grid omits whole cells. Also keep thick outlines and
            // concave corner fillets out of the padded logo rectangle.
            let span = state.logo_size() + state.center_padding * 2.;
            let start = (w - span) * 0.5;
            ctx.rectangle(0., 0., w, w);
            ctx.rectangle(start, start, span, span);
            ctx.set_fill_rule(cairo::FillRule::EvenOdd);
            ctx.clip();
            ctx.set_fill_rule(cairo::FillRule::Winding);
        }
        if matches!(state.shape, Shape::Square | Shape::Rounded)
            && state.cell_radius(m.pixel) == 0.
            && state.gap == 0.
        {
            ctx.set_antialias(cairo::Antialias::None);
        }
        geometry::modules(&ctx, state, &m)?;
        color(&ctx, state.foreground);
        if state.cell_border_width > 0. {
            ctx.fill_preserve()?;
            color(&ctx, state.cell_border_color);
            ctx.set_line_width(state.cell_border_width);
            ctx.stroke()?;
        } else {
            ctx.fill()?;
        }
        ctx.restore()?;
    }
    if let Some(logo) = logo {
        let side = state.logo_size();
        let start = (w - side) * 0.5;
        place(&ctx, &asset(logo, side)?, start, start, side)?;
    }
    // Antialias the outer contour once. Rounding the background and
    // stroking it separately leaves a light fringe behind a dark frame.
    if state.border_radius > 0. {
        ctx.set_operator(cairo::Operator::Clear);
        ctx.set_fill_rule(cairo::FillRule::EvenOdd);
        ctx.rectangle(0., 0., w, w);
        square(&ctx, 0., w, state.border_radius);
        ctx.fill()?;
    }
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes)?;
    Ok((bytes, m))
}
