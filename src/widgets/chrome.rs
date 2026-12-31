//! Keep each block's title and controls on one line whenever they fit.
use super::{Kind, WidgetIcon};
use crate::{editor::TextColorUi as _, model::TextColor, theme};
use eframe::egui::{self, Align, Button, FontId, Frame, Label, Layout, RichText, Ui, vec2};

pub(super) fn block_header(
    ui: &mut Ui,
    kind: Kind,
    detail: &str,
    tools_width: f32,
    tools: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width();
    let font = theme::bold(if width < 385. { 14. } else { 15. });
    let measure = |text: &str, font| {
        ui.painter()
            .layout_no_wrap(text.into(), font, theme::palette().ink)
            .size()
            .x
    };
    let title_width = measure(kind.label(), font.clone());
    let detail_width = measure(detail, FontId::proportional(12.5));
    let gap = if tools_width > 0. { 8. } else { 0. };
    let stacked = tools_width > 0. && width < title_width + gap + tools_width;
    let available = if stacked {
        width
    } else {
        width - gap - tools_width
    };
    let height = if stacked || tools_width == 0. {
        24.
    } else {
        30.
    };
    let heading = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        let icon = available >= title_width + 26.;
        if icon {
            let tint = match kind {
                Kind::Json => TextColor::Purple.foreground(),
                Kind::PdfExcerpt => theme::palette().danger,
                Kind::Gallery => theme::palette().success,
                _ => theme::palette().accent,
            };
            ui.add(theme::icon(ui, kind.icon(), 17.).tint(tint));
        }
        ui.add(
            Label::new(
                RichText::new(kind.label())
                    .font(font)
                    .color(theme::palette().ink),
            )
            .truncate()
            .selectable(false),
        );
        if !detail.is_empty() && ui.available_width() >= detail_width + 2. {
            ui.add(
                Label::new(
                    RichText::new(detail)
                        .size(12.5)
                        .color(theme::palette().muted),
                )
                .truncate()
                .selectable(false),
            );
        }
    };
    let controls = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing = vec2(4., 4.);
        ui.spacing_mut().interact_size.y = 26.;
        tools(ui);
    };
    let line = Layout::left_to_right(Align::Center);
    if stacked || tools_width == 0. {
        ui.allocate_ui_with_layout(vec2(width, height), line, heading);
        if stacked {
            ui.allocate_ui_with_layout(vec2(width, 30.), line.with_main_wrap(true), controls);
        }
    } else {
        ui.allocate_ui_with_layout(vec2(width, height), line, |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(vec2(available, height), line, |ui| {
                ui.set_width(available);
                heading(ui);
            });
            ui.allocate_ui_with_layout(vec2(tools_width, height), line, controls);
        });
    }
}

pub(super) fn switcher(ui: &mut Ui, value: &mut usize, labels: &[&str], width: f32) {
    let slot = (width - 4. - 2. * (labels.len() - 1) as f32) / labels.len() as f32;
    Frame::new()
        .inner_margin(2)
        .corner_radius(8)
        .fill(theme::palette().sidebar)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            ui.spacing_mut().button_padding = vec2(2., 2.);
            for (i, &text) in labels.iter().enumerate() {
                let selected = i == *value;
                let color = if selected {
                    theme::palette().ink
                } else {
                    theme::palette().muted
                };
                let mut button = Button::new(
                    RichText::new(text)
                        .size(if slot < 55. { 12.5 } else { 13. })
                        .color(color),
                )
                .selected(selected)
                .corner_radius(6)
                .frame_when_inactive(selected)
                .truncate();
                if selected {
                    button = button
                        .fill(theme::palette().hover)
                        .stroke(egui::Stroke::NONE);
                }
                if ui.add_sized([slot, 26.], button).clicked() {
                    *value = i;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Attachment, Block, BlockKind, Workspace};
    use crate::widgets::{Widget, show};
    use std::sync::Arc;

    #[test]
    fn populated_blocks_fit_the_inspector_and_keep_their_controls_inside() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut w = Workspace::default();
        let owner = w.add_page("Test", None);
        let at = "2030-06-22T13:00:00+02:00".parse().unwrap();
        let mut overflow = vec![];
        for kind in [Kind::Json, Kind::Gallery, Kind::QuickLog, Kind::Countdown] {
            let mut block = Block::of(BlockKind::Widget(kind));
            match Arc::make_mut(block.widget.as_mut().unwrap()) {
                Widget::Countdown(s) => {
                    s.title = "A particularly long event name that may be truncated".into();
                    s.target = Some(at);
                }
                Widget::QuickLog(s) => {
                    s.append(at, "An entry that should wrap cleanly in narrow panels.");
                    s.append(at, "Another entry");
                }
                Widget::Json(s) => s.source = r#"{"items":[1,2,3],"ready":true}"#.into(),
                Widget::Gallery(s) => {
                    s.images
                        .push(parchment_core::widgets::gallery::Item::new(Arc::new(
                            Attachment {
                                name: "Sample.png".into(),
                                bytes: theme::WINDOW_ICON.into(),
                            },
                        )));
                }
                _ => unreachable!(),
            }
            for width in [176., 220., 268., 318., 344., 360., 405., 580., 780.] {
                for screen in [390., 1100.] {
                    let size = vec2(screen, 860.);
                    if width > screen {
                        continue;
                    }
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                            ..Default::default()
                        },
                        |ui| {
                            ui.set_width(width);
                            show(
                                ui,
                                &mut block,
                                &w,
                                owner,
                                &[],
                                crate::widgets::Render {
                                    active: true,
                                    focus: false,
                                    search: None,
                                },
                            );
                            if ui.min_rect().width() > width + 1. {
                                overflow.push((kind, width, screen, ui.min_rect().width()));
                            }
                        },
                    )
                    .drop_without_applying_deltas();
                }
            }
        }
        assert!(overflow.is_empty(), "Block overflows: {overflow:?}");
    }
}
