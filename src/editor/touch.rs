//! Keep editing actions within thumb reach while the keyboard is visible.
//! All mutations use the same editor operations as the keyboard shortcuts.
use super::*;

pub(super) const BAR_HEIGHT: f32 = 56.;

fn button(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> egui::Response {
    ui.add(
        egui::Button::image(theme::icon(ui, icon, 18.))
            .selected(selected)
            .min_size(ui.spacing().interact_size)
            .frame_when_inactive(false),
    )
    .accessible_name(label)
    .on_hover_text(label)
}

impl Editor {
    // Only deliberate drags on these two handles adjust a touch selection.
    // The rest of the paragraph stays available for scrolling.
    pub(super) fn touch_handles(
        &mut self,
        ui: &Ui,
        page: &Page,
        rows: &[Row],
        body: &egui::Response,
    ) {
        let Some(s) = self
            .selection
            .filter(|s| !s.structural() && s.anchor.block == s.focus.block && s.anchor != s.focus)
        else {
            return;
        };
        let Some(row) = rows.iter().find(|r| r.block == s.focus.block) else {
            return;
        };
        let clip = ui.clip_rect().shrink(6.);
        if !clip.is_positive() {
            return;
        }
        let start = s.anchor.offset.min(s.focus.offset);
        let end = s.anchor.offset.max(s.focus.offset);
        for (leading, current, fixed) in [(true, start, end), (false, end, start)] {
            let caret = row
                .galley
                .pos_from_cursor(CCursor::new(current))
                .translate(row.rect.min.to_vec2());
            if !ui.is_rect_visible(caret.expand(8.)) {
                continue;
            }
            let center = if leading {
                caret.center_top() - vec2(0., 5.)
            } else {
                caret.center_bottom() + vec2(0., 5.)
            };
            let center = clip.clamp(center);
            let response = ui.interact(
                Rect::from_center_size(center, vec2(30., 30.)),
                body.id.with(("touch-selection", leading)),
                Sense::CLICK | Sense::DRAG,
            );
            ui.painter().vline(
                caret.center().x,
                caret.y_range(),
                Stroke::new(1.5, theme::palette().accent),
            );
            ui.painter()
                .circle_filled(center, 5., theme::palette().accent);
            if response.is_pointer_button_down_on() || response.clicked() || response.drag_stopped()
            {
                body.request_focus();
            }
            if (response.dragged() || response.drag_stopped())
                && let Some(pos) = response.interact_pointer_pos()
                && let Some(i) = index(page, row.block)
            {
                let target = pos - (center - caret.center());
                let at = row.galley.cursor_from_pos(target - row.rect.min).index.0;
                let offset = snap(&page.blocks[i].text.plain(), at);
                if offset != current && offset.cmp(&fixed) == current.cmp(&fixed) {
                    self.set_point(row.block, fixed, false);
                    self.set_point(row.block, offset, true);
                }
            }
        }
    }

    // The plus button inserts after a populated block. Only a blank paragraph
    // can be repurposed, so adding a heading never converts existing text.
    fn add_command(&mut self, page: &mut Page, command: usize) -> Option<EditorAction> {
        let i = index(page, self.selection?.focus.block)?;
        let block = &page.blocks[i];
        self.set_point(block.id, block.text.len(), false);
        self.insertion_panel = None;
        if (block.kind != BlockKind::Paragraph || !block.text.is_empty())
            && let Some(kind) = COMMANDS[command].1
        {
            let mut new = Block::of(kind);
            new.depth = block.depth;
            if COMMANDS[command].0 == EMBED_BLOCKS {
                self.pick_blocks = Some(new.id);
            }
            self.insert_at(page, edit::subtree_end(&page.blocks, i), new);
            None
        } else {
            self.command(page, command)
        }
    }

    pub(super) fn touch_bar(
        &mut self,
        ui: &Ui,
        page: &mut Page,
        editor_id: egui::Id,
    ) -> Option<EditorAction> {
        let screen = ui.ctx().content_rect();
        let rect = ui.clip_rect().intersect(screen);
        if rect.height() < BAR_HEIGHT + 30. || !ui.is_enabled() {
            return None;
        }
        let rich = self.can_format(page) && !page.locked;
        let count = if rich {
            7.
        } else if page.locked {
            2.
        } else {
            3.
        };
        let size = ((screen.width() - 26.) / count).floor().clamp(26., 44.);
        let width = count * (size + 2.) - 2.;
        let mut action = None;
        let mut popup = None;
        egui::Area::new(editor_id.with("format"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(rect.center_bottom() - vec2(0., 4.))
            .default_size(vec2(width + 10., 50.))
            .movable(false)
            .show(ui.ctx(), |ui| {
                menu::style(ui.style_mut());
                ui.spacing_mut().button_padding = vec2(3., 3.);
                ui.spacing_mut().interact_size = vec2(size, 40.);
                ui.spacing_mut().item_spacing.x = 2.;
                egui::Frame::popup(ui.style())
                    .inner_margin(4)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.horizontal(|ui| {
                            let ctx = ui.ctx().clone();
                            let restore = || ctx.memory_mut(|m| m.request_focus(editor_id));
                            if page.locked {
                                if button(ui, Icon::Copy, "Copy", false).clicked() {
                                    self.copy_selection(ui, page, false);
                                }
                            } else {
                                let add = button(ui, Icon::Plus, "Add block", false);
                                if let Some(cmd) = picker::searchable(
                                    &add,
                                    "Find a block",
                                    |query| commands_at(query, self.layout_depth),
                                    |ui, cmd| {
                                        let (name, _, icon) = COMMANDS[cmd];
                                        menu::action(ui, icon, name)
                                    },
                                ) {
                                    action = self.add_command(page, cmd);
                                }
                                let id = egui::Popup::default_response_id(&add);
                                if egui::Popup::is_id_open(ui.ctx(), id) {
                                    popup = Some(id);
                                }
                                if rich {
                                    let marks = self.selected_marks(page);
                                    for (icon, name, mark) in [
                                        (Icon::Bold, "Bold", Mark::Bold),
                                        (Icon::Italic, "Italic", Mark::Italic),
                                    ] {
                                        if button(ui, icon, name, mark.enabled(&marks)).clicked() {
                                            self.format(page, mark);
                                            restore();
                                        }
                                    }
                                    let color = button(
                                        ui,
                                        Icon::Glyph("palette"),
                                        "Text color and highlight",
                                        marks.color.is_some() || marks.highlight.is_some(),
                                    );
                                    self.color_menu(page, &color, editor_id);
                                    if button(ui, Icon::Link, "Insert link", marks.link.is_some())
                                        .clicked()
                                    {
                                        self.link_query = Some(String::new());
                                    }
                                }
                                let more =
                                    button(ui, Icon::Ellipsis, "More editing actions", false);
                                if egui::Popup::menu(&more)
                                    .style(menu::style)
                                    .show(|ui| {
                                        ui.set_width(208.);
                                        egui::ScrollArea::vertical()
                                            .max_height((screen.height() - 90.).max(40.))
                                            .show(ui, |ui| {
                                                if self.more_actions(ui, page, rich) {
                                                    restore();
                                                    ui.close();
                                                }
                                            });
                                    })
                                    .is_some()
                                {
                                    popup = Some(egui::Popup::default_response_id(&more));
                                }
                            }
                            if button(ui, Icon::Check, "Finish editing", false).clicked() {
                                self.restore_selection(None);
                                ui.memory_mut(|m| m.surrender_focus(editor_id));
                            }
                        });
                    });
            });
        self.touch_popup = popup;
        action
    }

    fn more_actions(&mut self, ui: &mut Ui, page: &mut Page, rich: bool) -> bool {
        let Some(selection) = self.selection else {
            return false;
        };
        if selection.anchor != selection.focus {
            for (icon, label, cut) in [
                (Icon::Copy, "Copy", false),
                (Icon::Glyph("scissors"), "Cut", true),
            ] {
                if menu::action(ui, icon, label).clicked() {
                    self.copy_selection(ui, page, cut);
                    return true;
                }
            }
        }
        if menu::action(ui, Icon::Glyph("clipboard"), "Paste").clicked() {
            #[cfg(target_os = "android")]
            let _ = crate::android::call("paste", "");
            #[cfg(not(target_os = "android"))]
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            return true;
        }
        if menu::action(ui, Icon::Glyph("text-select"), "Select block text").clicked() {
            let id = selection.focus.block;
            if let Some(i) = index(page, id) {
                self.set_point(id, 0, false);
                self.set_point(id, page.blocks[i].text.len(), true);
            }
            return true;
        }
        if rich {
            ui.separator();
            let marks = self.selected_marks(page);
            for (icon, name, mark) in [
                (Icon::Glyph("underline"), "Underline", Mark::Underline),
                (Icon::Strikethrough, "Strikethrough", Mark::Strike),
                (Icon::Code, "Inline code", Mark::Code),
            ] {
                if menu::command(ui, icon, name, mark.enabled(&marks)).clicked() {
                    self.format(page, mark);
                    return true;
                }
            }
            if let Some(span) = inline_math::selection(page, self.selection)
                && menu::command(ui, Icon::Glyph("sigma"), "Inline equation", span.wrapped)
                    .clicked()
            {
                span.toggle(self, page);
                return true;
            }
            if menu::action(ui, Icon::Glyph("book-open-text"), "Add footnote").clicked()
                && self.add_footnote(page, None)
            {
                return true;
            }
        }
        false
    }
}
