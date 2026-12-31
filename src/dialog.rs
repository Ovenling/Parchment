//! Shared chrome for Parchment's floating tools. The header and any tabs stay
//! in place while the body scrolls independently of the underlying page.
use eframe::egui::{
    self, Align, Atom, Button, Color32, Frame, Id, Label, Response, RichText, Stroke, Ui, vec2,
};

use crate::theme::{self, Icon, bold};

const INSET: egui::Margin = egui::Margin::symmetric(22, 18);
const EDGE: f32 = 10.0;
pub const ICON_BUTTON_SIZE: f32 = 28.0;
pub const TOUCH_SIZE: f32 = 42.;

pub fn show(
    ctx: &egui::Context,
    id: Id,
    open: &mut bool,
    title: &str,
    icon: Icon,
    width: f32,
    content: impl FnOnce(&mut Ui),
) {
    window(ctx, id, open, title, icon, width, |ui| {
        ui.separator();
        body(ui, id, content);
    });
}

pub fn frame() -> Frame {
    Frame::new()
        .fill(theme::palette().surface)
        .inner_margin(INSET)
        .corner_radius(12)
        .stroke(Stroke::new(1.0, theme::palette().line))
        .shadow(egui::Shadow {
            offset: [0, 8],
            blur: 26,
            spread: 2,
            color: Color32::from_black_alpha(105),
        })
}

/// Interior space after the frame and a small gap to the window edges.
pub fn available(ctx: &egui::Context) -> egui::Vec2 {
    ctx.content_rect().size() - frame().total_margin().sum() - egui::Vec2::splat(EDGE * 2.)
}

/// Compact outer gutters preserve room for the controls on a phone, including
/// landscape and when the software keyboard shortens the content rectangle.
pub fn edge(ctx: &egui::Context) -> f32 {
    if theme::phone(ctx) { 6. } else { EDGE }
}

pub fn adaptive_frame(ctx: &egui::Context) -> Frame {
    if theme::phone(ctx) {
        frame().inner_margin(egui::Margin::symmetric(12, 10))
    } else {
        frame()
    }
}

pub fn adaptive_available(ctx: &egui::Context) -> egui::Vec2 {
    ctx.content_rect().shrink(edge(ctx)).size() - adaptive_frame(ctx).total_margin().sum()
}

/// A local picture fitted to the viewport, independent of the pane that opened it.
/// The caller owns the texture and stops presenting it when this returns false.
pub(crate) fn image_lightbox(ui: &Ui, id: Id, texture: &egui::TextureHandle, name: &str) -> bool {
    let ctx = ui.ctx();
    let header = if theme::touch(ctx) {
        TOUCH_SIZE
    } else {
        ICON_BUTTON_SIZE
    };
    let available = (adaptive_available(ctx) - vec2(0., header + 8.)).max(egui::Vec2::splat(1.));
    let natural = texture.size_vec2();
    let size = natural * (available / natural).min_elem();
    let mut open = true;
    let modal = egui::Modal::new(id)
        .frame(adaptive_frame(ctx))
        .backdrop_color(Color32::from_black_alpha(202))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(8., 8.);
            ui.spacing_mut().interact_size.y = header;
            ui.set_width(size.x.max(180.).min(available.x));
            ui.horizontal(|ui| {
                let width = (ui.available_width() - header - 8.).max(1.);
                ui.add_sized(
                    [width, header],
                    Label::new(name).selectable(false).truncate(),
                );
                if touch_icon_button(ui, Icon::X, "Close preview", true).clicked() {
                    open = false;
                }
            });
            ui.vertical_centered(|ui| {
                let image = egui::Image::new(texture)
                    .fit_to_exact_size(size)
                    .sense(egui::Sense::click());
                if ui
                    .add(image)
                    .on_hover_cursor(egui::CursorIcon::ZoomOut)
                    .clicked()
                {
                    open = false;
                }
            });
        });
    open && !modal.should_close()
}

pub fn adaptive_form_style(ui: &mut Ui) {
    form_style(ui);
    if theme::touch(ui.ctx()) {
        let spacing = ui.spacing_mut();
        spacing.item_spacing = vec2(7., 7.);
        spacing.button_padding.x = 8.;
        spacing.interact_size.y = TOUCH_SIZE;
    }
}

pub fn form_style(ui: &mut Ui) {
    popup_style(ui);
    let spacing = ui.spacing_mut();
    spacing.item_spacing = vec2(10., 9.);
    spacing.button_padding = vec2(10., 5.);
    spacing.icon_spacing = 8.;
}

