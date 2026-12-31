//! Decorative title suffixes and list markers. Never insert theme text into
//! the user's page, exported content, or text selection.
use super::{Icon, Theme, appearance, palette};
use crate::page_icons;
use eframe::egui::{Image, Rect, Ui, Vec2, pos2, text_edit::TextEditOutput};

struct Marks {
    title: &'static str,
    bullet: &'static str,
}

impl Marks {
    fn for_theme(theme: Theme) -> Option<Self> {
        let (title, bullet) = match theme {
            Theme::Moonlit => ("✨", "sparkle"),
            Theme::Woodland | Theme::Matcha => ("🌿", "leaf"),
            Theme::Sakura => ("🌸", "🌸"),
            Theme::DeepSea => ("bubbles", "circle"),
            Theme::Ember => ("🍁", "leaf"),
            Theme::Aurora => ("snowflake", "snowflake"),
            Theme::Witchcraft => ("🌙", "sparkle"),
            Theme::Orbit => ("🪐", "sparkle"),
            Theme::Synthwave => ("zap", "zap"),
            Theme::Midway => ("🎡", "star"),
            Theme::Glowstone => ("💎", "diamond"),
            Theme::Riviera => ("🍋", "🍋"),
            Theme::Wildflower => ("🌺", "🌺"),
            Theme::CloudNine => ("🌤️", "cloud"),
            Theme::KoiGarden => ("🪷", "fish"),
            Theme::Snowbound => ("🛷", "snowflake"),
            Theme::Lavender => ("🪻", "sprout"),
            Theme::Honeycomb => ("🍯", "hexagon"),
            Theme::Lagoon => ("🐢", "shell"),
            Theme::Saffron => ("🦊", "sun"),
            Theme::AirMail => ("📬", "send"),
            Theme::Maple => ("🍁", "🍁"),
            Theme::Patisserie => ("🍰", "heart"),
            _ => return None,
        };
        Some(Self { title, bullet })
    }
}

fn image(ui: &Ui, theme: Theme, key: &str, size: f32) -> Image<'static> {
    let colors = palette();
    let tint = match theme {
        Theme::Moonlit | Theme::Witchcraft | Theme::Ember => colors.glyph,
        Theme::Aurora => colors.ink,
        _ => colors.accent,
    };
    page_icons::image(ui, Some(key), Icon::Glyph("circle"), size, tint)
}

pub(crate) fn bullet(ui: &Ui) -> Option<(f32, Image<'static>)> {
    let settings = appearance(ui);
    let marks = Marks::for_theme(settings.theme)?;
    let size = settings.scaled(14.);
    Some((
        size,
        image(ui, settings.theme, marks.bullet, size).alt_text("•"),
    ))
}

/// Paint into the spare part of the existing field. Editing, scrolling or
/// changing the theme should never reduce the width available to the title.
pub(crate) fn title(ui: &Ui, output: &TextEditOutput) {
    let theme = appearance(ui).theme;
    let Some(marks) = Marks::for_theme(theme) else {
        return;
    };
    if output.response.has_focus() || output.galley.text().trim().is_empty() {
        return;
    }
    let rect = Rect::from_min_size(output.galley_pos, output.galley.size());
    let size = (rect.height() * 0.75).min(34.);
    let center = pos2(rect.right() + size * 0.85, rect.center().y);
    let suffix = Rect::from_center_size(center, Vec2::splat(size));
    // The text clip ends at the last glyph, even when the field is wider.
    if output.response.response.rect.contains_rect(suffix) && ui.is_rect_visible(suffix) {
        image(ui, theme, marks.title, size).paint_at(ui, suffix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn suffix_fits_spare_space_without_resizing_the_field() {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let style: crate::theme::Appearance =
            serde_json::from_str(r#"{"theme":"Sakura"}"#).unwrap();
        style.apply(&ctx);
        for (text, expected) in [
            ("Party", true),
            ("", false),
            ("A very long page title that needs all the space", false),
        ] {
            let mut name = text.to_owned();
            let frame = ctx.run_ui(Default::default(), |ui| {
                let output = egui::TextEdit::singleline(&mut name)
                    .font(crate::theme::bold(28.))
                    .frame(egui::Frame::new())
                    .desired_width(240.)
                    .show(ui);
                let before = ui.min_rect();
                title(ui, &output);
                assert_eq!(ui.min_rect(), before);
            });
            let drawn = frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.brush.is_some()));
            frame.drop_without_applying_deltas();
            assert_eq!(drawn, expected, "{text}");
        }
    }

    #[test]
    fn only_illustrated_themes_use_bundled_marks() {
        for theme in Theme::ALL {
            let marks = Marks::for_theme(theme);
            assert_eq!(marks.is_some(), theme.illustrated());
            if let Some(marks) = marks {
                for key in [marks.title, marks.bullet] {
                    assert!(
                        crate::icon_catalog::INDEX.contains_key(key),
                        "{theme:?}: {key}"
                    );
                }
            }
        }
    }
}
