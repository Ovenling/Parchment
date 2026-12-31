//! Local display preferences. Changing a theme, font or display scale leaves
//! the workspace and undo stack alone.
use super::*;
use crate::{dialog, menu};
use egui::{Align, Align2, Layout, Rect, RichText, Sense, StrokeKind, Ui, vec2};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Typeface {
    #[default]
    Inter,
    Ubuntu,
    Mono,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Leading {
    Tight,
    #[default]
    Normal,
    Relaxed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Width {
    Narrow,
    #[default]
    Normal,
    Wide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum AnimationLevel {
    #[default]
    Off,
    Subtle,
    Lively,
}

const MIN_ZOOM: u8 = 80;
const MAX_ZOOM: u8 = 160;
const MIN_SIZE: u8 = 13;
const MAX_SIZE: u8 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Appearance {
    pub(crate) theme: Theme,
    pub(crate) animations: AnimationLevel,
    typeface: Typeface,
    leading: Leading,
    width: Width,
    #[serde(deserialize_with = "read_zoom")]
    zoom: u8,
    #[serde(deserialize_with = "read_size")]
    size: u8,
}

fn read_zoom<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    Ok(u8::deserialize(d)?.clamp(MIN_ZOOM, MAX_ZOOM))
}

fn read_size<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    Ok(u8::deserialize(d)?.clamp(MIN_SIZE, MAX_SIZE))
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            animations: AnimationLevel::Off,
            typeface: Typeface::default(),
            leading: Leading::default(),
            width: Width::default(),
            zoom: 100,
            size: 16,
        }
    }
}

pub(crate) fn appearance(ui: &Ui) -> Appearance {
    ui.data(|data| data.get_temp(egui::Id::unique("appearance")))
        .unwrap_or_default()
}

impl Appearance {
    pub(crate) fn apply(self, ctx: &egui::Context) {
        // The notebook handles the user's zoom bindings and saves the result.
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        ctx.set_zoom_factor(self.zoom_factor());
        ctx.data_mut(|data| data.insert_temp(egui::Id::unique("appearance"), self));
        super::apply_theme(ctx, self.theme);
        ctx.request_repaint();
    }

    pub(crate) fn zoom_factor(self) -> f32 {
        f32::from(self.zoom) / 100.
    }
    pub(crate) fn zoom_in(&mut self) {
        self.zoom = (self.zoom + 10).min(MAX_ZOOM);
    }

    pub(crate) fn zoom_out(&mut self) {
        self.zoom = (self.zoom - 10).max(MIN_ZOOM);
    }

    pub(crate) fn reset_zoom(&mut self) {
        self.zoom = 100;
    }

    pub(crate) fn canvas(self, inspector: bool) -> Color32 {
        let colors = self.theme.palette();
        if inspector {
            colors.inspector
        } else {
            colors.paper
        }
    }

    pub(crate) fn writing_width(self) -> f32 {
        match self.width {
            Width::Narrow => 580.0,
            Width::Normal => 780.0,
            Width::Wide => 1000.0,
        }
    }

    pub(crate) fn scaled(self, original: f32) -> f32 {
        original * f32::from(self.size) / 16.0
    }

    pub(crate) fn line_height(self, size: f32, heading: bool) -> f32 {
        size * match (self.leading, heading) {
            (Leading::Tight, false) => 1.27,
            (Leading::Tight, true) => 1.22,
            (Leading::Normal, false) => 1.44,
            (Leading::Normal, true) => 1.27,
            (Leading::Relaxed, false) => 1.72,
            (Leading::Relaxed, true) => 1.45,
        }
    }

    // Ubuntu Light and Hack ship with a single weight. Keep the bundled
    // Inter emphasis faces for bold text and use synthetic italics otherwise.
    pub(crate) fn body_family(self) -> FontFamily {
        match self.typeface {
            Typeface::Inter => FontFamily::Proportional,
            Typeface::Ubuntu => FontFamily::Name("Ubuntu".into()),
            Typeface::Mono => FontFamily::Monospace,
        }
    }

