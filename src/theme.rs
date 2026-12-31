use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Frame, Stroke, TextStyle,
    epaint::text::VariationCoords,
};

mod appearance;
pub(crate) use appearance::{Appearance, appearance};

mod artwork;
pub(crate) mod marks;
mod motion;
#[cfg(not(windows))]
pub(crate) use motion::shutdown_renderer;
mod palette;
pub(crate) mod reorder;
use artwork::thumbnail;
pub(crate) use artwork::{Region, background, shade_rect, shade_rows};
pub(crate) use palette::{Palette, Theme};

// Colors are scoped to this rendering pass, not saved on the thread. This
// lets a nested chat draw in its own palette without changing the next pane,
// another workspace, or the global egui style used by subsequent frames.
thread_local! {
    static ACTIVE: std::cell::Cell<Palette> = const { std::cell::Cell::new(Palette::GRAPHITE) };
}

pub(crate) fn palette() -> Palette {
    ACTIVE.get()
}

pub(crate) fn light() -> bool {
    palette().paper.r() > 160
}

pub(crate) fn with_palette<R>(colors: Palette, draw: impl FnOnce() -> R) -> R {
    struct Restore(Palette);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.set(self.0);
        }
    }
    let _restore = Restore(ACTIVE.replace(colors));
    draw()
}

pub(crate) fn ai_surface<R>(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let theme = appearance(ui).theme;
    with_palette(theme.ai_palette(), || {
        let old = std::mem::replace(ui.visuals_mut(), visuals(theme.light()));
        let result = draw(ui);
        *ui.visuals_mut() = old;
        result
    })
}

pub(crate) fn android(ctx: &egui::Context) -> bool {
    ctx.os() == egui::os::OperatingSystem::Android
}

/// Use the usable area in logical points, after window insets and UI zoom.
/// A short landscape phone still needs the compact navigation bar.
pub(crate) fn phone(ctx: &egui::Context) -> bool {
    let area = ctx.content_rect();
    android(ctx) || area.width() < 600. || (area.width() < 880. && area.height() < 460.)
}

/// Use the same persistent device detection as egui's drag scrolling.
/// Releasing a finger must not shrink the hit targets under it.
pub(crate) fn touch(ctx: &egui::Context) -> bool {
    phone(ctx) || ctx.input(|i| i.has_touch_screen())
}

pub(crate) fn navigation_height(ctx: &egui::Context) -> f32 {
    if !phone(ctx) {
        0.
    } else if ctx.content_rect().height() < 460. {
        46.
    } else {
        60.
    }
}

/// Wrap a long heading on phones while keeping the single-line editor's
/// return key and paste behavior. Only its visual rows change.
pub(crate) fn title_edit(
    ui: &mut egui::Ui,
    title: &mut dyn egui::TextBuffer,
    salt: impl egui::AsIdSalt,
    font: FontId,
    hint: &str,
) -> egui::text_edit::TextEditOutput {
    let edit = egui::TextEdit::singleline(title)
        .id_salt(salt)
        .font(font.clone())
        .frame(Frame::new())
        .margin(egui::Margin::ZERO)
        .desired_width(ui.available_width())
        .hint_text(egui::RichText::new(hint).font(font.clone()));
    if !phone(ui.ctx()) {
        return edit.show(ui);
    }
    let mut wrap = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
        let mut job = egui::text::LayoutJob::simple(
            text.as_str().to_owned(),
            font.clone(),
            palette().ink,
            width,
        );
        job.keep_trailing_whitespace = true;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    edit.layouter(&mut wrap).show(ui)
}

