//! Per-device interface colors. Explicit colors in the document are separate.
use eframe::egui::Color32;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Theme {
    Moonlit,
    Woodland,
    Sakura,
    DeepSea,
    Ember,
    Aurora,
    Witchcraft,
    Orbit,
    Matcha,
    Synthwave,
    Midway,
    Glowstone,
    #[default]
    Graphite,
    Oled,
    Indigo,
    Pine,
    Aubergine,
    Cinder,
    Rosewood,
    Slate,
    Porcelain,
    Linen,
    SeaGlass,
    Mist,
    Petal,
    Almond,
    Lilac,
    Sage,
    Riviera,
    Wildflower,
    CloudNine,
    KoiGarden,
    Snowbound,
    Lavender,
    Honeycomb,
    Lagoon,
    Saffron,
    AirMail,
    Maple,
    Patisserie,
}

impl Theme {
    pub(crate) const ALL: [Self; 40] = [
        Self::Graphite,
        Self::Oled,
        Self::Indigo,
        Self::Pine,
        Self::Aubergine,
        Self::Cinder,
        Self::Rosewood,
        Self::Slate,
        Self::Moonlit,
        Self::Woodland,
        Self::Sakura,
        Self::DeepSea,
        Self::Ember,
        Self::Aurora,
        Self::Witchcraft,
        Self::Orbit,
        Self::Matcha,
        Self::Synthwave,
        Self::Midway,
        Self::Glowstone,
        Self::Porcelain,
        Self::Linen,
        Self::SeaGlass,
        Self::Mist,
        Self::Petal,
        Self::Almond,
        Self::Lilac,
        Self::Sage,
        Self::Riviera,
        Self::Wildflower,
        Self::CloudNine,
        Self::KoiGarden,
        Self::Snowbound,
        Self::Lavender,
        Self::Honeycomb,
        Self::Lagoon,
        Self::Saffron,
        Self::AirMail,
        Self::Maple,
        Self::Patisserie,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Moonlit => "Moonlit",
            Self::Woodland => "Woodland",
            Self::Sakura => "Sakura",
            Self::DeepSea => "Deep Sea",
            Self::Ember => "Ember",
            Self::Aurora => "Aurora",
            Self::Witchcraft => "Witchcraft",
            Self::Orbit => "Orbit",
            Self::Matcha => "Matcha",
            Self::Synthwave => "Synthwave",
            Self::Midway => "Midway",
            Self::Glowstone => "Glowstone",
            Self::Graphite => "Graphite",
            Self::Oled => "OLED",
            Self::Indigo => "Indigo",
            Self::Pine => "Pine",
            Self::Aubergine => "Aubergine",
            Self::Cinder => "Cinder",
            Self::Rosewood => "Rosewood",
            Self::Slate => "Slate",
            Self::Porcelain => "Porcelain",
            Self::Linen => "Linen",
            Self::SeaGlass => "Sea Glass",
            Self::Mist => "Mist",
            Self::Petal => "Petal",
            Self::Almond => "Almond",
            Self::Lilac => "Lilac",
            Self::Sage => "Sage",
            Self::Riviera => "Riviera",
            Self::Wildflower => "Wildflower",
            Self::CloudNine => "Cloud Nine",
            Self::KoiGarden => "Koi Garden",
            Self::Snowbound => "Snowbound",
            Self::Lavender => "Lavender",
            Self::Honeycomb => "Honeycomb",
            Self::Lagoon => "Lagoon",
            Self::Saffron => "Saffron",
            Self::AirMail => "Air Mail",
            Self::Maple => "Maple",
            Self::Patisserie => "Patisserie",
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        match self {
            Self::Moonlit => "moonlit",
            Self::Woodland => "woodland",
            Self::Sakura => "sakura",
            Self::DeepSea => "deep-sea",
            Self::Ember => "ember",
            Self::Aurora => "aurora",
            Self::Witchcraft => "witchcraft",
            Self::Orbit => "orbit",
            Self::Matcha => "matcha",
            Self::Synthwave => "synthwave",
            Self::Midway => "midway",
            Self::Glowstone => "glowstone",
            Self::Graphite => "graphite",
            Self::Oled => "oled",
            Self::Indigo => "indigo",
            Self::Pine => "pine",
            Self::Aubergine => "aubergine",
            Self::Cinder => "cinder",
            Self::Rosewood => "rosewood",
            Self::Slate => "slate",
            Self::Porcelain => "porcelain",
            Self::Linen => "linen",
            Self::SeaGlass => "sea-glass",
            Self::Mist => "mist",
            Self::Petal => "petal",
            Self::Almond => "almond",
            Self::Lilac => "lilac",
            Self::Sage => "sage",
            Self::Riviera => "riviera",
            Self::Wildflower => "wildflower",
            Self::CloudNine => "cloud-nine",
            Self::KoiGarden => "koi-garden",
            Self::Snowbound => "snowbound",
            Self::Lavender => "lavender",
            Self::Honeycomb => "honeycomb",
            Self::Lagoon => "lagoon",
            Self::Saffron => "saffron",
            Self::AirMail => "air-mail",
            Self::Maple => "maple",
            Self::Patisserie => "patisserie",
        }
    }