    pub(crate) fn controls(&mut self, ui: &mut Ui) {
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            self.theme_gallery(ui);
            ui.add_space(10.);
        }
        dialog::section(ui, "Writing");
        self.preview(ui);
        ui.add_space(5.);
        choices(
            ui,
            "Writing width",
            &mut self.width,
            &[
                (Width::Narrow, "Narrow"),
                (Width::Normal, "Standard"),
                (Width::Wide, "Wide"),
            ],
        );
        choices(
            ui,
            "Body font",
            &mut self.typeface,
            &[
                (Typeface::Inter, "Inter"),
                (Typeface::Ubuntu, "Ubuntu Light"),
                (Typeface::Mono, "Hack Mono"),
            ],
        );
        #[cfg(any(target_os = "linux", windows))]
        if ovenling_ui::reset_row(
            ui,
            self.size != Self::default().size,
            &format!("{} pt", Self::default().size),
            |ui| {
                field(ui, "Text size", |ui| {
                    ovenling_ui::number(
                        ui,
                        ui.available_width().min(150.),
                        "Text size",
                        &mut self.size,
                        MIN_SIZE..=MAX_SIZE,
                        1.,
                        " pt",
                    );
                })
            },
        )
        .1
        .clicked()
        {
            self.size = Self::default().size;
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        field(ui, "Text size", |ui| {
            let display = format!("{} pt", self.size);
            let direction = stepper(
                ui,
                &display,
                "Smaller text",
                "Larger text",
                self.size > MIN_SIZE,
                self.size < MAX_SIZE,
            );
            self.size = self
                .size
                .saturating_add_signed(direction)
                .clamp(MIN_SIZE, MAX_SIZE);
        });
        choices(
            ui,
            "Line spacing",
            &mut self.leading,
            &[
                (Leading::Tight, "Tight"),
                (Leading::Normal, "Standard"),
                (Leading::Relaxed, "Relaxed"),
            ],
        );
        ui.separator();
        #[cfg(any(target_os = "linux", windows))]
        if ovenling_ui::reset_row(
            ui,
            self.zoom != Self::default().zoom,
            &format!("{}%", Self::default().zoom),
            |ui| {
                field(ui, "Interface scale", |ui| {
                    ovenling_ui::number(
                        ui,
                        ui.available_width().min(150.),
                        "Interface scale",
                        &mut self.zoom,
                        MIN_ZOOM..=MAX_ZOOM,
                        10.,
                        "%",
                    );
                })
            },
        )
        .1
        .clicked()
        {
            self.zoom = Self::default().zoom;
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        field(ui, "Interface scale", |ui| {
            let direction = stepper(
                ui,
                &format!("{}%", self.zoom),
                "Zoom out",
                "Zoom in",
                self.zoom > MIN_ZOOM,
                self.zoom < MAX_ZOOM,
            );
            match direction {
                -1 => self.zoom_out(),
                1 => self.zoom_in(),
                _ => {}
            }
        });
        ui.add_space(3.);
        #[cfg(any(target_os = "linux", windows))]
        self.reset_button(ui, "Reset appearance", self.appearance_defaults());
        #[cfg(not(any(target_os = "linux", windows)))]
        self.reset_button(ui, "Reset appearance", Self::default());
    }

    #[cfg(any(target_os = "linux", windows))]
    fn appearance_defaults(self) -> Self {
        Self {
            theme: self.theme,
            animations: self.animations,
            ..Self::default()
        }
    }

    #[cfg(any(target_os = "linux", windows))]
    fn theme_defaults(self) -> Self {
        Self {
            theme: Theme::default(),
            animations: AnimationLevel::Off,
            ..self
        }
    }

    fn reset_button(&mut self, ui: &mut Ui, label: &str, reset_to: Self) {
        let reset = egui::Button::new((
            icon(ui, Icon::Reset, 15.).tint(palette().muted),
            RichText::new(label).size(13.5),
        ))
        .frame_when_inactive(false)
        .gap(6.);
        if ui.add_enabled(*self != reset_to, reset).clicked() {
            *self = reset_to;
        }
    }

    fn preview(self, ui: &mut Ui) {
        // Keep the sample short so the largest text still shows two lines.
        let inset = ((ui.available_width() - 230.).clamp(0., 100.) * (1000. - self.writing_width())
            / 1000.) as i8;
        Frame::new()
            .fill(self.canvas(false))
            .stroke(Stroke::new(1., self.theme.palette().line))
            .inner_margin(egui::Margin::symmetric(14 + inset, 11))
            .corner_radius(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 3.;
                ui.label(
                    RichText::new("Morning notes")
                        .font(bold(self.scaled(19.)))
                        .color(self.theme.palette().ink),
                );
                let size = f32::from(self.size);
                ui.label(
                    RichText::new("Plant the basil.\nWater the mint.")
                        .font(FontId::new(size, self.body_family()))
                        .line_height(Some(self.line_height(size, false)))
                        .color(self.theme.palette().nav_text),
                );
            });
    }