#[derive(Clone, Copy)]
pub enum Icon {
    Glyph(&'static str),
    Star,
    StarOff,
    Template,
    Return,
    ChartNoAxesColumn,
    FileSymlink,
    EyeOff,
    Reset,
    Download,
    LayoutGrid,
    CopyPlus,
    Columns2,
    AppWindow,
    Layers,
    Gallery,
    Timeline,
    Chart,
    MessageSquare,
    SquareCode,
    ListCollapse,
    Bookmark,
    Check,
    Copy,
    CircleSlash,
    FolderOpen,
    FolderInput,
    ArchiveRestore,
    ArrowUp,
    ArrowDown,
    IndentIncrease,
    IndentDecrease,
    Eraser,
    ExternalLink,
    Image,
    FilePlus,
    Heading1,
    Heading2,
    Heading3,
    ListOrdered,
    Minus,
    Pilcrow,
    Quote,
    Bold,
    Italic,
    Strikethrough,
    Code,
    RefreshCw,
    Archive,
    Undo,
    Shapes,
    Table,
    Calendar,
    List,
    Search,
    Filter,
    ArrowUpDown,
    CircleDot,
    Coins,
    FunctionSquare,
    Hash,
    CheckSquare,
    Link,
    Type,
    Tags,
    Folder,
    Settings,
    Trash2,
    ChevronsLeft,
    PanelLeft,
    PanelRight,
    ArrowLeft,
    ArrowRight,
    Maximize2,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    Plus,
    Ellipsis,
    X,
    FileText,
    GripVertical,
    SlidersHorizontal,
    Columns3,
    Pencil,
}

impl Icon {
    fn asset(self) -> (&'static str, &'static [u8]) {
        macro_rules! png {
            ($name:literal) => {
                (
                    $name,
                    include_bytes!(concat!("../assets/lucide/", $name, ".png")),
                )
            };
        }
        match self {
            Self::Glyph(name) => crate::icon_catalog::glyph(name),
            Self::ChartNoAxesColumn => crate::icon_catalog::glyph("chart-no-axes-column"),
            Self::Star => crate::icon_catalog::glyph("star"),
            Self::StarOff => crate::icon_catalog::glyph("star-off"),
            Self::Template => crate::icon_catalog::glyph("layout-template"),
            Self::Return => crate::icon_catalog::glyph("corner-down-left"),
            Self::FileSymlink => crate::icon_catalog::glyph("file-symlink"),
            Self::EyeOff => crate::icon_catalog::glyph("eye-off"),
            Self::Reset => crate::icon_catalog::glyph("rotate-ccw"),
            Self::Download => crate::icon_catalog::glyph("cloud-download"),
            Self::LayoutGrid => crate::icon_catalog::glyph("layout-grid"),
            Self::CopyPlus => crate::icon_catalog::glyph("copy-plus"),
            Self::Columns2 => crate::icon_catalog::glyph("columns-2"),
            Self::AppWindow => crate::icon_catalog::glyph("app-window"),
            Self::Layers => crate::icon_catalog::glyph("layers"),
            Self::Gallery => crate::icon_catalog::glyph("gallery-vertical-end"),
            Self::Timeline => crate::icon_catalog::glyph("chart-gantt"),
            Self::Chart => crate::icon_catalog::glyph("chart-bar"),
            Self::MessageSquare => crate::icon_catalog::glyph("message-square"),
            Self::SquareCode => crate::icon_catalog::glyph("square-code"),
            Self::ListCollapse => crate::icon_catalog::glyph("list-collapse"),
            Self::Bookmark => crate::icon_catalog::glyph("bookmark"),
            Self::Check => png!("check"),
            Self::Copy => png!("copy"),
            Self::CircleSlash => png!("circle-slash"),
            Self::FolderOpen => png!("folder-open"),
            Self::FolderInput => png!("folder-input"),
            Self::ArchiveRestore => png!("archive-restore"),
            Self::ArrowUp => png!("arrow-up"),
            Self::ArrowDown => png!("arrow-down"),
            Self::IndentIncrease => png!("list-indent-increase"),
            Self::IndentDecrease => png!("list-indent-decrease"),
            Self::Eraser => png!("eraser"),
            Self::ExternalLink => png!("external-link"),
            Self::Image => png!("image"),
            Self::FilePlus => png!("file-plus"),
            Self::Heading1 => png!("heading-1"),
            Self::Heading2 => png!("heading-2"),
            Self::Heading3 => png!("heading-3"),
            Self::ListOrdered => png!("list-ordered"),
            Self::Minus => png!("minus"),
            Self::Pilcrow => png!("pilcrow"),
            Self::Quote => png!("quote"),
            Self::Bold => png!("bold"),
            Self::Italic => png!("italic"),
            Self::Strikethrough => png!("strikethrough"),
            Self::Code => png!("code"),
            Self::RefreshCw => png!("refresh-cw"),
            Self::Archive => png!("archive"),
            Self::Undo => png!("undo"),
            Self::Shapes => png!("shapes"),
            Self::Table => png!("table-2"),
            Self::Calendar => png!("calendar"),
            Self::List => png!("list"),
            Self::Search => png!("search"),
            Self::Filter => png!("funnel"),
            Self::ArrowUpDown => png!("arrow-up-down"),
            Self::CircleDot => png!("circle-dot"),
            Self::Coins => png!("coins"),
            Self::FunctionSquare => png!("square-function"),
            Self::Hash => png!("hash"),
            Self::CheckSquare => png!("square-check"),
            Self::Link => png!("link"),
            Self::Type => png!("type"),
            Self::Tags => png!("tags"),
            Self::Folder => png!("folder"),
            Self::Settings => png!("settings"),
            Self::Trash2 => png!("trash"),
            Self::ChevronsLeft => png!("chevrons-left"),
            Self::PanelLeft => png!("panel-left"),
            Self::PanelRight => png!("panel-right"),
            Self::ArrowLeft => png!("arrow-left"),
            Self::ArrowRight => png!("arrow-right"),
            Self::Maximize2 => png!("maximize-2"),
            Self::ChevronLeft => png!("chevron-left"),
            Self::ChevronRight => png!("chevron-right"),
            Self::ChevronDown => png!("chevron-down"),
            Self::Plus => png!("plus"),
            Self::Ellipsis => png!("ellipsis"),
            Self::X => png!("x"),
            Self::FileText => png!("file-text"),
            Self::GripVertical => png!("grip-vertical"),
            Self::SlidersHorizontal => png!("sliders-horizontal"),
            Self::Columns3 => png!("columns-3"),
            Self::Pencil => png!("pencil"),
        }
    }
}

pub fn icon(ui: &egui::Ui, icon: Icon, size: f32) -> egui::Image<'static> {
    let (name, bytes) = icon.asset();
    image(ui, name, bytes, size).tint(palette().ink)
}

