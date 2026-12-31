use super::*;

pub(super) struct MoveBlock {
    source: Id,
    block: Id,
    query: String,
    selected: usize,
    error: Option<String>,
}

impl MoveBlock {
    pub(super) fn new(source: Id, block: Id) -> Self {
        Self {
            source,
            block,
            query: String::new(),
            selected: 0,
            error: None,
        }
    }

    fn destinations(&self, workspace: &Workspace) -> Vec<(Id, String)> {
        let hidden = workspace.hidden_pages();
        let embedded = workspace
            .pages
            .get(&self.source)
            .and_then(|page| page.find_block(|b| b.id == self.block))
            .and_then(|b| match b.kind {
                BlockKind::PageEmbed { page } => page,
                _ => None,
            });
        let query = self.query.trim().to_lowercase();
        let mut results = Vec::new();
        for page in workspace.pages.values() {
            if page.id == self.source
                || Some(page.id) == embedded
                || page.locked
                || hidden.contains(&page.id)
            {
                continue;
            }
            let mut path = workspace.ancestors(page.id);
            path.reverse();
            let root = path.first().copied().unwrap_or(page.id);
            let db = workspace
                .collections
                .values()
                .find(|db| db.records.contains_key(&root));
            let label = db
                .map(database_title)
                .into_iter()
                .chain(path.iter().map(|id| workspace.item_name(*id).to_owned()))
                .chain(std::iter::once(page.display_title().to_owned()))
                .collect::<Vec<_>>()
                .join("  /  ");
            if label.to_lowercase().contains(&query) {
                results.push((page.id, label));
            }
        }
        results.sort_by_cached_key(|(id, label)| {
            (
                !workspace.pages[id]
                    .display_title()
                    .to_lowercase()
                    .starts_with(&query),
                label.to_lowercase(),
            )
        });
        results
    }
}

impl Notebook {
    pub(super) fn move_block_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.move_block.take() else {
            return;
        };
        let id = egui::Id::unique("move-block");
        let mut open = true;
        let mut destination = None;
        let result = egui::Modal::new(id)
            .frame(dialog::frame())
            .backdrop_color(egui::Color32::from_black_alpha(144))
            .show(ctx, |ui| {
                ui.set_width(dialog::available(ctx).x.clamp(180.0, 508.0));
                dialog::form_style(ui);
                dialog::heading(
                    ui,
                    "Move block to page",
                    theme::icon(ui, Icon::FolderInput, 18.0).tint(theme::palette().accent),
                    &mut open,
                );
                let entry = id.with("query");
                ui.memory_mut(|m| {
                    m.request_focus(entry);
                    m.move_focus(egui::FocusDirection::None);
                });
                let (up, down, enter) = ui.input_mut(|i| {
                    (
                        i.consume_key(Modifiers::NONE, Key::ArrowUp),
                        i.consume_key(Modifiers::NONE, Key::ArrowDown),
                        i.consume_key(Modifiers::NONE, Key::Enter),
                    )
                });
                let changed = ui
                    .add(
                        theme::search_field(&mut state.query, "Find an unlocked page…")
                            .id(entry)
                            .desired_width(ui.available_width()),
                    )
                    .changed();
                if changed {
                    state.selected = 0;
                    state.error = None;
                }
                let choices = state.destinations(&self.workspace);
                if up {
                    state.selected = state.selected.saturating_sub(1);
                }
                if down {
                    state.selected += 1;
                }
                state.selected = state.selected.min(choices.len().saturating_sub(1));
                if enter {
                    destination = choices.get(state.selected).map(|choice| choice.0);
                }
                ui.separator();
                let height = (ctx.content_rect().height() - 215.0).clamp(65.0, 290.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if choices.is_empty() {
                            ui.weak("No matching unlocked pages.");
                        }
                        for (at, (page, label)) in choices.iter().enumerate() {
                            let target = &self.workspace.pages[page];
                            let icon = page_icons::image(
                                ui,
                                target.icon.as_deref(),
                                if target.mind_map.is_some() {
                                    mind_map::ICON
                                } else {
                                    Icon::FileText
                                },
                                16.0,
                                theme::palette().muted,
                            );
                            let selected = state.selected == at;
                            let row = ui
                                .push_id(*page, |ui| dialog::image_row(ui, icon, label, selected))
                                .inner;
                            if selected && (changed || up || down) {
                                row.scroll_to_me(None);
                            }
                            if row.clicked() {
                                destination = Some(*page);
                            }
                        }
                    });
                if let Some(message) = &state.error {
                    ui.colored_label(ui.visuals().error_fg_color, message);
                }
            });
        if !open || result.should_close() {
            return;
        }
        if let Some(target) = destination {
            match crate::editor::move_block(&mut self.workspace, state.source, state.block, target)
            {
                Ok(()) => {
                    self.navigate(Route::Page(target));
                    if let Some(page) = self.workspace.pages.get_mut(&target) {
                        self.tabs.current_mut().reveal_block(page, state.block);
                    }
                    return;
                }
                Err(err) => state.error = Some(err.to_string()),
            }
        }
        self.move_block = Some(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_include_paths_and_exclude_unavailable_pages() {
        let mut w = Workspace::default();
        let owner = w.add_page("Draft", None);
        let folder = w.add_page("Research", None);
        let target = w.add_page("Reading", Some(folder));
        let locked = w.add_page("Reading", None);
        let trash = w.add_page("Old", None);
        w.add_page("Reading", Some(trash));
        w.pages.get_mut(&locked).unwrap().locked = true;
        w.pages.get_mut(&trash).unwrap().trashed = true;
        let mut state = MoveBlock::new(owner, w.pages[&owner].blocks[0].id);
        assert_eq!(state.destinations(&w).len(), 2);
        state.query = "reading".into();
        assert_eq!(
            state.destinations(&w),
            vec![(target, "Research  /  Reading".to_owned())]
        );
        w.pages.get_mut(&owner).unwrap().blocks[0].kind =
            BlockKind::PageEmbed { page: Some(target) };
        assert!(state.destinations(&w).is_empty());
    }
}
