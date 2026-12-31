//! Persistent instructions and their last answer. Focus, pending requests and
//! errors are local to the editor. Loading a block never arms a request.
use super::*;
use crate::app::ai;
use egui::{Align, Button, Label, Layout, TextEdit};
use parchment_core::widgets::ai::State;

#[derive(Clone, Copy, Default)]
struct Input {
    editing: bool,
    // egui can report lost_focus twice. Only a local edit of this exact
    // draft arms a single blur. Imported or synced instructions cannot run.
    armed: Option<u64>,
}

impl Input {
    fn submit(
        &mut self,
        instructions: &str,
        changed: bool,
        blur: bool,
        run: bool,
        enabled: bool,
    ) -> bool {
        if !enabled || instructions.trim().is_empty() {
            self.armed = None;
            return false;
        }
        if changed {
            self.armed = Some(egui::epaint::util::hash(instructions));
        }
        if run || (blur && self.armed.take() == Some(egui::epaint::util::hash(instructions))) {
            self.armed = None;
            self.editing = false;
            true
        } else {
            false
        }
    }
}

pub(super) trait AiUi {
    fn show(&mut self, ui: &mut Ui, id: Id, locked: bool, focus: bool);
}

impl AiUi for State {
    fn show(&mut self, ui: &mut Ui, id: Id, locked: bool, mut focus: bool) {
        let key = ui.make_persistent_id(("instructions", id));
        let mut input = ui.data(|d| d.get_temp::<Input>(key)).unwrap_or_default();
        let enabled = ai::enabled(ui.ctx());
        let busy = ai::busy(ui.ctx(), id);
        let error = ai::error(ui.ctx(), id);
        let editable = !locked && ui.is_enabled();
        let mut editing = editable && (input.editing || self.edited || self.result.is_none());
        let mut run = false;
        let touch = theme::touch(ui.ctx());
        let height = if touch { 40. } else { 28. };
        let narrow = ui.available_width() < 252.;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), height),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add(theme::icon(ui, Icon::Glyph("sparkles"), 17.).tint(theme::palette().accent));
                let heading = if narrow {
                    "AI"
                } else if busy {
                    "Generating…"
                } else if editing {
                    "AI instructions"
                } else {
                    "AI result"
                };
                ui.label(
                    RichText::new(heading)
                        .font(theme::bold(13.5))
                        .color(theme::palette().nav_text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if busy {
                        if ui
                            .add(Button::new("Stop").min_size(vec2(52., height)))
                            .clicked()
                        {
                            ai::cancel_block(ui.ctx(), id);
                        }
                        ui.spinner();
                    } else if editing {
                        let button = Button::new((
                            theme::icon(ui, Icon::Glyph("play"), 14.).tint(theme::palette().accent),
                            RichText::new("Run").color(theme::palette().accent),
                        ))
                        .fill(theme::palette().tint)
                        .min_size(vec2(64., height));
                        run = ui
                            .add_enabled(enabled && !self.instructions.trim().is_empty(), button)
                            .accessible_name("Run instructions")
                            .clicked();
                    } else if let Some(result) = &self.result {
                        if editable
                            && ui
                                .add(Button::new("Edit").min_size(vec2(46., height)))
                                .accessible_name("Edit instructions")
                                .clicked()
                        {
                            input.editing = true;
                            editing = true;
                            focus = true;
                        }
                        if crate::dialog::touch_icon_button(ui, Icon::Copy, "Copy AI result", true)
                            .clicked()
                        {
                            ui.ctx().copy_text(result.clone());
                        }
                    }
                });
            },
        );
        if editing && !busy {
            let field = key.with("prompt");
            if focus {
                ui.memory_mut(|m| m.request_focus(field));
            }
            let escape = ui.memory(|m| m.has_focus(field) || m.had_focus_last_frame(field))
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if escape {
                ui.memory_mut(|m| m.surrender_focus(field));
                input = Input::default();
            }
            let response = ui
                .add(
                    TextEdit::multiline(&mut self.instructions)
                        .id(field)
                        .hint_text("Write instructions…")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(8, 7)),
                )
                .accessible_name("AI instructions");
            if focus && !escape {
                response.request_focus();
            }
            crate::editor::block_field(&response);
            if response.changed() {
                self.edited = true;
            }
            if input.submit(
                &self.instructions,
                response.changed(),
                response.lost_focus(),
                run,
                enabled && !escape,
            ) {
                response.surrender_focus();
                ai::request_block(ui.ctx(), id, self.instructions.clone());
            }
            let hint = if enabled {
                "Leave the field to run. Esc keeps a draft."
            } else {
                "Enable AI in Settings to run these instructions."
            };
            ui.add(Label::new(RichText::new(hint).size(12.5).color(theme::palette().muted)).wrap());
        } else {
            input = Input::default();
        }
        if !busy
            && enabled
            && let Some(message) = error
        {
            ui.add(Label::new(RichText::new(message).color(theme::palette().danger)).wrap());
        }
        if let Some(result) = &self.result {
            if editing || busy {
                ui.separator();
                ui.label(
                    RichText::new("Previous result")
                        .size(12.5)
                        .color(theme::palette().muted),
                );
            }
            ui.add(Label::new(result).wrap().selectable(true));
        } else if busy || locked {
            ui.add(
                Label::new(RichText::new(&self.instructions).color(theme::palette().muted)).wrap(),
            );
        }
        ui.data_mut(|d| d.insert_temp(key, input));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn only_a_local_edit_arms_a_single_execution_on_blur() {
        let mut state = Input::default();
        assert!(!state.submit("Imported", false, true, false, true));
        assert!(!state.submit("Draft", true, false, false, false));
        assert!(!state.submit("Draft", false, true, false, true));
        assert!(!state.submit("Draft", true, false, false, true));
        assert!(!state.submit("Replaced by sync", false, true, false, true));
        assert!(!state.submit("Draft", false, true, false, true));
        assert!(!state.submit("Edited", true, false, false, true));
        assert!(state.submit("Edited", false, true, false, true));
        assert!(!state.submit("Edited", false, true, false, true));
        assert!(state.submit("Edited", false, false, true, true));
        assert!(!state.submit("   ", true, true, true, true));
    }

    #[test]
    fn result_and_instructions_survive_reopening_and_editing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("instructions.sqlite3");
        let (mut store, previous, _) = crate::storage::Store::open(&path)?;
        let mut workspace = previous.clone();
        let page = workspace.add_page("Outline", None);
        let mut block = Block::of(BlockKind::Widget(Kind::Ai));
        let Some(Widget::Ai(state)) = block.widget.as_mut().map(Arc::make_mut) else {
            panic!()
        };
        state.instructions = "Draft a concise agenda".to_string();
        state.edited = true;
        set_ai_result(&mut block, "1. Review the schedule".to_string());
        workspace.pages.get_mut(&page).unwrap().blocks = vec![block];
        store.save(&previous, &workspace, Some(page))?;
        drop(store);
        let (_, mut loaded, _) = crate::storage::Store::open(&path)?;
        let block = &mut loaded.pages.get_mut(&page).unwrap().blocks[0];
        assert_eq!(ai_instructions(block), Some("Draft a concise agenda"));
        assert!(block_text(block).contains("Review the schedule"));
        let Some(Widget::Ai(state)) = block.widget.as_mut().map(Arc::make_mut) else {
            panic!()
        };
        assert!(!state.edited);
        state.instructions = "Turn that into a checklist".to_owned();
        set_ai_result(block, "[ ] Review".to_owned());
        assert_eq!(ai_instructions(block), Some("Turn that into a checklist"));
        assert!(block_text(block).contains("[ ] Review"));
        assert!(!block_text(block).contains("1. Review"));
        loaded.validate()
    }
}