pub fn popup_style(ui: &mut Ui) {
    let style = ui.style_mut();
    style.spacing.item_spacing = vec2(7.0, 6.0);
    style.spacing.button_padding = vec2(7.0, 4.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.icon_spacing = 6.0;
    // A compact window may need to scroll. Leave the fields and the
    // property switches completely clear of the expanded scroll thumb.
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating_allocated_width = 11.0;
    style.visuals.text_edit_bg_color = Some(theme::palette().paper);
    let widgets = &mut style.visuals.widgets;
    widgets.inactive.weak_bg_fill = theme::palette().control;
    widgets.inactive.bg_fill = theme::palette().control;
    widgets.inactive.bg_stroke = Stroke::new(1.0, theme::palette().line);
    widgets.hovered.bg_stroke = Stroke::new(1.0, theme::palette().control_outline);
    widgets.open.weak_bg_fill = theme::palette().tint;
    widgets.open.bg_fill = theme::palette().tint;
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        state.corner_radius = egui::CornerRadius::same(6);
    }
}

pub fn heading(ui: &mut Ui, title: &str, icon: egui::Image<'static>, open: &mut bool) {
    // Reserve the close target first so a long title can't push it offscreen.
    let height = if theme::touch(ui.ctx()) {
        TOUCH_SIZE
    } else {
        ICON_BUTTON_SIZE
    };
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        egui::Layout::right_to_left(Align::Center),
        |ui| {
            if touch_icon_button(ui, Icon::X, "Close", true).clicked() {
                *open = false;
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                ui.add(icon);
                ui.add(
                    Label::new(RichText::new(title).font(bold(18.0)))
                        .selectable(false)
                        .truncate(),
                );
            });
        },
    );
}

fn window(
    ctx: &egui::Context,
    id: Id,
    open: &mut bool,
    title: &str,
    icon: Icon,
    width: f32,
    content: impl FnOnce(&mut Ui),
) {
    let screen = ctx.content_rect().shrink(edge(ctx));
    let chrome = adaptive_frame(ctx);
    let width = width
        .min(screen.width() - chrome.total_margin().sum().x)
        .max(1.0);
    let start = egui::pos2(
        screen.center().x - (width + chrome.total_margin().sum().x) / 2.0,
        screen.top() + (screen.height() * 0.12).min(124.0),
    );
    egui::Window::new(title)
        .id(id)
        .frame(chrome)
        .default_pos(start)
        .constrain_to(screen)
        .title_bar(false)
        .movable(!theme::phone(ctx))
        .auto_sized()
        .show(ctx, |ui| {
            ui.set_width(width);
            adaptive_form_style(ui);
            heading(
                ui,
                title,
                theme::icon(ui, icon, 18.0).tint(theme::palette().accent),
                open,
            );
            // A child popup handles Escape during its own layout. Remember
            // whether it was open so the same key cannot dismiss both layers.
            let had_popup = egui::Popup::is_any_open(ctx);
            content(ui);
            if ctx.top_layer_id() == Some(ui.layer_id())
                && ctx.memory(|m| m.top_modal_layer().is_none())
                && !had_popup
                && !egui::Popup::is_any_open(ctx)
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                *open = false;
            }
        });
}

fn body(ui: &mut Ui, id: Id, content: impl FnOnce(&mut Ui)) {
    let header = ui.next_widget_position().y - ui.min_rect().top();
    let height = (adaptive_available(ui.ctx()).y - header).clamp(60.0, 572.0);
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add_space(3.0);
            content(ui);
            ui.add_space(1.0);
        });
}

#[cfg(any(target_os = "linux", windows))]
pub(crate) const SETTINGS_PANE: &str = "parchment-settings";

pub fn section(ui: &mut Ui, label: &str) {
    // Only settings panes opt in. Other floating tools keep Parchment's compact titles.
    #[cfg(any(target_os = "linux", windows))]
    if ui
        .stack()
        .iter()
        .any(|ancestor| ancestor.tags().contains(SETTINGS_PANE))
    {
        ovenling_ui::heading(ui, label);
        return;
    }
    ui.label(
        RichText::new(label)
            .font(bold(14.0))
            .color(theme::palette().ink),
    );
}

pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str, enabled: bool) -> Response {
    sized_icon_button(ui, icon, name, enabled, ICON_BUTTON_SIZE)
}

/// Use in flexible toolbars. Dense grids that reserve ICON_BUTTON_SIZE
/// explicitly keep their own layout contract.
pub fn touch_icon_button(ui: &mut Ui, icon: Icon, name: &str, enabled: bool) -> Response {
    #[cfg(any(target_os = "linux", windows))]
    if !theme::touch(ui.ctx())
        && ui
            .stack()
            .iter()
            .any(|ancestor| ancestor.tags().contains(SETTINGS_PANE))
    {
        let image = theme::icon(ui, icon, 16.);
        if let egui::ImageSource::Texture(texture) = image.source(ui.ctx()) {
            return ovenling_ui::tool_button(ui, name, enabled, |p, rect, color| {
                p.image(
                    texture.id,
                    egui::Rect::from_center_size(rect.center(), vec2(16., 16.)),
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    color,
                );
            })
            .accessible_name(name);
        }
    }
    let size = if theme::touch(ui.ctx()) {
        TOUCH_SIZE
    } else {
        ICON_BUTTON_SIZE
    };
    sized_icon_button(ui, icon, name, enabled, size)
}

