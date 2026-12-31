//! Match Layercake's QR symbols: one byte segment, no ECC boost, mask 0.
use super::{Level, MAX_PAYLOAD_BYTES, Rounding, Shape, State};
use anyhow::{Result, bail, ensure};
use qrcode::{
    Color, EcLevel, Version,
    bits::Bits,
    canvas::{Canvas, MaskPattern, Module},
    ec,
    types::Mode,
};

#[derive(Clone, Debug)]
pub(super) struct Matrix {
    pub(super) side: usize,
    pub(super) version: u8,
    pub(super) level: Level,
    pub(super) pixel: f64,
    /// Both axes use the same (first module, count) in symbol coordinates.
    pub(super) clear: Option<(usize, usize)>,
    cells: Vec<Color>,
}

impl Matrix {
    pub(super) fn dark(&self, x: usize, y: usize) -> bool {
        x < self.side && y < self.side && self.cells[y * self.side + x] == Color::Dark
    }
}

fn clearance(s: &State, side: usize, pixel: f64) -> Result<(usize, usize)> {
    // A continuous quadratic corner can extend a quarter-radius into a
    // cleared module. Image cells have no outline, regardless of the setting.
    let corner = if s.connected() {
        s.cell_radius(pixel).min(pixel / 2.) / 4.
    } else {
        0.
    };
    let outline = if s.shape == Shape::Image {
        0.
    } else {
        s.cell_border_width.min(super::limits::cell_border(pixel))
    };
    let margin = corner + outline / 2.;
    let span = s.logo_size() + 2. * s.center_padding + 2. * margin;
    // The symbol always has an odd side. Round up to an odd number of
    // modules to keep the logo centered without cutting any cell in half.
    let count = (span / pixel).ceil() as usize | 1;
    ensure!(
        count <= side,
        "The logo and padding must fit inside the QR symbol"
    );
    Ok(((side - count) / 2, count))
}

pub(super) fn encode(s: &State, logo: bool) -> Result<Matrix> {
    ensure!(
        s.value.len() <= MAX_PAYLOAD_BYTES,
        "Use at most {MAX_PAYLOAD_BYTES} UTF-8 bytes"
    );
    ensure!(
        s.width.is_finite() && s.width >= 0. && s.quiet_zone.is_finite() && s.quiet_zone >= 0.,
        "Width and quiet zone must be finite and non-negative"
    );
    ensure!(
        s.gap.is_finite()
            && s.gap >= 0.
            && s.radius.is_none_or(|r| r.is_finite() && r >= 0.)
            && s.cell_border_width.is_finite()
            && s.cell_border_width >= 0.,
        "Cell gap, rounding and border width must be finite and non-negative"
    );
    ensure!(
        s.rounding != Rounding::Continuous || s.gap == 0.,
        "Continuous rounding requires a zero cell gap"
    );
    if logo {
        let size = s.logo_size();
        ensure!(
            s.width > 0.
                && size >= 0.
                && s.center_padding >= 0.
                && size + s.center_padding * 2. <= s.width,
            "The logo and padding must fit inside the QR code"
        );
    }
    let Layout {
        version,
        level,
        ecc,
        pixel,
        clear,
    } = layout(s, logo)?;
    ensure!(
        s.width == 0. || s.gap < pixel,
        "Cell gap must be smaller than a QR module"
    );
    let qr = Version::Normal(i16::from(version));
    let side = qr.width() as usize;
    let mut canvas = Canvas::new(qr, ecc);
    canvas.draw_all_functional_patterns();
    let mut bits = Bits::new(qr);
    bits.push_byte_data(s.value.as_bytes())?;
    bits.push_terminator(ecc)?;
    let (data, parity) = ec::construct_codewords(&bits.into_bytes(), qr, ecc)?;
    canvas.draw_data(&data, &parity);
    canvas.apply_mask(MaskPattern::Checkerboard);
    let mut cells = canvas.into_colors();
    if let Some((first, count)) = clear {
        for y in first..first + count {
            let from = y * side + first;
            cells[from..from + count].fill(Color::Light);
        }
    }
    Ok(Matrix {
        side,
        version,
        level,
        pixel,
        clear,
        cells,
    })
}

pub(super) struct Layout {
    version: u8,
    level: Level,
    ecc: EcLevel,
    pub(super) pixel: f64,
    clear: Option<(usize, usize)>,
}