#[cfg(not(target_os = "android"))]
pub use parchment_sync::paths::APP_ID;
pub const WINDOW_ICON: &[u8] = include_bytes!("../assets/icons/256x256/ing.ovenl.parchment.png");

// Use the same hicolor assets as the desktop entry. Cache each resolution
// separately so moving a window between monitors picks up the new scale.
fn logo_asset(pixels: f32) -> (&'static str, &'static [u8]) {
    macro_rules! logo {
        ($width:literal) => {
            (
                concat!("parchment-logo-", $width),
                include_bytes!(concat!(
                    "../assets/icons/",
                    $width,
                    "x",
                    $width,
                    "/ing.ovenl.parchment.png"
                )),
            )
        };
    }
    match pixels.ceil() as u32 {
        ..=24 => logo!(24),
        25..=32 => logo!(32),
        33..=48 => logo!(48),
        49..=64 => logo!(64),
        65..=128 => logo!(128),
        _ => ("parchment-logo-256", WINDOW_ICON),
    }
}

pub fn logo(ui: &egui::Ui, size: f32) -> egui::Image<'static> {
    let (name, bytes) = logo_asset(size * ui.ctx().pixels_per_point());
    image(ui, name, bytes, size)
}

fn image(ui: &egui::Ui, name: &'static str, bytes: &[u8], size: f32) -> egui::Image<'static> {
    let key = egui::Id::unique(("parchment-image", name));
    let texture = if let Some(texture) = ui.data(|data| data.get_temp::<egui::TextureHandle>(key)) {
        texture
    } else {
        let decoded = eframe::icon_data::from_png_bytes(bytes).expect("bundled image decodes");
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [decoded.width as usize, decoded.height as usize],
            &decoded.rgba,
        );
        let texture = ui
            .ctx()
            .load_texture(name, image, egui::TextureOptions::LINEAR);
        ui.data_mut(|data| data.insert_temp(key, texture.clone()));
        texture
    };
    egui::Image::from_texture(egui::load::SizedTexture::new(
        texture.id(),
        egui::Vec2::splat(size),
    ))
}

pub fn checkbox(ui: &mut egui::Ui, checked: &mut bool) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().icon_width = 17.0;
        ui.spacing_mut().icon_width_inner = 11.0;
        ui.spacing_mut().button_padding.x = 0.0;
        let style = ui.style_mut();
        let widgets = &mut style.visuals.widgets;
        widgets.inactive.bg_fill = if *checked {
            palette().checkbox
        } else {
            palette().paper
        };
        widgets.inactive.bg_stroke = Stroke::new(
            1.0,
            if *checked {
                palette().checkbox
            } else {
                palette().control_outline
            },
        );
        widgets.hovered.bg_fill = if *checked {
            palette().checkbox
        } else {
            palette().hover
        };
        widgets.hovered.bg_stroke = Stroke::new(1.0, palette().accent);
        widgets.active.bg_fill = widgets.hovered.bg_fill;
        widgets.active.bg_stroke = widgets.hovered.bg_stroke;
        if *checked {
            widgets.inactive.fg_stroke.color = palette().on_checkbox;
            widgets.hovered.fg_stroke.color = palette().on_checkbox;
            widgets.active.fg_stroke.color = palette().on_checkbox;
        }
        ui.add(egui::Checkbox::without_text(checked))
    })
    .inner
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Bold".into()))
}

