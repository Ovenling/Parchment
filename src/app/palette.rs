//! Search the actions available in the current pane without leaving the editor.
use super::*;
use crate::shortcuts::Action;
use egui::{Align2, Frame, Margin, Stroke, vec2};

pub(super) type Item = (Action, String, String);

const COMMAND_HEIGHT: f32 = 36.;
const COMMAND_GAP: f32 = 3.;

#[derive(Default)]
pub(super) struct Palette {
    query: String,
    selected: usize,
    opening: bool,
    pub(super) previous_focus: Option<egui::Id>,
}

// Rank label matches above aliases and category matches. Ties, including the
// entire empty query, keep the supplied order. The source index also gives a
// row a stable ID as the user narrows the list between pointer down and up.
pub(super) fn matches(query: &str, items: &[Item]) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let mut ranked = Vec::new();
    for (i, (action, name, shortcut)) in items.iter().enumerate() {
        let label = name.to_lowercase();
        let shortcut = shortcut.to_lowercase();
        let rank = if label == query || shortcut == query {
            0
        } else if label.split_whitespace().any(|word| word == query) || label.starts_with(&query) {
            1
        } else if query.split_whitespace().all(|term| label.contains(term)) {
            2
        } else {
            let other =
                format!("{} {} {shortcut}", action.group(), action.keywords()).to_lowercase();
            if !query
                .split_whitespace()
                .all(|term| label.contains(term) || other.contains(term))
            {
                continue;
            }
            3
        };
        ranked.push((rank, i));
    }
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, i)| i).collect()
}

fn id() -> egui::Id {
    egui::Id::unique("command-palette")
}