// The locations of control patterns depend only on the version. Measure
// once so adjusting a slider never requires encoding or drawing a symbol.
fn center_capacity(version: u8) -> usize {
    use std::sync::OnceLock;
    static CAPACITY: [OnceLock<usize>; 40] = [const { OnceLock::new() }; 40];
    *CAPACITY[usize::from(version - 1)].get_or_init(|| {
        let qr = Version::Normal(i16::from(version));
        let mut canvas = Canvas::new(qr, EcLevel::L);
        canvas.draw_all_functional_patterns();
        let center = qr.width() / 2;
        // Expand the square one ring at a time. Stop at the first reserved
        // module, whether it is a light or dark part of a control pattern.
        for r in 0..=center {
            let (lo, hi) = (center - r, center + r);
            if (lo..=hi).any(|i| {
                [(lo, i), (hi, i), (i, lo), (i, hi)]
                    .into_iter()
                    .any(|(x, y)| canvas.get(x, y) != Module::Empty)
            }) {
                return (2 * r as usize).saturating_sub(1);
            }
        }
        qr.width() as usize
    })
}

pub(super) fn layout(s: &State, logo: bool) -> Result<Layout> {
    let (level, ecc) = match s.level {
        Level::Auto if logo => (Level::H, EcLevel::H),
        Level::Auto | Level::L => (Level::L, EcLevel::L),
        Level::M => (Level::M, EcLevel::M),
        Level::Q => (Level::Q, EcLevel::Q),
        Level::H => (Level::H, EcLevel::H),
    };
    for version in 1u8..=40 {
        let qr = Version::Normal(i16::from(version));
        let bits = Bits::new(qr);
        // Versions 1–9 have an eight-bit byte count. Check the segment
        // capacity before writing that count, which cannot represent 256.
        let header = 4 + Mode::Byte.length_bits_count(qr);
        if header + s.value.len() * 8 > bits.max_len(ecc)? {
            continue;
        }
        let side = qr.width() as usize;
        let pixel = s.width / (side as f64 + s.quiet_zone * 2.);
        let clear = if logo {
            let area = clearance(s, side, pixel)?;
            if area.1 > center_capacity(version) {
                continue;
            }
            Some(area)
        } else {
            None
        };
        return Ok(Layout {
            version,
            level,
            ecc,
            pixel,
            clear,
        });
    }
    bail!("The logo overlaps QR control patterns. Reduce the logo size or padding.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(qr: &Matrix, y: usize) -> String {
        (0..qr.side)
            .map(|x| if qr.dark(x, y) { '1' } else { '0' })
            .collect()
    }

    fn example() -> State {
        State {
            value: "https://layercake.test".into(),
            width: 220.,
            quiet_zone: 4.,
            ..Default::default()
        }
    }

    #[test]
    fn byte_mode_and_fixed_mask_across_correction_levels() -> Result<()> {
        for (level, side, middle, full) in [
            (Level::L, 25, "1001111010110100111001011", 33),
            (Level::M, 25, "0010011111110100111001011", 37),
            (Level::Q, 29, "10010010000111101100110100101", 45),
            (Level::H, 29, "11001110011011100110111100111", 49),
        ] {
            let mut s = State { level, ..example() };
            let qr = encode(&s, false)?;
            assert_eq!((qr.side, qr.level, qr.clear), (side, level, None));
            assert_eq!(row(&qr, side / 2), middle);
            s.value = "x".repeat(78);
            assert_eq!(encode(&s, false)?.side, full);
        }
        let mut s = example();
        assert_eq!(encode(&s, false)?.level, Level::L);
        for (version, bytes) in [(1, 17), (2, 32), (3, 53), (4, 78)] {
            // Numeric or alphanumeric optimization would select a smaller symbol.
            s.value = "1".repeat(bytes);
            assert_eq!(encode(&s, false)?.version, version);
        }
        s.value = "é".repeat(39);
        assert_eq!(encode(&s, false)?.version, 4);
        Ok(())
    }

    #[test]
    fn logo_avoids_format_information_and_clears_only_whole_modules() -> Result<()> {
        let s = State {
            value: "hello".into(),
            width: 290.,
            center_size: Some(40.),
            center_padding: 2.,
            radius: Some(3.),
            ..example()
        };
        let qr = encode(&s, true)?;
        assert_eq!(
            (qr.level, qr.version, qr.clear),
            (Level::H, 2, Some((9, 7)))
        );
        assert_eq!(qr.pixel, 290. / 33.);
        assert!(!qr.dark(usize::MAX, 0) && !qr.dark(0, usize::MAX));
        // Independent byte-mode, H, mask-zero reference after logo clearance.
        let rows = [
            "1111111011110010001111111",
            "1000001001101011001000001",
            "1011101000011101101011101",
            "1011101011100011001011101",
            "1011101001111111001011101",
            "1000001001100000101000001",
            "1111111010101010101111111",
            "0000000000000000000000000",
            "0010111010000100110001001",
            "0101100110000000100100111",
            "0110011010000000010110111",
            "0001100100000000011100000",
            "1011001000000000110010011",
            "0110010100000000110010111",
            "1011111100000000101000111",
            "0111010010000000100010010",
            "1011111100011111111110000",
            "0000000011011010100010111",
            "1111111001111000101011011",
            "1000001011100001100011000",
            "1011101010010010111110111",
            "1011101001111010010000110",
            "1011101010010100111010001",
            "1000001001010111001000110",
            "1111111000011001000010111",
        ];
        for (y, expected) in rows.iter().enumerate() {
            assert_eq!(row(&qr, y), *expected);
        }
        let image = State {
            shape: Shape::Image,
            cell_border_width: 250.,
            ..s
        };
        assert_eq!(encode(&image, true)?.cells, qr.cells);
        let explicit = State {
            level: Level::M,
            ..image
        };
        assert_eq!(encode(&explicit, true)?.level, Level::M);
        Ok(())
    }

    #[test]
    fn dense_alignment_patterns_fractional_quiet_zone_and_border_allowance() -> Result<()> {
        let dense = State {
            value: "x".repeat(78),
            width: 480.,
            center_size: Some(32.),
            center_padding: 1.,
            ..example()
        };
        let qr = encode(&dense, true)?;
        assert_eq!((qr.version, qr.clear), (14, Some((33, 7))));
        let fractional = State {
            width: 281.,
            quiet_zone: 4.5,
            center_size: Some(30.),
            center_padding: 1.,
            ..example()
        };
        let qr = encode(&fractional, true)?;
        assert_eq!(qr.clear, Some((12, 5)));
        assert_eq!(qr.pixel, 281. / 38.);
        let tight = State {
            width: 370.,
            radius: Some(5.),
            center_size: Some(46.),
            center_padding: 2.,
            cell_border_width: 4.,
            ..example()
        };
        assert_eq!(encode(&tight, true)?.clear, Some((11, 7)));
        Ok(())
    }

    #[test]
    fn full_byte_payload_survives_version_and_character_boundaries() -> Result<()> {
        for (level, version) in [
            (Level::Auto, 10),
            (Level::L, 10),
            (Level::M, 12),
            (Level::Q, 14),
            (Level::H, 17),
        ] {
            for value in ["a".repeat(256), "é".repeat(128), "🍪".repeat(64)] {
                let code = State {
                    value,
                    level,
                    ..example()
                };
                assert_eq!(encode(&code, false)?.version, version);
            }
        }
        let code = State {
            value: "a".repeat(256),
            ..example()
        };
        let logo = encode(&code, true)?;
        assert_eq!((logo.level, logo.version), (Level::H, 17));
        assert!(logo.clear.is_some());
        Ok(())
    }

    #[test]
    fn reject_oversized_values_invalid_gaps_and_unsafe_logos() {
        for value in ["x".repeat(257), "é".repeat(129)] {
            assert!(encode(&State { value, ..example() }, false).is_err());
        }
        for gap in [-1., f64::NAN, 220. / 33.] {
            assert!(encode(&State { gap, ..example() }, false).is_err());
        }
        let continuous = State {
            rounding: Rounding::Continuous,
            gap: 0.5,
            ..example()
        };
        assert!(encode(&continuous, false).is_err());
        let large = State {
            width: 290.,
            center_size: Some(280.),
            ..example()
        };
        assert!(encode(&large, true).is_err());
        // Fits physically, but every version through 40 has control cells
        // under the requested logo.
        let blocked = State {
            center_size: Some(110.),
            ..example()
        };
        assert!(encode(&blocked, true).is_err());
        let zero = State {
            width: 0.,
            center_size: Some(0.),
            center_padding: 0.,
            ..example()
        };
        assert!(encode(&zero, true).is_err());
        assert!(
            encode(
                &State {
                    quiet_zone: -1.,
                    ..example()
                },
                false
            )
            .is_err()
        );
    }
}
