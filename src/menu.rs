//! Shared presentation for native egui menus. Keep the built-in popup state,
//! keyboard navigation and submenu handling for all entry points.
use eframe::egui::{
    self, Atom, Button, Color32, ComboBox, Popup, PopupCloseBehavior, Response, RichText, Stroke,
    Ui, Vec2,
    containers::menu::{MenuButton, MenuConfig, SubMenuButton},
    vec2,
};

use crate::theme::{self, Icon};
use egui::containers::menu::{MenuState, SubMenu};

#[cfg(any(target_os = "linux", windows))]
const ROW: Vec2 = vec2(200., ovenling_ui::CONTROL_HEIGHT);
#[cfg(not(any(target_os = "linux", windows)))]
const ROW: Vec2 = vec2(200.0, 30.0);

pub(crate) fn row_size(ui: &Ui) -> Vec2 {
    if theme::touch(ui.ctx()) {
        vec2(ROW.x, 42.)
    } else {
        ROW
    }
}

/// A long list must still fit when the device is turned sideways or an
/// on-screen keyboard takes up most of the window.
pub fn bounded(ui: &mut Ui, show: impl FnOnce(&mut Ui)) {
    if !theme::touch(ui.ctx()) {
        return show(ui);
    }
    let screen = ui.ctx().content_rect();
    ui.set_width((screen.width() - 32.).clamp(160., 278.));
    egui::ScrollArea::vertical()
        .max_height((screen.height() - 72.).max(72.))
        .auto_shrink([false, true])
        .show(ui, show);
}

pub fn style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.menu_margin = egui::Margin::same(5);
    style.spacing.button_padding = vec2(8.0, 4.0);
    style.spacing.item_spacing = vec2(6.0, 2.0);
    style.spacing.interact_size.y = ROW.y;
    style.spacing.icon_spacing = 7.0;
    #[cfg(any(target_os = "linux", windows))]
    ovenling_ui::menu_style(style);
    style.spacing.icon_width = 15.0;
    style.visuals.menu_corner_radius = egui::CornerRadius::same(9);
    style.visuals.window_fill = theme::palette().surface;
    style.visuals.window_stroke = Stroke::new(1.0, theme::palette().line);
    style.visuals.popup_shadow = egui::Shadow {
        offset: [0, 5],
        blur: 18,
        spread: 1,
        color: Color32::from_black_alpha(96),
    };
    style.visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    style.visuals.widgets.hovered.weak_bg_fill = theme::palette().hover;
    style.visuals.widgets.open.weak_bg_fill = theme::palette().hover;
    style.visuals.widgets.active.weak_bg_fill = theme::palette().tint;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, theme::palette().accent);
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::TRANSPARENT);
    style.visuals.widgets.open.bg_stroke = style.visuals.widgets.inactive.bg_stroke;
    style.visuals.widgets.hovered.bg_stroke = style.visuals.widgets.inactive.bg_stroke;
}

fn config() -> MenuConfig {
    MenuConfig::new().style(style).submenu_gap(4.0)
}