/// A single line with the same font and baseline before and after typing.
pub fn search_field<'a>(query: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    search_field_size(query, hint, 14.5)
}

pub fn search_field_size<'a>(query: &'a mut String, hint: &str, size: f32) -> egui::TextEdit<'a> {
    use egui::AtomExt;

    let font = FontId::proportional(size);
    let hint_font = font.clone();
    let hint = hint.to_owned();
    // A RichText hint uses the font's natural height, while TextEdit rounds
    // the editable line to the font metrics. Use the same measured line box
    // to keep the glyphs and caret stationary on the first keypress.
    let placeholder = egui::AtomKind::closure(move |ui, args| {
        let color = ui.visuals().weak_text_color();
        let spacing = ui.spacing().extra_text_line_spacing;
        let galley = ui.fonts_mut(|fonts| {
            let height = fonts.row_height(&hint_font) + spacing;
            let mut job = egui::text::LayoutJob::simple_singleline(hint, hint_font, color);
            job.sections[0].format.line_height = Some(height);
            job.wrap = egui::text::TextWrapping::truncate_at_width(args.available_size.x);
            fonts.layout_job(job)
        });
        egui::IntoSizedResult {
            intrinsic_size: galley.intrinsic_size(),
            sized: egui::SizedAtomKind::Text(galley),
        }
    });
    egui::TextEdit::singleline(query)
        .desired_width(f32::INFINITY)
        .align(egui::Align2::LEFT_CENTER)
        .font(font)
        .hint_text(placeholder.atom_shrink(true).atom_grow(true))
}

pub fn sidebar_frame() -> Frame {
    Frame::new().inner_margin(egui::Margin::symmetric(12, 9))
}

fn bundled_fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    for (name, bytes) in [
        (
            "Ubuntu-Light",
            include_bytes!("../assets/fonts/Ubuntu-Light.ttf").as_slice(),
        ),
        (
            "Hack",
            include_bytes!("../assets/fonts/Hack-Regular.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    let ubuntu = vec!["Ubuntu-Light".to_owned()];
    fonts
        .families
        .insert(FontFamily::Proportional, ubuntu.clone());
    fonts.families.insert(
        FontFamily::Monospace,
        vec!["Hack".into(), "Ubuntu-Light".into()],
    );
    fonts
        .families
        .insert(FontFamily::Name("Ubuntu".into()), ubuntu);
    let regular = FontData::from_static(include_bytes!("../assets/fonts/InterVariable.ttf"));
    let italic = FontData::from_static(include_bytes!("../assets/fonts/InterVariable-Italic.ttf"));
    for (name, font, weight) in [
        ("Inter", regular.clone(), 400.0),
        ("Bold", regular, 680.0),
        ("Italic", italic.clone(), 400.0),
        ("Bold Italic", italic, 680.0),
    ] {
        let mut font = font;
        font.tweak.coords = VariationCoords::new([(b"wght", weight)]);
        fonts.font_data.insert(name.into(), Arc::new(font));
        if name == "Inter" {
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, name.into());
        } else {
            let mut fallbacks = fonts.families[&FontFamily::Proportional].clone();
            fallbacks.insert(0, name.into());
            fonts
                .families
                .insert(FontFamily::Name(name.into()), fallbacks);
        }
    }
    #[cfg(any(target_os = "linux", windows))]
    {
        let mut semibold =
            FontData::from_static(include_bytes!("../assets/fonts/InterVariable.ttf"));
        semibold.tweak.coords = VariationCoords::new([(b"wght", 600.0)]);
        ovenling_ui::register_section_font(&mut fonts, semibold);
    }
    fonts
}

pub fn configure(ctx: &egui::Context) {
    ctx.set_fonts(bundled_fonts());
    apply_theme(ctx, Theme::default());
}

fn visuals(day: bool) -> egui::Visuals {
    let mut visuals = if day {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    // egui discards the font atlas and all text layouts if rasterization
    // options change. Use the same edge coverage for both polarities.
    visuals.text_options.color_transfer_function =
        egui::epaint::FontColorTransferFunction::Gamma(0.75);
    visuals.override_text_color = Some(palette().ink);
    visuals.panel_fill = palette().paper;
    visuals.window_fill = palette().surface;
    visuals.faint_bg_color = palette().surface;
    visuals.extreme_bg_color = palette().sidebar;
    visuals.text_edit_bg_color = Some(palette().control);
    visuals.code_bg_color = palette().control;
    visuals.weak_text_color = Some(palette().muted);
    visuals.error_fg_color = palette().danger;
    visuals.warn_fg_color = palette().warning;
    visuals.text_cursor.stroke = Stroke::new(1.5, palette().accent);
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 1,
        color: Color32::from_black_alpha(96),
    };
    visuals.hyperlink_color = palette().accent;
    visuals.selection.bg_fill = palette().tint;
    visuals.selection.stroke = Stroke::new(1.0, palette().accent);
    visuals.window_stroke = Stroke::new(1.0, palette().line);
    visuals.widgets.noninteractive.fg_stroke.color = palette().ink;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette().line);
    // egui derives content padding from the state stroke before a button's
    // explicit stroke is applied. Reserve the same pixel even at rest.
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::TRANSPARENT);
    visuals.widgets.open.weak_bg_fill = palette().tint;
    visuals.widgets.open.bg_fill = palette().tint;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, palette().accent);
    visuals.widgets.inactive.weak_bg_fill = palette().control;
    visuals.widgets.inactive.bg_fill = palette().control;
    visuals.widgets.hovered.weak_bg_fill = palette().hover;
    visuals.widgets.hovered.bg_fill = palette().hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette().line);
    visuals.widgets.active.weak_bg_fill = palette().tint;
    visuals.widgets.active.bg_fill = palette().tint;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette().accent);
    let widgets = &mut visuals.widgets;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.corner_radius = egui::CornerRadius::same(5);
        state.fg_stroke.color = palette().ink;
    }
    visuals
}