    pub(crate) fn theme_gallery(&mut self, ui: &mut Ui) {
        // This is one device preference. Changing themes never turns it on.
        let caption = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            dialog::section(ui, "Ambient animations");
            ui.label(
                RichText::new("Illustrated themes only")
                    .size(13.)
                    .color(palette().muted),
            );
        };
        let levels = [
            (AnimationLevel::Off, "Off", None),
            (AnimationLevel::Subtle, "Subtle", None),
            (AnimationLevel::Lively, "Lively", None),
        ];
        if ui.available_width() >= 430. {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(210.);
                    caption(ui);
                });
                dialog::segmented(ui, &mut self.animations, &levels);
            });
        } else {
            ui.vertical(caption);
            dialog::segmented(ui, &mut self.animations, &levels);
        }
        let (dark, light) = Theme::ALL.split_at(Theme::ALL.partition_point(|t| !t.light()));
        let gap = 8.;
        let columns = (((ui.available_width() + gap) / (98. + gap)) as usize).clamp(1, 4);
        let width = ((ui.available_width() + gap) / columns as f32 - gap).floor();
        let mut candidate = None;
        for (label, themes) in [("Dark themes", dark), ("Light themes", light)] {
            ui.add_space(8.);
            dialog::section(ui, label);
            for row in themes.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &theme in row {
                        let active = self.theme == theme;
                        let tile = theme_tile(ui, theme, active, width);
                        if active {
                            continue;
                        }
                        let clicked = tile.clicked();
                        if theme.illustrated() && (clicked || preview_intent(&tile)) {
                            candidate = Some(theme);
                        }
                        if clicked {
                            self.theme = theme;
                            // The workspace behind this dialog was drawn
                            // before the click, with the old palette.
                            ui.ctx().request_discard("Apply the selected theme");
                        }
                    }
                });
            }
        }
        artwork::gallery(ui.ctx(), candidate);
        #[cfg(any(target_os = "linux", windows))]
        self.reset_button(ui, "Reset theme", self.theme_defaults());
    }
}

// Start on touch-down or a brief mouse pause. Moving across a row should
// not decode every tile, and a cancelled press never changes the theme.
fn preview_intent(tile: &egui::Response) -> bool {
    if tile.is_pointer_button_down_on() {
        return true;
    }
    if !tile.hovered() {
        return false;
    }
    let delay = tile.ctx.input(|i| {
        if i.has_touch_screen() || i.smooth_scroll_delta != egui::Vec2::ZERO {
            return None;
        }
        Some(0.045 - i.pointer.time_since_last_movement())
    });
    let Some(delay) = delay else { return false };
    if delay > 0. {
        tile.ctx
            .request_repaint_after(std::time::Duration::from_secs_f32(delay));
        return false;
    }
    true
}

