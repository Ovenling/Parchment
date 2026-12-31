//! Block chrome surrounds the same text surface used for paragraphs. The text
//! rect itself is the origin for caret, pointer, IME and selection geometry.

use super::*;
use crate::model::TextColor;
use egui::{Align, Button, Frame, Layout, Margin, RichText as Label};

fn card(fill: Color32) -> Frame {
    Frame::new()
        .inner_margin(Margin::symmetric(11, 8))
        .fill(fill)
        .stroke(Stroke::new(1.0, theme::palette().line))
        .corner_radius(10)
}

pub(super) fn hint(kind: BlockKind, first: bool) -> Option<&'static str> {
    match kind {
        BlockKind::Code { .. } => Some("Type or paste code"),
        BlockKind::Toggle { .. } => Some("Toggle title"),
        BlockKind::ToggleHeading { .. } => Some("Toggle heading"),
        BlockKind::Progress => Some("Progress"),
        BlockKind::Quote => Some("Write a quote"),
        BlockKind::Callout { .. } => Some("Write a callout"),
        BlockKind::Bookmark => Some("Paste a URL"),
        _ if first => Some("Write something, or type / for blocks"),
        _ => None,
    }
}

pub(super) fn outline(page: &Page) -> Vec<(Id, usize, String)> {
    if !page
        .blocks
        .iter()
        .any(|b| b.kind == BlockKind::TableOfContents)
    {
        return Vec::new();
    }
    page.blocks
        .iter()
        .filter_map(|b| {
            let level = b.kind.heading_level()? as usize;
            let title = b.text.plain();
            (!title.trim().is_empty()).then(|| (b.id, level, title.replace('\n', " ")))
        })
        .collect()
}

pub(super) fn contents(
    ui: &mut Ui,
    outline: &[(Id, usize, String)],
    background: Option<TextColor>,
) -> Option<BlockAction> {
    let mut jump = None;
    crate::widgets::surface(
        ui,
        Some((Icon::Glyph("list-tree"), "Table of contents")),
        background,
        |ui| {
            if outline.is_empty() {
                ui.weak("Headings you add to this page will appear here.");
            }
            ui.spacing_mut().item_spacing.y = 1.0;
            for (id, level, text) in outline {
                ui.push_id(*id, |ui| {
                    ui.horizontal(|ui| {
                        let indent = 15.0 * *level as f32;
                        if indent > 0.0 {
                            ui.add_space(indent);
                        }
                        let label = Label::new(text).size(14.).color(if *level == 0 {
                            theme::palette().ink
                        } else {
                            theme::palette().nav_text
                        });
                        let button = Button::new((label, egui::Atom::grow()))
                            .min_size(vec2(ui.available_width(), 27.))
                            .frame_when_inactive(false)
                            .truncate();
                        let response = ui.add(button);
                        let row = response.rect;
                        for i in 0..*level {
                            ui.painter().vline(
                                row.left() - 8. - 15. * i as f32,
                                row.top()..=row.bottom() + 1.,
                                Stroke::new(1., theme::palette().line),
                            );
                        }
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(text)
                            .clicked()
                        {
                            jump = Some(BlockAction::GoTo(*id));
                        }
                    });
                });
            }
        },
    );
    jump
}

pub(super) use crate::bookmarks::bookmark_url;

fn icon_button(ui: &mut Ui, icon: Icon, name: &str) -> egui::Response {
    let size = if theme::touch(ui.ctx()) {
        vec2(32., 32.)
    } else {
        vec2(24., 23.)
    };
    ui.add(
        Button::new(theme::icon(ui, icon, 15.0).tint(theme::palette().muted))
            .frame_when_inactive(false)
            .min_size(size),
    )
    .accessible_name(name)
    .on_hover_text(name)
}

fn code_header(ui: &mut Ui, language: &mut Language, locked: bool) -> Option<BlockAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        if ui.available_width() > 245.0 {
            ui.add(theme::icon(ui, Icon::SquareCode, 16.0).tint(theme::palette().accent));
        }
        if locked {
            ui.add(egui::Label::new(Label::new(language.label()).size(13.5)).truncate());
        } else if picker::language(ui, language) {
            action = Some(BlockAction::Focus);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let key = ui.make_persistent_id("copied-code");
            let now = ui.input(|input| input.time);
            let copied = ui
                .data(|data| data.get_temp::<f64>(key))
                .is_some_and(|until| now < until);
            let icon = if copied { Icon::Check } else { Icon::Copy };
            if crate::widgets::tool(
                ui,
                icon,
                if copied { "Copied" } else { "Copy code" },
                copied,
                true,
            )
            .clicked()
            {
                ui.data_mut(|data| data.insert_temp(key, now + 1.2));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(1200));
                action = Some(BlockAction::Copy);
            }
            if locked {
                return;
            }
            if crate::widgets::tool(
                ui,
                Icon::Glyph("corner-down-left"),
                "Continue below code (Ctrl+Enter)",
                false,
                true,
            )
            .clicked()
            {
                action = Some(BlockAction::Exit);
            }
        });
    });
    action
}