    pub(crate) fn illustrated(self) -> bool {
        !matches!(
            self,
            Self::Graphite
                | Self::Oled
                | Self::Indigo
                | Self::Pine
                | Self::Aubergine
                | Self::Cinder
                | Self::Rosewood
                | Self::Slate
                | Self::Porcelain
                | Self::Linen
                | Self::SeaGlass
                | Self::Mist
                | Self::Petal
                | Self::Almond
                | Self::Lilac
                | Self::Sage
        )
    }

    pub(crate) fn light(self) -> bool {
        matches!(
            self,
            Self::Porcelain
                | Self::Linen
                | Self::SeaGlass
                | Self::Mist
                | Self::Petal
                | Self::Almond
                | Self::Lilac
                | Self::Sage
                | Self::Riviera
                | Self::Wildflower
                | Self::CloudNine
                | Self::KoiGarden
                | Self::Snowbound
                | Self::Lavender
                | Self::Honeycomb
                | Self::Lagoon
                | Self::Saffron
                | Self::AirMail
                | Self::Maple
                | Self::Patisserie
        )
    }

    pub(crate) fn palette(self) -> Palette {
        let mut colors = match self {
            // Paper, sidebar, text, accent, action.
            Self::Moonlit => dark(0x0e132d, 0x131a42, 0xfff1db, 0xb1b8ff, 0xffca63),
            Self::Woodland => dark(0x0d1b18, 0x10271f, 0xfff3d6, 0xc7e795, 0xc2db67),
            Self::Sakura => dark(0x21101d, 0x3a132a, 0xffebd7, 0xff99bd, 0xff81ad),
            Self::DeepSea => dark(0x031d23, 0x04252c, 0xfff1de, 0x74eade, 0x59e4cf),
            Self::Ember => dark(0x241915, 0x301a11, 0xffedcf, 0xffb575, 0xff914f),
            Self::Aurora => dark(0x07191f, 0x08232d, 0xf1f7ff, 0xc8baff, 0x88ebba),
            Self::Witchcraft => dark(0x190e24, 0x290d31, 0xffead5, 0xd1aeff, 0xffc261),
            Self::Orbit => dark(0x060e1c, 0x051423, 0xecf5ff, 0x78ccff, 0x65baff),
            Self::Matcha => dark(0x1b1e11, 0x292d14, 0xffefc8, 0xdaea87, 0xc9df60),
            Self::Synthwave => dark(0x120d25, 0x1e0b39, 0xffe6f4, 0x67e8ff, 0xff79bd),
            Self::Midway => dark(0x220d1b, 0x360f24, 0xfff2d8, 0xffdc85, 0xffc451),
            Self::Glowstone => dark(0x042435, 0x053343, 0xe0fff8, 0x7bf8c4, 0x40eab9),
            Self::Graphite => Palette::GRAPHITE,
            Self::Oled => dark(0x000000, 0x000000, 0xffffff, 0xc3ff54, 0xc3ff54),
            Self::Indigo => dark(0x141d42, 0x0c1330, 0xeef1ff, 0xb6c2ff, 0x90a5ff),
            Self::Pine => dark(0x102b24, 0x092019, 0xe8f8ed, 0x91ebbd, 0x62d8a0),
            Self::Aubergine => dark(0x2d1e38, 0x201528, 0xf9eeff, 0xe2b9ff, 0xcf93fc),
            Self::Cinder => dark(0x28241f, 0x1b1815, 0xfff1db, 0xffcb82, 0xffb343),
            Self::Rosewood => dark(0x371b26, 0x27131c, 0xffeff1, 0xffafbd, 0xff89a5),
            Self::Slate => dark(0x25323e, 0x19242f, 0xecf6ff, 0xa9deed, 0x7ad2e9),
            // Daytime themes use dark action colors on pale paper.
            Self::Porcelain => light(0xffffff, 0xeff3fa, 0x18263d, 0x214eaf),
            Self::Linen => light(0xfff9ec, 0xf4e9d4, 0x382a22, 0x953b1f),
            Self::SeaGlass => light(0xf5fbf8, 0xe1f1ea, 0x133a35, 0x03685b),
            Self::Mist => light(0xedf7ff, 0xd5e9f7, 0x142d40, 0x005a8a),
            Self::Petal => light(0xfff0f4, 0xfadbe4, 0x401d2a, 0x9a2454),
            Self::Almond => light(0xf9efdf, 0xeddbc0, 0x362516, 0x80410e),
            Self::Lilac => light(0xf3efff, 0xe2dbf7, 0x281f43, 0x5132a0),
            Self::Sage => light(0xf2f5e6, 0xe0e8cd, 0x232f18, 0x445e16),
            Self::Riviera => light(0xfcfdff, 0xf2f8fe, 0x0c1c46, 0x143eba),
            Self::Wildflower => light(0xfffbed, 0xfff6d7, 0x2c3214, 0xae331c),
            Self::CloudNine => light(0xfffafc, 0xf9efff, 0x361435, 0x6931b9),
            Self::KoiGarden => light(0xf4fff8, 0xddf3e6, 0x112e29, 0xa6341b),
            Self::Snowbound => light(0xf7fcff, 0xe3f1fd, 0x122a43, 0xac2035),
            Self::Lavender => light(0xfcf9ff, 0xeee7fc, 0x291f42, 0x613699),
            Self::Honeycomb => light(0xfffbea, 0xffefbf, 0x362707, 0x845000),
            Self::Lagoon => light(0xf1ffff, 0xd7f6f8, 0x062c3b, 0x006375),
            Self::Saffron => light(0xfff7f0, 0xffe7d2, 0x3c201c, 0xa23614),
            Self::AirMail => light(0xf4faff, 0xdceefc, 0x102b47, 0xa63024),
            Self::Maple => light(0xfffaee, 0xffe5c6, 0x371e16, 0xa52410),
            Self::Patisserie => light(0xfff7f8, 0xffdfeb, 0x3b1728, 0xa32355),
        };
        // On illustrated themes the navigation echoes the highlight in the
        // scene. Keep action, navigation and checkbox tints independent.
        colors.glyph = match self {
            Self::Moonlit | Self::Sakura | Self::Ember | Self::Witchcraft => rgb(0xffca63),
            Self::Woodland | Self::Matcha => rgb(0xffdf86),
            Self::Aurora | Self::Oled => colors.ink,
            Self::Midway => rgb(0xffabc0),
            Self::Glowstone => rgb(0x95eaff),
            Self::Riviera => rgb(0x905807),
            Self::Wildflower => rgb(0x465922),
            Self::KoiGarden => rgb(0x15624c),
            Self::Snowbound => rgb(0x245588),
            Self::Lavender => rgb(0x844e05),
            Self::Honeycomb => rgb(0x4b5d20),
            Self::Lagoon => rgb(0xa13531),
            Self::Saffron => rgb(0x834d0b),
            Self::AirMail => rgb(0x24548a),
            Self::Maple => rgb(0x864006),
            Self::Patisserie => rgb(0x883843),
            _ => colors.glyph,
        };
        colors.checkbox = match self {
            Self::Moonlit => rgb(0x9995ff),
            Self::Witchcraft => rgb(0xbb8cff),
            _ => colors.checkbox,
        };
        colors
    }