impl Palette {
    pub(super) fn open(ctx: &egui::Context) -> Self {
        // Claim input before drawing the page, including the first character
        // if it arrives in the same frame as the keyboard shortcut.
        let entry = id().with("query");
        egui::text_edit::TextEditState::default().store(ctx, entry);
        let previous_focus = ctx.memory_mut(|m| {
            let previous = m.focused();
            m.request_focus(entry);
            previous
        });
        Self {
            opening: true,
            previous_focus,
            ..Default::default()
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, actions: &[Item]) -> (bool, Option<Action>) {
        let screen = ctx.content_rect();
        let touch = theme::touch(ctx);
        let offset = if theme::phone(ctx) {
            8.
        } else {
            (screen.height() * 0.14).min(124.0)
        };
        let row_height = if touch { 44. } else { COMMAND_HEIGHT };
        let width = (screen.width() - 52.0).clamp(180.0, 582.0);
        let height = (screen.height() - offset - if touch { 112. } else { 142. })
            .clamp(48.0, if touch { 580. } else { 370. });
        let entry = id().with("query");
        let area = egui::Modal::default_area(id()).anchor(Align2::CENTER_TOP, vec2(0.0, offset));
        let mut chosen = None;
        let mut close = false;
        let modal = egui::Modal::new(id())
            .area(area)
            .backdrop_color(egui::Color32::from_black_alpha(148))
            .frame(
                dialog::frame()
                    .inner_margin(13)
                    .stroke(Stroke::new(1.0, theme::palette().control_outline)),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = vec2(8.0, 7.0);
                let mut step = 0isize;
                let mut enter = false;
                if !egui::Popup::is_any_open(ctx) {
                    ui.memory_mut(|m| {
                        if !m.has_focus(entry) {
                            m.request_focus(entry);
                        }
                        m.move_focus(egui::FocusDirection::None);
                        m.set_focus_lock_filter(
                            entry,
                            egui::EventFilter {
                                vertical_arrows: true,
                                horizontal_arrows: true,
                                escape: true,
                                ..Default::default()
                            },
                        );
                    });
                    // Consume navigation before TextEdit handles Enter. Leave
                    // horizontal movement, text, paste and IME input alone.
                    ui.input_mut(|input| {
                        input.events.retain(|event| {
                            let egui::Event::Key {
                                key, pressed: true, ..
                            } = event
                            else {
                                return true;
                            };
                            let page = (height / (row_height + COMMAND_GAP)).floor() as isize;
                            match key {
                                Key::ArrowUp => step -= 1,
                                Key::ArrowDown => step += 1,
                                Key::PageUp => step -= page,
                                Key::PageDown => step += page,
                                Key::Enter => enter = true,
                                _ => return true,
                            }
                            false
                        })
                    });
                }
                let changed = Frame::new()
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        if touch {
                            ui.spacing_mut().interact_size.y = dialog::TOUCH_SIZE;
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = if touch { 6. } else { 10. };
                            ui.add(
                                theme::icon(ui, Icon::Glyph("terminal"), 19.0)
                                    .tint(theme::palette().accent),
                            );
                            let field = ui
                                .add(
                                    theme::search_field_size(
                                        &mut self.query,
                                        "Find a command…",
                                        16.5,
                                    )
                                    .frame(Frame::NONE)
                                    .margin(Margin::ZERO)
                                    .id(entry)
                                    .desired_width((ui.available_width() - 48.0).max(24.0)),
                                )
                                .accessible_name("Find a command");
                            close = if touch {
                                dialog::touch_icon_button(
                                    ui,
                                    Icon::X,
                                    "Close command palette",
                                    true,
                                )
                                .clicked()
                            } else {
                                ui.button(
                                    RichText::new("Esc")
                                        .size(12.0)
                                        .color(theme::palette().muted),
                                )
                                .accessible_name("Close command palette")
                                .clicked()
                            };
                            field.changed()
                        })
                        .inner
                    })
                    .inner;
                ui.separator();
                let results = matches(&self.query, actions);
                let reset = std::mem::take(&mut self.opening) || changed;
                if results.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(14.0);
                        ui.weak("No matching commands");
                        ui.add_space(14.0);
                    });
                    return;
                }
                if reset {
                    self.selected = 0;
                }
                self.selected =
                    (self.selected as isize + step).rem_euclid(results.len() as isize) as usize;
                if enter {
                    chosen = Some(actions[results[self.selected]].0);
                }
                let mut scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height(height);
                if reset {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = COMMAND_GAP;
                    let mut group = "";
                    for (position, &index) in results.iter().enumerate() {
                        let (action, label, shortcut) = &actions[index];
                        if self.query.trim().is_empty() && group != action.group() {
                            group = action.group();
                            Frame::new()
                                .inner_margin(Margin::symmetric(9, 5))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(group)
                                            .font(bold(12.0))
                                            .color(theme::palette().muted),
                                    );
                                });
                        }
                        let selected = position == self.selected;
                        let row = ui
                            .push_id(index, |ui| {
                                let icon = theme::icon(ui, action.icon(), 16.0).tint(if selected {
                                    theme::palette().accent
                                } else {
                                    theme::palette().muted
                                });
                                let mut button =
                                    Button::new((icon, RichText::new(label).size(14.5)))
                                        .gap(11.0)
                                        .min_size(vec2(ui.available_width(), row_height))
                                        .selected(selected)
                                        .frame_when_inactive(selected)
                                        .truncate();
                                if !touch && !shortcut.is_empty() && ui.available_width() > 238.0 {
                                    button = button.right_text(
                                        RichText::new(shortcut)
                                            .size(12.5)
                                            .color(theme::palette().muted),
                                    );
                                } else {
                                    button = button.right_text(());
                                }
                                ui.add(button)
                                    .accessible_name(label.as_str())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                            })
                            .inner;
                        if selected && step != 0 {
                            row.scroll_to_me(None);
                        }
                        if row.clicked() {
                            chosen = Some(*action);
                        }
                    }
                });
                if touch {
                    return;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add_space(5.0);
                    ui.label(
                        RichText::new("↑ ↓  Navigate     Enter  Run")
                            .size(12.0)
                            .color(theme::palette().muted),
                    );
                    if width > 250.0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(5.0);
                            ui.label(
                                RichText::new(format!("{} / {}", self.selected + 1, results.len()))
                                    .size(12.0)
                                    .color(theme::palette().muted),
                            );
                        });
                    }
                });
            });
        if close || modal.should_close() {
            chosen = None;
        } else if chosen.is_none() {
            return (true, None);
        }
        ctx.memory_mut(|m| {
            m.surrender_focus(entry);
            if let Some(previous) = self.previous_focus {
                m.request_focus(previous);
            }
        });
        ctx.request_repaint();
        (false, chosen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Event;

    #[test]
    fn exact_names_rank_first_and_each_term_can_match_a_different_field() {
        let actions = [
            (
                Action::Search,
                "Search settings and pages".into(),
                "Ctrl+K".into(),
            ),
            (Action::Settings, "Settings".into(), "Ctrl+,".into()),
        ];
        let mind = [
            (Action::Tasks, "Tasks & reminders".into(), String::new()),
            (Action::NewMindMap, "New mind map".into(), String::new()),
        ];
        assert_eq!(matches("mind", &mind), [1, 0]);
        assert_eq!(matches("  ", &actions), [0, 1]);
        assert_eq!(matches("SETtings", &actions), [1, 0]);
        assert_eq!(matches("ctrl+k pages", &actions), [0]);
        assert_eq!(matches("Settings Ctrl+,", &actions), [1]);
        assert!(matches("unlisted-keyword-521", &actions).is_empty());
    }

    #[test]
    fn typing_and_keyboard_navigation_keep_the_query_focused_until_execution() {
        let actions = [
            (Action::Search, "Open search".into(), "Ctrl+K".into()),
            (Action::Settings, "Open settings".into(), String::new()),
        ];
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let previous = egui::Id::unique("previous");
        let key = |key| Event::Key {
            key,
            modifiers: Modifiers::NONE,
            physical_key: None,
            pressed: true,
            repeat: false,
        };
        let frame = |palette: &mut Palette, events| {
            let mut answer = (true, None);
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(340.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                },
                |_| {
                    if answer.0 {
                        answer = palette.show(&ctx, &actions);
                    }
                },
            )
            .drop_without_applying_deltas();
            answer
        };
        ctx.memory_mut(|m| m.request_focus(previous));
        let mut palette = Palette::open(&ctx);
        assert!(ctx.memory(|m| m.has_focus(id().with("query"))));
        assert_eq!(
            frame(&mut palette, vec![Event::Text("Op".into())]),
            (true, None)
        );
        frame(&mut palette, vec![key(Key::ArrowUp)]);
        assert_eq!(palette.selected, 1);
        frame(&mut palette, vec![Event::Text("en".into())]);
        assert_eq!(palette.query, "Open");
        assert_eq!(palette.selected, 0);
        assert!(ctx.memory(|m| m.has_focus(id().with("query"))));
        assert_eq!(
            frame(&mut palette, vec![key(Key::ArrowDown), key(Key::Enter)]),
            (false, Some(Action::Settings))
        );

        let mut palette = Palette::open(&ctx);
        frame(&mut palette, vec![]);
        assert_eq!(
            frame(
                &mut palette,
                vec![Event::Text("none-521".into()), key(Key::Enter)]
            ),
            (true, None)
        );
        assert_eq!(frame(&mut palette, vec![key(Key::Escape)]), (false, None));
    }
}