fn tone_icon(tone: CalloutTone) -> Icon {
    Icon::Glyph(match tone {
        CalloutTone::Note => "info",
        CalloutTone::Tip => "lightbulb",
        CalloutTone::Warning => "triangle-exclamation-point",
    })
}

fn tone_color(tone: CalloutTone) -> Color32 {
    match tone {
        CalloutTone::Note => theme::palette().accent,
        CalloutTone::Tip => theme::palette().success,
        CalloutTone::Warning => theme::palette().warning,
    }
}

/// Callouts use the same flat indentation model as toggles and checklists.
/// Reserve paint slots before laying out child rows, then fill the complete
/// rectangle once its last child has been measured (including deferred rows).
#[derive(Default)]
pub(super) struct Callouts(Vec<Callout>);

struct Callout {
    depth: u8,
    children: bool,
    shape: egui::layers::ShapeIdx,
    rect: Rect,
    color: Color32,
    fill: Color32,
}

impl Callouts {
    pub fn begin(&mut self, ui: &Ui, block: &Block, inset: f32) -> f32 {
        if let Some(parent) = self.0.last_mut() {
            parent.children = true;
        }
        let padding =
            (self.0.len() as f32 * 9.).min((ui.available_width() - inset - 155.).clamp(0., 54.));
        if let BlockKind::Callout { tone } = block.kind {
            let color = block
                .background
                .map_or_else(|| tone_color(tone), TextColor::foreground);
            let fill = block.background.map_or_else(
                || theme::palette().paper.lerp_to_gamma(color, 0.09),
                TextColor::background,
            );
            let top = ui.next_widget_position() + vec2(inset, 0.);
            self.0.push(Callout {
                depth: block.depth,
                children: false,
                shape: ui.painter().add(egui::Shape::Noop),
                rect: Rect::from_min_size(
                    top,
                    vec2((ui.available_width() - inset - padding).max(1.), 0.),
                ),
                color,
                fill,
            });
        }
        padding
    }

    pub fn close(&mut self, ui: &mut Ui, depth: u8, bottom: &mut f32) {
        while self.0.last().is_some_and(|item| item.depth >= depth) {
            let mut item = self.0.pop().unwrap();
            if *bottom > item.rect.top() {
                if item.children {
                    *bottom += 8.;
                    ui.add_space(8.);
                }
                item.rect.set_bottom(*bottom);
                let border = theme::palette().paper.lerp_to_gamma(item.color, 0.28);
                ui.painter().set(
                    item.shape,
                    egui::epaint::RectShape::new(
                        item.rect,
                        10.,
                        item.fill,
                        (1., border),
                        egui::StrokeKind::Inside,
                    ),
                );
            }
        }
    }
}

pub(super) use super::progress::Progress;

/// Reserve the horizontal space before wrapping, then position the control
/// using the actual first line. A second line must never move the control.
fn marker(
    ui: &mut Ui,
    block: &Block,
    width: f32,
    text: impl FnOnce(&mut Ui, &Block) -> Rect,
) -> Ui {
    let (_, slot) = ui.allocate_space(vec2(width, 0.));
    let first = text(ui, block);
    ui.new_child(
        egui::UiBuilder::new()
            .id_salt("block-marker")
            .max_rect(Rect::from_x_y_ranges(slot.x_range(), first.y_range()))
            .layout(Layout::left_to_right(Align::Center)),
    )
}