pub fn trigger(button: Button<'_>) -> MenuButton<'_> {
    MenuButton::from_button(button).config(config())
}

pub fn context(response: &Response) -> Popup<'static> {
    Popup::context_menu(response).style(style).gap(3.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageOpen {
    NewTab,
    Beside,
}

pub fn page_actions(ui: &mut Ui) -> Option<PageOpen> {
    for (icon, label, action_kind) in [
        (Icon::AppWindow, "Open in new tab", PageOpen::NewTab),
        (Icon::Columns2, "Open beside", PageOpen::Beside),
    ] {
        if action(ui, icon, label).clicked() {
            ui.close();
            return Some(action_kind);
        }
    }
    None
}

pub fn page_context(response: &Response) -> Option<PageOpen> {
    context(response).show(page_actions).and_then(|r| r.inner)
}

pub fn new_tab_click(response: &Response) -> bool {
    response.middle_clicked() || response.clicked() && response.ctx.input(|i| i.modifiers.command)
}

pub fn page_shortcut(response: &Response) -> Option<PageOpen> {
    page_context(response).or_else(|| new_tab_click(response).then_some(PageOpen::NewTab))
}

pub fn combo<'a>(salt: impl egui::AsIdSalt) -> ComboBox<'a> {
    let combo = ComboBox::from_id_salt(salt)
        .height(266.0)
        .popup_style(style.into());
    #[cfg(any(target_os = "linux", windows))]
    let combo = combo.icon(ovenling_ui::chevron);
    #[cfg(not(any(target_os = "linux", windows)))]
    let combo = combo.icon(|ui, rect, _, _| {
        theme::icon(ui, Icon::ChevronDown, 15.0)
            .tint(theme::palette().muted)
            .paint_at(ui, rect);
    });
    combo
}

/// ComboBox gives its inner scroll area the field width but resets wrapping
/// to Extend. Keep its full inner width for both painting and hit testing.
pub fn prepare_combo(ui: &mut Ui) {
    ui.set_width(ui.available_width().max(ROW.x));
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
}

/// Standalone menus have no field dictating their width.
pub fn prepare(ui: &mut Ui) {
    ui.set_max_width(ui.available_width().clamp(ROW.x, 340.0));
    ui.set_min_width(ROW.x);
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
}

fn row(ui: &Ui, icon: Icon, label: &str, color: Color32) -> Button<'static> {
    let icon = theme::icon(ui, icon, 16.0).tint(if color == theme::palette().ink {
        theme::palette().muted
    } else {
        color
    });
    Button::new((
        icon,
        RichText::new(label).color(color).size(14.0),
        Atom::grow(),
    ))
    .min_size(row_size(ui))
    .gap(8.0)
    .truncate()
}

pub fn action(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    ui.add(row(ui, icon, label, theme::palette().ink))
}

pub fn enabled_action(ui: &mut Ui, enabled: bool, icon: Icon, label: &str) -> Response {
    ui.add_enabled(enabled, row(ui, icon, label, theme::palette().ink))
}

pub fn danger(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    ui.add(row(ui, icon, label, theme::palette().danger))
}

pub fn command(ui: &mut Ui, icon: Icon, label: &str, highlighted: bool) -> Response {
    ui.add(row(ui, icon, label, theme::palette().ink).selected(highlighted))
}

fn branch(ui: &mut Ui, icon: Icon, label: &str, config: MenuConfig, content: impl FnOnce(&mut Ui)) {
    let button = row(ui, icon, label, theme::palette().ink)
        .right_text(theme::icon(ui, Icon::ChevronRight, 15.0).tint(theme::palette().muted));
    if !theme::touch(ui.ctx()) {
        SubMenuButton::from_button(button)
            .config(config)
            .ui(ui, content);
        return;
    }
    // The default submenu opens on hover, including when a finger passes
    // over the row mid-swipe. Only enter on a completed tap or keyboard action.
    let response = ui.add(button);
    let id = SubMenu::id_from_widget_id(response.id);
    if response.clicked()
        || MenuState::from_ui(ui, |state, _| state.open_item == Some(id))
        || response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::ArrowRight))
    {
        SubMenu::new().config(config).show(ui, &response, content);
    }
}

pub fn submenu(ui: &mut Ui, icon: Icon, label: &str, content: impl FnOnce(&mut Ui)) {
    branch(ui, icon, label, config(), content);
}

pub fn form_submenu(ui: &mut Ui, icon: Icon, label: &str, content: impl FnOnce(&mut Ui)) {
    branch(
        ui,
        icon,
        label,
        config().close_behavior(PopupCloseBehavior::CloseOnClickOutside),
        |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.visuals_mut().text_edit_bg_color = Some(theme::palette().paper);
            content(ui);
        },
    );
}

pub fn choice(ui: &mut Ui, selected: bool, label: &str) -> Response {
    option(ui, selected, RichText::new(label).size(14.0), label)
}

pub fn option<'a>(
    ui: &mut Ui,
    selected: bool,
    content: impl egui::IntoAtoms<'a>,
    label: &str,
) -> Response {
    let tick = theme::icon(ui, Icon::Check, 16.0).tint(if selected {
        theme::palette().accent
    } else {
        Color32::TRANSPARENT
    });
    let button = Button::new(content)
        .right_text(tick)
        .selected(selected)
        .min_size(row_size(ui))
        .gap(7.0)
        .truncate();
    ui.add(button).accessible_name(label)
}

pub fn choose<T: PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    value: T,
    label: impl AsRef<str>,
) -> Response {
    let mut response = choice(ui, *current == value, label.as_ref());
    if response.clicked() && *current != value {
        *current = value;
        response.mark_changed();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, RawInput, Rect};
    use std::cell::Cell;

    #[test]
    fn wide_combo_rows_fill_the_popup_and_accept_clicks_near_the_right_edge() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let current = Cell::new(0);
        let frame = |events| {
            let mut button = Rect::NOTHING;
            let mut rows = [Rect::NOTHING; 2];
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(760.);
                    button = combo("test choices")
                        .width(ui.available_width())
                        .selected_text("Choose a database")
                        .truncate()
                        .show_ui(ui, |ui| {
                            prepare_combo(ui);
                            for (index, label) in ["Stuff", "Suppliers"].into_iter().enumerate() {
                                let row = choice(ui, current.get() == index, label);
                                rows[index] = row.rect;
                                if row.clicked() {
                                    current.set(index);
                                }
                            }
                        })
                        .response
                        .rect;
                },
            )
            .drop_without_applying_deltas();
            (button, rows)
        };
        let click = |pos| {
            for pressed in [true, false] {
                frame(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
        };
        let (button, _) = frame(vec![]);
        click(button.center());
        let (_, rows) = frame(vec![]);
        for rect in rows {
            let left = rect.left() - button.left();
            let right = button.right() - rect.right();
            assert!(
                (left - right).abs() < 1. && (0.0..10.).contains(&left),
                "{rect:?} in {button:?}"
            );
        }
        click(rows[1].right_center() - vec2(12., 0.));
        assert_eq!(current.get(), 1);
        assert!(!egui::Popup::is_any_open(&ctx));
    }
}