fn theme_tile(ui: &mut Ui, theme: Theme, active: bool, width: f32) -> egui::Response {
    let height = (width * 0.5).clamp(48., 74.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height + 24.), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::RadioButton,
            ui.is_enabled(),
            active,
            theme.name(),
        )
    });
    #[cfg(any(target_os = "linux", windows))]
    ovenling_ui::focus_ring(ui, &response);
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let image = Rect::from_min_size(rect.min, vec2(width, height)).shrink(2.);
        let p = ui.painter();
        let colors = palette();
        if theme.illustrated() {
            super::thumbnail(ui, theme, image);
        } else {
            // A miniature page shows all three surface and accent choices.
            let sample = theme.palette();
            p.rect_filled(image, 6, sample.paper);
            let side = Rect::from_min_size(image.min, vec2(image.width() * 0.30, image.height()));
            p.rect_filled(
                side,
                egui::CornerRadius {
                    nw: 6,
                    sw: 6,
                    ..Default::default()
                },
                sample.sidebar,
            );
            p.rect_filled(
                Rect::from_min_size(side.min + vec2(4., 9.), vec2(side.width() - 8., 6.)),
                2,
                sample.nav_selection,
            );
            let start = side.right_top() + vec2(7., 10.);
            for (y, fraction, color) in [
                (0., 0.28, sample.ink),
                (11., 0.47, sample.muted),
                (18., 0.36, sample.muted),
            ] {
                p.rect_filled(
                    Rect::from_min_size(start + vec2(0., y), vec2(image.width() * fraction, 3.)),
                    2,
                    color,
                );
            }
            p.rect_filled(
                Rect::from_min_size(start + vec2(0., 26.), vec2(14., 5.)),
                2,
                sample.primary,
            );
        }
        let hot = response.hovered() || response.has_focus();
        let stroke = if active || response.has_focus() {
            Stroke::new(2., colors.accent)
        } else {
            Stroke::new(
                1.,
                if hot {
                    colors.control_outline
                } else {
                    colors.line
                },
            )
        };
        p.rect_stroke(image.expand(1.), 7, stroke, StrokeKind::Inside);
        if active {
            let center = image.right_top() + vec2(-13., 13.);
            p.circle_filled(center, 9., colors.primary);
            icon(ui, Icon::Check, 13.)
                .tint(colors.on_primary)
                .paint_at(ui, Rect::from_center_size(center, vec2(13., 13.)));
        }
        p.text(
            rect.center_bottom() - vec2(0., 12.),
            Align2::CENTER_CENTER,
            theme.name(),
            FontId::proportional(13.5),
            if active { colors.accent } else { colors.ink },
        );
    }
    response
}

fn field(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let width = (ui.available_width() * 0.35).clamp(102., 148.);
        ui.allocate_ui_with_layout(
            vec2(width, 30.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(width);
                ui.add(
                    egui::Label::new(RichText::new(name).size(14.0).color(palette().nav_text))
                        .truncate(),
                )
                .on_hover_text(name);
            },
        );
        content(ui);
    });
}

fn choices<T: Copy + PartialEq + Default>(
    ui: &mut Ui,
    name: &str,
    current: &mut T,
    values: &[(T, &str)],
) {
    #[cfg(any(target_os = "linux", windows))]
    {
        let default = T::default();
        let label = values
            .iter()
            .find(|(v, _)| *v == default)
            .map_or("Default", |(_, label)| *label);
        if ovenling_ui::reset_row(ui, *current != default, label, |ui| {
            choice_field(ui, name, current, values)
        })
        .1
        .clicked()
        {
            *current = default;
        }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    choice_field(ui, name, current, values);
}
fn choice_field<T: Copy + PartialEq>(
    ui: &mut Ui,
    name: &str,
    current: &mut T,
    values: &[(T, &str)],
) {
    field(ui, name, |ui| {
        let slot = (ui.available_width() - 8.) / 3.;
        if let &[(a, x), (b, y), (c, z)] = values
            && slot >= 76.
            && (slot >= 102. || values.iter().all(|(_, s)| s.len() <= 8))
        {
            dialog::segmented(ui, current, &[(a, x, None), (b, y, None), (c, z, None)]);
            return;
        }
        let selected = values
            .iter()
            .find(|(v, _)| *v == *current)
            .map_or("", |(_, label)| *label);
        menu::combo(("appearance", name))
            .width(ui.available_width())
            .truncate()
            .selected_text(selected)
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                for &(value, label) in values {
                    menu::choose(ui, current, value, label);
                }
            })
            .response
            .accessible_name(name);
    });
}

