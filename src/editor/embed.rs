//! Choose references, not copies. Only Apply changes the owning block.
use super::*;
use crate::dialog;
use std::collections::BTreeSet;

pub(crate) enum BlockChoice {
    Apply(Vec<Id>),
    Cancel,
}

pub(crate) struct BlockPicker {
    selected: BTreeSet<Id>,
    query: String,
    cursor: usize,
    opening: bool,
}

impl BlockPicker {
    pub(crate) fn new(selected: &[Id]) -> Self {
        Self {
            selected: selected.iter().copied().collect(),
            query: String::new(),
            cursor: 0,
            opening: true,
        }
    }

    // Searching never changes the order or discards checked, filtered-out rows.
    fn choices(&self, page: &PageLink) -> Vec<Id> {
        page.captions()
            .iter()
            .filter_map(|(id, _)| self.selected.contains(id).then_some(*id))
            .collect()
    }

    fn toggle(&mut self, id: Id) {
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, page: &PageLink) -> Option<BlockChoice> {
        ui.push_id(("embed-blocks", page.id), |ui| self.body(ui, page))
            .inner
    }

    fn body(&mut self, ui: &mut Ui, page: &PageLink) -> Option<BlockChoice> {
        let id = ui.make_persistent_id("query");
        let opening = std::mem::take(&mut self.opening);
        if opening && !theme::touch(ui.ctx()) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let [up, down, toggle, apply] = if !opening && ui.memory(|m| m.has_focus(id)) {
            ui.input_mut(|i| {
                [
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    i.consume_key(Modifiers::COMMAND, Key::Enter),
                ]
            })
        } else {
            [false; 4]
        };
        let field = ui
            .add(theme::search_field(&mut self.query, "Find blocks").id(id))
            .accessible_name("Find blocks");
        if opening && !theme::touch(ui.ctx()) && !field.has_focus() {
            field.request_focus();
        }
        if field.has_focus() {
            picker::remember_local_undo(ui, &field);
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        vertical_arrows: true,
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
        }
        let query = self.query.trim().to_lowercase();
        let compact = query.split_whitespace().collect::<String>();
        let len = compact.chars().count();
        let rows: Vec<_> = page
            .captions()
            .iter()
            .filter(|(_, label)| {
                query.is_empty()
                    || crate::fuzzy::rank(&label.to_lowercase(), &query, &compact, len, false)
                        .is_some()
            })
            .collect();
        if field.changed() {
            self.cursor = 0;
        }
        self.cursor = (self.cursor.saturating_sub(usize::from(up)) + usize::from(down))
            .min(rows.len().saturating_sub(1));
        if toggle && let Some((block, _)) = rows.get(self.cursor) {
            self.toggle(*block);
        }
        let footer = ui.spacing().interact_size.y + 18.;
        let (mut list, height) = dialog::picker_list(ui, page.captions().len(), footer);
        if opening || field.changed() {
            list = list.vertical_scroll_offset(0.);
        } else if up || down {
            list = list.vertical_scroll_offset(
                self.cursor.saturating_sub(2) as f32 * (height + ui.spacing().item_spacing.y),
            );
        }
        list.show_rows(ui, height, rows.len().max(1), |ui, visible| {
            if rows.is_empty() {
                ui.weak(if page.captions().is_empty() {
                    "This page has no blocks to embed."
                } else {
                    "No matching blocks"
                });
                return;
            }
            for i in visible {
                let (id, label) = rows[i];
                let checked = self.selected.contains(id);
                let icon = if checked {
                    Icon::CheckSquare
                } else {
                    Icon::Glyph("square")
                };
                let row = ui
                    .push_id(*id, |ui| dialog::row(ui, icon, label, checked))
                    .inner;
                if row.clicked() {
                    self.toggle(*id);
                    self.cursor = i;
                }
                if i == self.cursor && field.has_focus() {
                    row.highlight();
                }
            }
        });
        ui.separator();
        let chosen = self.choices(page);
        let mut result = None;
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("{} selected", chosen.len()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = ui
                    .add_enabled_ui(!chosen.is_empty(), |ui| dialog::primary(ui, "Apply"))
                    .inner
                    .on_hover_text("Apply selected blocks (Ctrl+Enter)");
                if !chosen.is_empty() && (button.clicked() || apply) {
                    result = Some(BlockChoice::Apply(chosen));
                }
                if ui.button("Cancel").clicked() {
                    result = Some(BlockChoice::Cancel);
                }
            });
        });
        result
    }
}

pub(super) struct Prompt {
    block: Id,
    source: Id,
    picker: BlockPicker,
}

impl Prompt {
    pub(super) fn new(block: Id, source: Id, selected: &[Id]) -> Self {
        Self {
            block,
            source,
            picker: BlockPicker::new(selected),
        }
    }
}

impl Editor {
    pub(super) fn embed_dialog(&mut self, ui: &Ui, page: &mut Page, names: &[PageLink]) {
        let Some(mut prompt) = self.embed_prompt.take() else {
            return;
        };
        let Some(block) = page.blocks.iter_mut().find(|block| {
            block.id == prompt.block && matches!(block.kind, BlockKind::PageEmbed { .. })
        }) else {
            return;
        };
        let Some(source) = names.iter().find(|p| p.id == prompt.source && !p.database) else {
            return;
        };
        let mut open = true;
        let id = ui.make_persistent_id(("embed-blocks", block.id));
        let modal = egui::Modal::new(id)
            .frame(dialog::adaptive_frame(ui.ctx()))
            .show(ui.ctx(), |ui| {
                let available = dialog::adaptive_available(ui.ctx());
                ui.set_width(available.x.min(432.));
                ui.set_max_height(available.y.max(1.));
                dialog::adaptive_form_style(ui);
                if available.y >= 250. {
                    let image = crate::page_icons::image(
                        ui,
                        source.icon.as_deref(),
                        source.fallback_icon(),
                        18.,
                        theme::palette().accent,
                    );
                    dialog::heading(ui, "Embed blocks", image, &mut open);
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 113.).max(40.);
                    ui.add_sized([width, 28.], egui::Label::new(&source.title).truncate())
                        .on_hover_text(&source.title);
                    if ui.button("Whole page").clicked() {
                        return Some(BlockChoice::Apply(Vec::new()));
                    }
                    None
                })
                .inner
                .or_else(|| prompt.picker.show(ui, source))
            });
        match modal.inner {
            Some(BlockChoice::Apply(ids)) => {
                block.kind = BlockKind::PageEmbed {
                    page: Some(source.id),
                };
                block.embedded_blocks = ids;
                self.pick_blocks = None;
                self.request_focus = true;
                ui.ctx().request_repaint();
            }
            Some(BlockChoice::Cancel) => {}
            None if open && !modal.should_close() => self.embed_prompt = Some(prompt),
            None => {}
        }
    }
}