fn sized_icon_button(ui: &mut Ui, icon: Icon, name: &str, enabled: bool, size: f32) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(4.0, 4.0);
        ui.spacing_mut().interact_size.y = size;
        ui.add_enabled(
            enabled,
            Button::image(theme::icon(ui, icon, 16.0).tint(theme::palette().muted))
                .min_size(egui::Vec2::splat(size))
                .frame_when_inactive(false),
        )
    })
    .inner
    .accessible_name(name)
    .on_hover_text(name)
}

pub fn row(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let tint = if selected {
        theme::palette().accent
    } else {
        theme::palette().muted
    };
    image_row(ui, theme::icon(ui, icon, 16.0).tint(tint), label, selected)
}

/// Size the viewport from the unfiltered list so typing doesn't move the
/// search field or the footer. Only lay out rows that can enter the viewport.
pub(crate) fn picker_list(ui: &mut Ui, total: usize, footer: f32) -> (egui::ScrollArea, f32) {
    let row = ui.spacing().interact_size.y.max(31.);
    ui.spacing_mut().item_spacing.y = 5.;
    let gap = ui.spacing().item_spacing.y;
    let desired = total.clamp(1, 11) as f32 * (row + gap) - gap;
    let height = desired.min((ui.available_height() - footer).max(1.));
    let list = egui::ScrollArea::vertical()
        .min_scrolled_height(0.)
        .max_height(height)
        .auto_shrink([false, false]);
    (list, row)
}

pub fn image_row(
    ui: &mut Ui,
    image: egui::Image<'static>,
    label: &str,
    selected: bool,
) -> Response {
    ui.add(
        Button::new((
            image,
            RichText::new(label).size(14.5).color(theme::palette().ink),
            Atom::grow(),
        ))
        .selected(selected)
        .gap(8.0)
        .min_size(vec2(
            ui.available_width(),
            if theme::touch(ui.ctx()) {
                TOUCH_SIZE
            } else {
                31.
            },
        ))
        .frame_when_inactive(selected)
        .truncate(),
    )
    .accessible_name(label)
    .on_hover_text(label)
}

pub(crate) fn switch(ui: &mut Ui, name: &str, visible: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 30.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, visible, name));
    let track = egui::Rect::from_center_size(rect.center(), vec2(30.0, 18.0));
    let color = match (visible, response.hovered()) {
        (true, false) => theme::palette().primary,
        (true, true) => theme::palette()
            .primary
            .lerp_to_gamma(theme::palette().accent, 0.35),
        (false, false) => theme::palette().control_outline,
        (false, true) => theme::palette()
            .control_outline
            .lerp_to_gamma(theme::palette().muted, 0.30),
    };
    ui.painter().rect_filled(track, 9, color);
    ui.painter().circle_filled(
        rect.center() + vec2(if visible { 6.0 } else { -6.0 }, 0.0),
        6.0,
        if visible {
            theme::palette().on_primary
        } else {
            Color32::WHITE
        },
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            track.expand(2.0),
            11,
            Stroke::new(1.0, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn primary(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).color(theme::palette().on_primary))
            .fill(theme::palette().primary)
            .stroke(Stroke::new(1.0, theme::palette().primary))
            .min_size(vec2(76.0, 30.0)),
    )
}

pub fn danger(ui: &mut Ui, label: &str) -> Response {
    ui.add(
        Button::new(RichText::new(label).color(theme::palette().danger)).frame_when_inactive(false),
    )
}

/// Compact full-width segmented control for short, mutually exclusive choices.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    choices: &[(T, &str, Option<Icon>)],
) {
    let width = ui.available_width();
    Frame::new()
        .fill(theme::palette().paper)
        .corner_radius(8)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let slot = (width - 4.0 - 2.0 * (choices.len() - 1) as f32) / choices.len() as f32;
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding.x = 3.0;
                ui.spacing_mut().interact_size.y = if theme::touch(ui.ctx()) { 38. } else { 28. };
                for &(value, name, glyph) in choices {
                    let active = *current == value;
                    let color = if active {
                        theme::palette().accent
                    } else {
                        theme::palette().muted
                    };
                    let icon = glyph
                        .filter(|_| slot >= 93.0)
                        .map(|icon| theme::icon(ui, icon, 15.0).tint(color));
                    let label = RichText::new(name)
                        .size(if slot < 76.0 { 13.0 } else { 14.0 })
                        .color(color);
                    let button = labeled_button(icon, label)
                        .min_size(vec2(slot, 28.0))
                        .gap(5.0)
                        .selected(active)
                        .corner_radius(6)
                        .truncate();
                    let button = if active {
                        button
                            .fill(theme::palette().tint)
                            .stroke(Stroke::new(1.0, theme::palette().line))
                    } else {
                        button.frame_when_inactive(false)
                    };
                    if ui.add(button).clicked() {
                        *current = value;
                    }
                }
            });
        });
}

pub fn labeled_button(icon: Option<egui::Image<'static>>, label: RichText) -> Button<'static> {
    match icon {
        Some(icon) => Button::new((icon, label)),
        None => Button::new(label),
    }
}