#[cfg(not(any(target_os = "linux", windows)))]
fn stepper(
    ui: &mut Ui,
    display: &str,
    lower: &str,
    higher: &str,
    can_lower: bool,
    can_raise: bool,
) -> i8 {
    Frame::new()
        .fill(palette().control)
        .corner_radius(6)
        .inner_margin(1)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let width = ui.available_width() - 2. * dialog::ICON_BUTTON_SIZE;
            let minus = dialog::icon_button(ui, Icon::Minus, lower, can_lower).clicked();
            ui.add_sized(
                [width.max(36.), dialog::ICON_BUTTON_SIZE],
                egui::Label::new(RichText::new(display).size(14.)).truncate(),
            );
            let plus = dialog::icon_button(ui, Icon::Plus, higher, can_raise).clicked();
            i8::from(plus) - i8::from(minus)
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(target_os = "linux", windows))]
    fn desktop_resets_are_scoped_to_their_own_tab() {
        let custom = Appearance {
            theme: Theme::Moonlit,
            animations: AnimationLevel::Lively,
            zoom: 130,
            size: 20,
            ..Appearance::default()
        };
        assert_eq!(
            custom.theme_defaults(),
            Appearance {
                zoom: 130,
                size: 20,
                ..Appearance::default()
            }
        );
        assert_eq!(
            custom.appearance_defaults(),
            Appearance {
                theme: Theme::Moonlit,
                animations: AnimationLevel::Lively,
                ..Appearance::default()
            }
        );
    }

    #[test]
    fn settings_round_trip_and_stay_in_range() {
        let mut style: Appearance = serde_json::from_str(r#"{"zoom":3,"size":254}"#).unwrap();
        assert_eq!(style.zoom, MIN_ZOOM);
        assert_eq!(style.size, MAX_SIZE);
        style.zoom_out();
        assert_eq!(style.zoom, MIN_ZOOM);
        for _ in 0..30 {
            style.zoom_in();
        }
        assert_eq!(style.zoom, MAX_ZOOM);
        style.reset_zoom();
        assert_eq!(style.zoom, 100);
        style.typeface = Typeface::Mono;
        style.theme = Theme::Ember;
        style.animations = AnimationLevel::Lively;
        style.width = Width::Narrow;
        style.leading = Leading::Relaxed;
        let saved = serde_json::to_string(&style).unwrap();
        assert_eq!(serde_json::from_str::<Appearance>(&saved).unwrap(), style);
    }

    #[test]
    fn graphite_is_the_default_and_plain_themes_lead_each_group() {
        assert_eq!(Appearance::default().theme, Theme::Graphite);
        let missing: Appearance = serde_json::from_str("{}").unwrap();
        assert_eq!(missing.theme, Theme::Graphite);
        assert_eq!(Theme::ALL[0], Theme::Graphite);
        assert!(Theme::ALL.is_sorted_by_key(|t| (t.light(), t.illustrated())));
    }

    #[test]
    fn application_is_local_to_each_interface() {
        let first = egui::Context::default();
        let second = egui::Context::default();
        let custom = Appearance {
            zoom: 120,
            theme: Theme::Oled,
            ..Default::default()
        };
        custom.apply(&first);
        first
            .run_ui(Default::default(), |ui| {
                assert_eq!(appearance(ui), custom);
                assert_eq!(appearance(ui).canvas(false), Color32::BLACK);
                assert!(!ui.ctx().options(|options| options.zoom_with_keyboard));
            })
            .drop_without_applying_deltas();
        second
            .run_ui(Default::default(), |ui| {
                let original = appearance(ui);
                assert_eq!(original, Appearance::default());
                assert_eq!(original.canvas(false), Palette::GRAPHITE.paper);
                assert_eq!(original.canvas(true), Palette::GRAPHITE.inspector);
                assert_eq!(original.writing_width(), 780.0);
                assert_eq!(
                    original.line_height(original.scaled(16.0), false),
                    16.0 * 1.44
                );
            })
            .drop_without_applying_deltas();
    }

    #[test]
    fn current_themes_round_trip_and_start_static() {
        for theme in Theme::ALL {
            let style = Appearance {
                theme,
                ..Default::default()
            };
            assert_eq!(style.animations, AnimationLevel::Off);
            let saved = serde_json::to_value(style).unwrap();
            assert!(saved["theme"].is_string());
            assert_eq!(serde_json::from_value::<Appearance>(saved).unwrap(), style);
        }
    }

    #[test]
    fn appearance_requires_current_field_names_and_animation_levels() {
        for invalid in [
            r#"{"canvas":"Graphite"}"#,
            r#"{"theme":"Charcoal"}"#,
            r#"{"theme":"Midnight"}"#,
            r#"{"theme":"Coffee"}"#,
            r#"{"theme":"Black"}"#,
            r#"{"animations":false}"#,
            r#"{"animations":true}"#,
        ] {
            assert!(serde_json::from_str::<Appearance>(invalid).is_err());
        }
    }

    #[test]
    fn gallery_selects_both_kinds_of_theme_without_changing_motion() {
        use egui::{Event, PointerButton, Pos2, RawInput};
        for width in [258., 526.] {
            let ctx = egui::Context::default();
            configure(&ctx);
            ctx.enable_accesskit();
            let frame = |style: &mut Appearance, events| {
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 2200.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let max = ui.max_rect().right();
                        style.theme_gallery(ui);
                        assert!(ui.min_rect().right() <= max + 0.5);
                    },
                )
            };
            let mut style = Appearance::default();
            let result = frame(&mut style, vec![]);
            let nodes = &result
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes;
            let center = |name: &str| {
                let (_, node) = nodes.iter().find(|(_, n)| n.label() == Some(name)).unwrap();
                let r = node.bounds().unwrap();
                Pos2::new(((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32)
            };
            for t in Theme::ALL {
                assert!(center(t.name()).x < width);
            }
            let click = |style: &mut Appearance, name: &str| {
                let pos = center(name);
                let before = *style;
                for pressed in [true, false] {
                    frame(
                        style,
                        vec![
                            Event::PointerMoved(pos),
                            Event::PointerButton {
                                pos,
                                pressed,
                                button: PointerButton::Primary,
                                modifiers: Default::default(),
                            },
                        ],
                    )
                    .drop_without_applying_deltas();
                    if pressed {
                        assert_eq!(*style, before, "pressing {name} must only prepare artwork");
                    }
                }
            };
            // Reach the last tile of each group, including the two-column layout.
            click(&mut style, "Glowstone");
            assert_eq!(style.theme, Theme::Glowstone);
            assert_eq!(style.animations, AnimationLevel::Off);
            click(&mut style, "Subtle");
            assert_eq!(style.animations, AnimationLevel::Subtle);
            click(&mut style, "Patisserie");
            assert_eq!(style.theme, Theme::Patisserie);
            assert_eq!(style.animations, AnimationLevel::Subtle);
            click(&mut style, "Lively");
            assert_eq!(style.animations, AnimationLevel::Lively);
            click(&mut style, "Linen");
            assert_eq!(style.theme, Theme::Linen);
            assert_eq!(style.animations, AnimationLevel::Lively);
            click(&mut style, "Off");
            assert_eq!(style.animations, AnimationLevel::Off);
            result.drop_without_applying_deltas();
        }
    }
}