pub(super) fn text_surface(
    ui: &mut Ui,
    block: &mut Block,
    ordinal: usize,
    progress: &Progress,
    locked: bool,
    host: &mut Host<'_>,
    text: impl FnOnce(&mut Ui, &Block) -> Rect,
) -> Option<BlockAction> {
    let mut action = None;
    let fill = block.background.map(TextColor::background);
    match block.kind {
        BlockKind::Bullet | BlockKind::Numbered => {
            if block.kind == BlockKind::Bullet
                && let Some((width, image)) = theme::marks::bullet(ui)
            {
                marker(ui, block, width, text).add(image);
                return None;
            }
            let label = if block.kind == BlockKind::Bullet {
                "•".into()
            } else {
                format!("{ordinal}.")
            };
            let label = egui::WidgetText::from(label).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            marker(ui, block, label.size().x, text).label(label);
        }
        BlockKind::Checklist { mut checked } => {
            let size = if theme::touch(ui.ctx()) {
                32.
            } else {
                ui.spacing().interact_size.y
            };
            let mut slot = marker(ui, block, size, text);
            slot.spacing_mut().interact_size.y = size;
            if locked {
                slot.disable();
            }
            if theme::checkbox(&mut slot, &mut checked).changed() {
                block.kind = BlockKind::Checklist { checked };
            }
        }
        BlockKind::Quote => {
            let (slot, _) = ui.allocate_exact_size(vec2(3.0, 0.0), Sense::hover());
            let body = ui.scope(|ui| text(ui, block)).response.rect;
            let rail = Rect::from_min_size(slot.min, vec2(slot.width(), body.height()));
            ui.painter().rect_filled(rail, 2, theme::palette().muted);
        }
        BlockKind::Progress => {
            card(fill.unwrap_or(theme::palette().inspector)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    text(ui, block);
                    if progress.meter(ui, block, locked, host) {
                        action = Some(BlockAction::AddTask);
                    }
                });
            });
        }
        BlockKind::Code { mut language } => {
            card(fill.unwrap_or(theme::palette().sidebar)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 7.0;
                    action = code_header(ui, &mut language, locked);
                    block.kind = BlockKind::Code { language };
                    ui.separator();
                    text(ui, block);
                });
            });
        }
        BlockKind::Callout { mut tone } => {
            let color = block
                .background
                .map_or_else(|| tone_color(tone), TextColor::foreground);
            card(Color32::TRANSPARENT)
                .stroke(Stroke::new(1., Color32::TRANSPARENT))
                .show(ui, |ui| {
                    let mut slot = marker(ui, block, 26., text);
                    let ui = &mut slot;
                    let icon = crate::page_icons::image(
                        ui,
                        block.callout_icon.as_deref(),
                        tone_icon(tone),
                        17.,
                        color,
                    );
                    let button = Button::new(icon)
                        .frame_when_inactive(false)
                        .min_size(vec2(26.0, 26.0));
                    if locked {
                        ui.add(button.sense(Sense::hover()));
                        return;
                    }
                    menu::trigger(button)
                        .ui(ui, |ui| {
                            for (choice, label) in [
                                (CalloutTone::Note, "Note"),
                                (CalloutTone::Tip, "Tip"),
                                (CalloutTone::Warning, "Warning"),
                            ] {
                                let icon = theme::icon(ui, tone_icon(choice), 16.0)
                                    .tint(tone_color(choice));
                                if menu::option(ui, choice == tone, (icon, label), label).clicked()
                                {
                                    tone = choice;
                                    block.background = None;
                                    block.callout_icon = None;
                                    action = Some(BlockAction::Focus);
                                    ui.close();
                                }
                            }
                            ui.separator();
                            crate::page_icons::submenu(
                                ui,
                                &mut block.callout_icon,
                                crate::images::Target::CalloutIcon(block.id),
                            );
                            formatting::background_menu(ui, block);
                            ui.separator();
                            if menu::action(ui, Icon::Plus, "Add block inside").clicked() {
                                action = Some(BlockAction::AddInside);
                                ui.close();
                            }
                            if menu::action(
                                ui,
                                Icon::Glyph("corner-down-left"),
                                "Continue below (Ctrl+Enter)",
                            )
                            .clicked()
                            {
                                action = Some(BlockAction::Exit);
                                ui.close();
                            }
                        })
                        .0
                        .accessible_name("Callout style")
                        .on_hover_text("Callout style");
                    block.kind = BlockKind::Callout { tone };
                });
        }
        BlockKind::Toggle { .. }
        | BlockKind::ToggleHeading { .. }
        | BlockKind::Heading1
        | BlockKind::Heading2
        | BlockKind::Heading3 => {
            let (icon, name) = if block.kind.regular_heading() {
                if block.folded {
                    (Icon::ChevronRight, "Expand section (Ctrl+Enter)")
                } else {
                    (Icon::ChevronDown, "Collapse section (Ctrl+Enter)")
                }
            } else if block.kind.is_collapsed() {
                (Icon::ChevronRight, "Expand toggle (Ctrl+Enter)")
            } else {
                (Icon::ChevronDown, "Collapse toggle (Ctrl+Enter)")
            };
            let size = if theme::touch(ui.ctx()) { 32. } else { 24. };
            let mut slot = marker(ui, block, size, text);
            if icon_button(&mut slot, icon, name).clicked() {
                action = Some(BlockAction::Toggle);
            }
        }
        _ => {
            text(ui, block);
        }
    }
    action
}