pub(crate) fn apply_theme(ctx: &egui::Context, theme: Theme) {
    artwork::select(ctx, theme);
    let mode = if theme.light() {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    };
    let mut style = egui::Style {
        visuals: with_palette(theme.palette(), || visuals(theme.light())),
        ..Default::default()
    };
    style.spacing.item_spacing = egui::vec2(6.0, 5.0);
    style.spacing.button_padding = egui::vec2(7.0, 4.0);
    style.spacing.icon_width = 15.0;
    style.spacing.icon_width_inner = 9.0;
    style.spacing.interact_size.y = 23.0;
    style.text_styles.insert(TextStyle::Heading, bold(22.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(14.5));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(14.0));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(12.5));
    ctx.set_theme(mode);
    ctx.set_style_of(mode, style);
}

#[test]
fn switching_between_light_and_dark_keeps_the_font_atlas() {
    let ctx = egui::Context::default();
    configure(&ctx);
    for (i, theme) in [
        Theme::Graphite,
        Theme::Linen,
        Theme::Aurora,
        Theme::Porcelain,
    ]
    .into_iter()
    .enumerate()
    {
        apply_theme(&ctx, theme);
        let pass = ctx.run_ui(Default::default(), |ui| {
            assert_eq!(ui.visuals().dark_mode, !theme.light());
            ui.label("Aa 0123");
        });
        let full_upload = pass
            .textures_delta
            .set
            .get(&egui::TextureId::default())
            .is_some_and(|updates| updates.iter().any(|delta| delta.pos.is_none()));
        pass.drop_without_applying_deltas();
        assert_eq!(full_upload, i == 0, "{theme:?}");
    }
}

#[test]
fn writing_fonts_do_not_pull_in_an_icon_font() {
    let fonts = bundled_fonts();
    assert_eq!(
        fonts.families[&FontFamily::Proportional],
        ["Inter", "Ubuntu-Light"]
    );
    assert_eq!(
        fonts.families[&FontFamily::Monospace],
        ["Hack", "Ubuntu-Light"]
    );
    assert_eq!(
        fonts.families[&FontFamily::Name("Ubuntu".into())],
        ["Ubuntu-Light"]
    );
    assert!(
        fonts
            .families
            .values()
            .flatten()
            .all(|name| fonts.font_data.contains_key(name))
    );
    assert!(!fonts.font_data.contains_key("egui-icons"));
}

#[test]
fn desktop_and_ui_icons_share_the_app_id_and_match_display_scale() {
    let entry = include_str!("../packaging/desktop/ing.ovenl.parchment.desktop");
    for field in ["Icon", "StartupWMClass"] {
        let expected = format!("{field}={APP_ID}");
        assert!(entry.lines().any(|line| line == expected));
    }
    for (scale, width) in [(1.0, 32), (1.5, 48), (2.0, 64), (3.0, 128)] {
        let (_, bytes) = logo_asset(30.0 * scale);
        let icon = eframe::icon_data::from_png_bytes(bytes).unwrap();
        assert_eq!((icon.width, icon.height), (width, width));
    }
}
