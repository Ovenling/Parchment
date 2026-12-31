use crate::theme;
use eframe::egui::Color32;

// Dark and light canvas variants. Branches alternate right and left, so
// neighboring branches on one side are two entries apart. An odd cycle
// gives each side the full palette before a color repeats.
const BRANCHES: [(u32, u32); 13] = [
    (0x65dfa5, 0x006342),
    (0xff8db7, 0xa92358),
    (0xffc05f, 0x854300),
    (0x6ac4ff, 0x045989),
    (0xcc96ff, 0x7822aa),
    (0xb5e166, 0x495b03),
    (0xff9270, 0xaa300b),
    (0x49e4e4, 0x005e61),
    (0xa7a0ff, 0x523bb5),
    (0xf5da63, 0x685400),
    (0x80ee7e, 0x225e1f),
    (0xf18ce1, 0xa41989),
    (0x89acff, 0x1a50bb),
];

pub(super) fn branch_color(branch: usize) -> Color32 {
    if branch == 0 {
        return theme::palette().accent;
    }
    let (dark, light) = BRANCHES[(branch - 1) % BRANCHES.len()];
    let rgb = if theme::light() { light } else { dark };
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rgba, ecolor::hsv_from_rgb};

    fn hue(color: Color32) -> f32 {
        let [r, g, b, _] = color.to_array();
        hsv_from_rgb([r, g, b].map(|c| f32::from(c) / 255.)).0
    }

    fn luminance(color: Color32) -> f32 {
        let [r, g, b, _] = Rgba::from(color).to_array();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[test]
    fn neighboring_branches_stay_distinct_even_at_the_palette_boundary() {
        for theme in [theme::Theme::Aurora, theme::Theme::Porcelain] {
            theme::with_palette(theme.palette(), || {
                for i in 1..=BRANCHES.len() {
                    let color = branch_color(i);
                    for (step, minimum) in [(1, 50.), (2, 90.)] {
                        let gap = (hue(color) - hue(branch_color(i + step))).abs();
                        assert!(
                            gap.min(1. - gap) * 360. >= minimum,
                            "{theme:?} {i} + {step}"
                        );
                    }
                    for j in 1..i {
                        assert_ne!(color, branch_color(j));
                    }
                }
            });
        }
    }

    #[test]
    fn dimmed_connectors_contrast_with_every_canvas() {
        for theme in theme::Theme::ALL {
            for palette in [theme.palette(), theme.ai_palette()] {
                theme::with_palette(palette, || {
                    assert_eq!(branch_color(0), palette.accent);
                    let bg = palette.sidebar;
                    for i in 1..=BRANCHES.len() {
                        let edge = bg.blend(branch_color(i).gamma_multiply(0.76));
                        let (a, b) = (luminance(edge), luminance(bg));
                        let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                        assert!(ratio >= 3., "{theme:?} branch {i}: {ratio}");
                    }
                });
            }
        }
    }
}
