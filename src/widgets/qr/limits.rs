//! Numeric limits follow the encoded module size, including after the user
//! changes the payload, error correction, output width or logo on another tab.
use super::{MAX_WIDTH, Rounding, Shape, State, matrix};
use std::ops::RangeInclusive;

pub(super) const WIDTH: RangeInclusive<f64> = 128. ..=MAX_WIDTH;
pub(super) const QUIET_ZONE: RangeInclusive<f64> = 0. ..=12.;

pub(super) fn viewbox(index: usize) -> RangeInclusive<f64> {
    if index < 2 {
        -4096. ..=4096.
    } else {
        0.01..=4096.
    }
}

pub(super) fn gap(pixel: f64) -> f64 {
    pixel * 0.5
}

pub(super) fn cell_border(pixel: f64) -> f64 {
    pixel * 0.4
}

pub(super) fn frame(s: &State, pixel: f64) -> f64 {
    let outline = if s.shape == Shape::Image {
        0.
    } else {
        s.cell_border_width / 2.
    };
    (s.quiet_zone * pixel - outline).max(0.)
}

pub(super) fn frame_radius(s: &State, pixel: f64) -> f64 {
    // A quarter circle cuts just under a third of its radius off each
    // axis at the diagonal. Leave the corner finder squares intact.
    let margin = (frame(s, pixel) - s.border_width).max(0.);
    (s.border_width + 3. * margin).min(s.width / 2.)
}

pub(super) fn logo_span(s: &State) -> f64 {
    // Bound the entire knockout including padding. This also leaves space
    // for rounded and outlined modules at maximum payload and quiet zone.
    s.width * 0.18
}

pub(super) fn padding(s: &State) -> f64 {
    (logo_span(s) - s.logo_size()).max(0.) / 2.
}

pub(super) fn logo_radius(s: &State) -> f64 {
    s.logo_size() / 2. + s.center_padding
}

fn bound(value: &mut f64, range: RangeInclusive<f64>) {
    *value = value.max(*range.start()).min(*range.end());
}

pub(super) fn apply(s: &mut State, logo: bool) -> f64 {
    bound(&mut s.width, WIDTH);
    s.width = s.width.round();
    bound(&mut s.quiet_zone, QUIET_ZONE);
    for (idx, value) in s.viewbox.iter_mut().enumerate() {
        bound(value, viewbox(idx));
    }
    let max_logo = logo_span(s);
    if let Some(size) = &mut s.center_size {
        bound(size, 1. ..=max_logo);
    }
    s.center_padding = s.center_padding.max(0.).min(padding(s));
    s.center_radius = s.center_radius.max(0.).min(logo_radius(s));
    s.gap = s.gap.max(0.);
    if s.gap > 0. && s.rounding == Rounding::Continuous {
        s.rounding = Rounding::Auto;
    }
    s.cell_border_width = s.cell_border_width.max(0.);
    if let Some(radius) = &mut s.radius {
        *radius = radius.max(0.);
    }
    let pixel = matrix::layout(s, logo).map_or(s.width / (21. + 2. * s.quiet_zone), |l| l.pixel);
    s.gap = s.gap.min(gap(pixel));
    if let Some(radius) = &mut s.radius {
        *radius = radius.min((pixel - s.gap) / 2.);
    }
    s.cell_border_width = s.cell_border_width.min(cell_border(pixel));
    s.border_width = s.border_width.max(0.).min(frame(s, pixel));
    s.border_radius = s.border_radius.max(0.).min(frame_radius(s, pixel));
    pixel
}

#[cfg(test)]
mod tests {
    use super::super::{Level, MAX_PAYLOAD_BYTES};
    use super::*;

    #[test]
    fn changing_code_size_or_density_keeps_cell_frame_and_logo_in_bounds() -> anyhow::Result<()> {
        for (width, quiet_zone) in [(128., 0.), (128., 12.), (220., 4.), (4096., 12.)] {
            for size in [1, 72, MAX_PAYLOAD_BYTES] {
                for logo in [false, true] {
                    for level in [Level::Auto, Level::L, Level::M, Level::Q, Level::H] {
                        let mut s = State {
                            value: "x".repeat(size),
                            width,
                            quiet_zone,
                            level,
                            shape: Shape::Rounded,
                            gap: 4096.,
                            radius: Some(4096.),
                            cell_border_width: 4096.,
                            center_size: Some(4096.),
                            center_padding: 4096.,
                            center_radius: 4096.,
                            border_width: 4096.,
                            border_radius: 4096.,
                            ..Default::default()
                        };
                        let pixel = apply(&mut s, logo);
                        let m = matrix::encode(&s, logo)?;
                        assert_eq!(pixel, m.pixel);
                        assert!(s.gap <= pixel / 2. && s.cell_border_width < pixel - s.gap);
                        assert!(s.radius.unwrap() <= (pixel - s.gap) / 2.);
                        assert!(s.border_width <= s.quiet_zone * pixel);
                        assert!(s.border_radius <= s.width / 2.);
                        assert!(s.logo_size() + s.center_padding * 2. <= logo_span(&s));
                        let prior = s.clone();
                        apply(&mut s, logo);
                        assert_eq!(s, prior);
                        s.width = 128.;
                        s.gap = 0.;
                        s.value = "x".repeat(MAX_PAYLOAD_BYTES);
                        apply(&mut s, logo);
                        matrix::encode(&s, logo)?;
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn numeric_extremes_are_finite_and_optional_sizes_can_stay_automatic() {
        let mut s = State {
            width: f64::INFINITY,
            quiet_zone: -1.,
            center_size: Some(-4.),
            center_padding: f64::INFINITY,
            border_radius: f64::NAN,
            radius: Some(f64::NAN),
            viewbox: [-1e7, 1e7, -2., 1e7],
            ..Default::default()
        };
        apply(&mut s, true);
        assert_eq!(s.width, MAX_WIDTH);
        assert_eq!(s.quiet_zone, 0.);
        assert_eq!(s.viewbox, [-4096., 4096., 0.01, 4096.]);
        assert_eq!(s.center_size, Some(1.));
        assert_eq!(s.center_padding, padding(&s));
        assert_eq!(s.radius, Some(0.));
        assert_eq!(s.border_radius, 0.);
        s.width = -1.;
        s.quiet_zone = 1000.;
        s.radius = None;
        s.center_size = None;
        apply(&mut s, true);
        assert_eq!(s.width, 128.);
        assert_eq!(s.quiet_zone, 12.);
        assert!(s.radius.is_none() && s.center_size.is_none());
    }
}