    /// A complementary scene follows the user between the AI page, dock and pop-out.
    pub(crate) fn ai_palette(self) -> Palette {
        match self {
            Self::Moonlit => dark(0x22170e, 0x302014, 0xfff2dd, 0xffc782, 0xffad64),
            Self::Woodland => dark(0x0b1930, 0x102340, 0xf2f6ff, 0x9fc7ff, 0x81b5ff),
            Self::Sakura => dark(0x141426, 0x1b1a35, 0xf9f4ff, 0xc6adff, 0xd39eff),
            Self::DeepSea => dark(0x1a0f2e, 0x22173e, 0xf3edff, 0xd3a8ff, 0xb99cff),
            Self::Ember => dark(0x0e1a2b, 0x15263b, 0xf1f9ff, 0xa5daff, 0x87d3f2),
            Self::Aurora => dark(0x251b11, 0x332213, 0xfff1d0, 0xffd184, 0xf7bd5a),
            Self::Witchcraft => dark(0x091f1d, 0x102c27, 0xeaffed, 0x91e4bb, 0x75e6af),
            Self::Orbit => dark(0x26110f, 0x361915, 0xffeddd, 0xffad85, 0xff9769),
            Self::Matcha => dark(0x1f1728, 0x2d2035, 0xffefff, 0xe2b6ff, 0xccabf6),
            Self::Synthwave => dark(0x021d2b, 0x062638, 0xe3f9ff, 0x71eeff, 0x45e4f8),
            Self::Midway => dark(0x062834, 0x073744, 0xe9fffb, 0x74efdf, 0x54e1d3),
            Self::Glowstone => dark(0x241039, 0x32164a, 0xfaf1ff, 0xe3bbff, 0xcc94ff),
            Self::Graphite => dark(0x201d2f, 0x1b1828, 0xf3f0ff, 0xc1b0ff, 0xb39afb),
            Self::Oled => dark(0x020d0b, 0x000000, 0xeefffc, 0x5bffd5, 0x5bffd5),
            Self::Indigo => dark(0x302118, 0x22170f, 0xfff1e2, 0xffbb8a, 0xffa56a),
            Self::Pine => dark(0x2a1f39, 0x1e162b, 0xf9f0ff, 0xd9bfff, 0xc7a0fc),
            Self::Aubergine => dark(0x102f32, 0x092326, 0xe6fffa, 0x93eee0, 0x62daca),
            Self::Cinder => dark(0x152b3e, 0x0e1e30, 0xe9f6ff, 0xa2d7ff, 0x7abffc),
            Self::Rosewood => dark(0x1e3219, 0x182010, 0xf4f9de, 0xcdec94, 0xb2da79),
            Self::Slate => dark(0x402833, 0x2c1b26, 0xffedf6, 0xffbddc, 0xf79fc9),
            Self::Porcelain => light(0xe9e3ff, 0xdad1fb, 0x262248, 0x5134a9),
            Self::Linen => light(0xd7f1ee, 0xc3e7e2, 0x133430, 0x09594e),
            Self::SeaGlass => light(0xffe1d7, 0xfccebf, 0x421c1b, 0x912d24),
            Self::Mist => light(0xffe7d3, 0xfbd4b5, 0x3f2019, 0x8d3417),
            Self::Petal => light(0xdaedff, 0xc4def8, 0x152848, 0x234e94),
            Self::Almond => light(0xd9efe5, 0xbde1d4, 0x103229, 0x075746),
            Self::Lilac => light(0xffefc4, 0xf8dfa3, 0x382715, 0x734500),
            Self::Sage => light(0xf6d9ed, 0xecc9df, 0x3a1b36, 0x7d285b),
            Self::Riviera => light(0xffdfcf, 0xffcbad, 0x441e22, 0x912d19),
            Self::Wildflower => light(0xe1dfff, 0xcec8fa, 0x241d48, 0x483094),
            Self::CloudNine => light(0xd0f3f0, 0xb2e6e2, 0x0b323a, 0x005761),
            Self::KoiGarden => light(0xffe2cd, 0xffceb6, 0x431e20, 0x942848),
            Self::Snowbound => light(0xffedc6, 0xffdd9d, 0x392408, 0x814100),
            Self::Lavender => light(0xe7f3ce, 0xd1e6b0, 0x243218, 0x405d17),
            Self::Honeycomb => light(0xddeaff, 0xc6dcff, 0x182548, 0x214b98),
            Self::Lagoon => light(0xffe0d6, 0xffcabc, 0x431c2a, 0x962737),
            Self::Saffron => light(0xd4f4e9, 0xb2e9dc, 0x0a342f, 0x005b50),
            Self::AirMail => light(0xffedbe, 0xfbdc99, 0x352213, 0x794000),
            Self::Maple => light(0xd5f2dc, 0xb7e2c8, 0x123127, 0x075639),
            Self::Patisserie => light(0xd8ebff, 0xbcd9fb, 0x162b49, 0x214885),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Palette {
    pub(crate) sidebar: Color32,
    pub(crate) paper: Color32,
    pub(crate) inspector: Color32,
    pub(crate) surface: Color32,
    pub(crate) control: Color32,
    pub(crate) hover: Color32,
    pub(crate) line: Color32,
    pub(crate) control_outline: Color32,
    pub(crate) ink: Color32,
    pub(crate) nav_text: Color32,
    pub(crate) glyph: Color32,
    pub(crate) muted: Color32,
    pub(crate) accent: Color32,
    pub(crate) primary: Color32,
    pub(crate) checkbox: Color32,
    pub(crate) on_checkbox: Color32,
    pub(crate) tint: Color32,
    pub(crate) nav_selection: Color32,
    pub(crate) danger: Color32,
    pub(crate) on_primary: Color32,
    pub(crate) success: Color32,
    pub(crate) warning: Color32,
}

const fn rgb(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

impl Palette {
    /// The original Parchment palette, also used before settings are loaded.
    pub(crate) const GRAPHITE: Self = Self {
        sidebar: rgb(0x121419),
        paper: rgb(0x181a1f),
        inspector: rgb(0x1c1e24),
        surface: rgb(0x22252b),
        control: rgb(0x2a2e36),
        hover: rgb(0x313640),
        line: rgb(0x343943),
        control_outline: rgb(0x687285),
        ink: rgb(0xedf0f6),
        nav_text: rgb(0xd2d8e4),
        glyph: rgb(0xd2d8e4),
        muted: rgb(0xacb5c6),
        accent: rgb(0x89afff),
        primary: rgb(0x3663d5),
        checkbox: rgb(0x3663d5),
        on_checkbox: Color32::WHITE,
        tint: rgb(0x23324e),
        nav_selection: rgb(0x263755),
        danger: rgb(0xff8e96),
        on_primary: Color32::WHITE,
        success: rgb(0x6fd7a9),
        warning: rgb(0xf9c065),
    };
}

// Derive the smaller surface steps from the same ink and paper used in the
// gallery. Keep the foreground on a filled control independent of body text.
fn dark(paper: u32, sidebar: u32, ink: u32, accent: u32, primary: u32) -> Palette {
    let (paper, sidebar, ink, accent) = (rgb(paper), rgb(sidebar), rgb(ink), rgb(accent));
    let step = |t| paper.lerp_to_gamma(ink, t);
    Palette {
        paper,
        sidebar,
        ink,
        accent,
        glyph: accent,
        primary: rgb(primary),
        on_primary: rgb(0x10111c),
        checkbox: rgb(primary),
        on_checkbox: rgb(0x10111c),
        inspector: step(0.035),
        surface: step(0.065),
        control: step(0.105),
        hover: step(0.145),
        line: step(0.18),
        control_outline: step(0.48),
        nav_text: step(0.91),
        muted: step(0.72),
        tint: paper.lerp_to_gamma(accent, 0.21),
        nav_selection: sidebar.lerp_to_gamma(accent, 0.26),
        danger: rgb(0xff9fa6),
        success: rgb(0x80e6b5),
        warning: rgb(0xffcb82),
    }
}

fn light(paper: u32, sidebar: u32, ink: u32, accent: u32) -> Palette {
    let (paper, sidebar, ink, accent) = (rgb(paper), rgb(sidebar), rgb(ink), rgb(accent));
    let step = |t| paper.lerp_to_gamma(ink, t);
    Palette {
        paper,
        sidebar,
        ink,
        accent,
        glyph: accent,
        primary: accent,
        on_primary: Color32::WHITE,
        checkbox: accent,
        on_checkbox: Color32::WHITE,
        inspector: paper.lerp_to_gamma(sidebar, 0.70),
        surface: paper.lerp_to_gamma(Color32::WHITE, 0.62),
        control: step(0.065),
        hover: step(0.11),
        line: step(0.17),
        control_outline: step(0.55),
        nav_text: step(0.91),
        muted: step(0.73),
        tint: paper.lerp_to_gamma(accent, 0.12),
        nav_selection: sidebar.lerp_to_gamma(accent, 0.14),
        danger: rgb(0xae2036),
        success: rgb(0x006145),
        warning: rgb(0x854900),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |color: Color32| {
            let [r, g, b, _] = eframe::egui::Rgba::from(color).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn plain_themes_offer_eight_distinct_papers_in_each_group() {
        for light in [false, true] {
            let papers: std::collections::HashSet<_> = Theme::ALL
                .iter()
                .filter(|theme| theme.light() == light && !theme.illustrated())
                .map(|theme| theme.palette().paper)
                .collect();
            assert_eq!(papers.len(), 8);
        }
    }

    #[test]
    fn all_themes_have_distinct_chat_and_readable_ui_colors() {
        let mut ids = std::collections::HashSet::new();
        for theme in Theme::ALL {
            assert!(ids.insert(theme.slug()));
            assert_ne!(theme.palette().paper, theme.ai_palette().paper);
            assert_ne!(theme.palette().accent, theme.ai_palette().accent);
            if theme.light() {
                // Chat remains recognizable with a long conversation that
                // obscures the illustration, or on a plain theme.
                let page = theme.palette().paper.to_array();
                let chat = theme.ai_palette().paper.to_array();
                assert!(
                    page.into_iter().zip(chat).any(|(p, c)| p.abs_diff(c) >= 24),
                    "{theme:?} chat paper blends into the page"
                );
            }
            for p in [theme.palette(), theme.ai_palette()] {
                assert_eq!(
                    p.paper.intensity() > p.ink.intensity(),
                    theme.light(),
                    "{theme:?}"
                );
                for (fg, bg) in [
                    (p.ink, p.paper),
                    (p.nav_text, p.sidebar),
                    (p.glyph, p.sidebar),
                    (p.ink, p.nav_selection),
                    (p.muted, p.surface),
                    (p.muted, p.control),
                    (p.accent, p.paper),
                    (p.accent, p.tint),
                    (p.on_primary, p.primary),
                    (p.on_checkbox, p.checkbox),
                    (p.danger, p.surface),
                    (p.warning, p.surface),
                    (p.success, p.surface),
                ] {
                    assert!(contrast(fg, bg) >= 4.5, "{theme:?} {fg:?} on {bg:?}");
                }
            }
        }
    }
}
