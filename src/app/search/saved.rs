//! Only named queries are saved. Running a saved search always uses current data.
use super::*;
use crate::model::{SavedSearch, new_id};

pub(super) struct Form {
    completion: completion::Completion,
    id: Option<Id>,
    item: SavedSearch,
    focus: bool,
    deleting: bool,
    error: Option<String>,
}

pub(super) enum Action {
    Run(String),
    Edit(Form),
}

impl Form {
    pub(super) fn new(w: &Workspace, query: &str) -> Self {
        if let Some((&id, item)) = w.library.searches.iter().find(|(_, s)| s.query == query) {
            return Self::edit(id, item);
        }
        Self {
            completion: Default::default(),
            id: None,
            item: SavedSearch {
                name: query.chars().take(60).collect(),
                query: query.to_owned(),
            },
            focus: true,
            deleting: false,
            error: None,
        }
    }

    fn edit(id: Id, item: &SavedSearch) -> Self {
        Self {
            completion: Default::default(),
            id: Some(id),
            item: item.clone(),
            focus: true,
            deleting: false,
            error: None,
        }
    }

    fn apply(&self, w: &mut Workspace) -> Result<Option<String>> {
        let searches = &mut w.library.searches;
        if let Some(id) = self.id {
            anyhow::ensure!(searches.contains_key(&id), "This search was removed.");
            if self.deleting {
                searches.remove(&id);
                return Ok(None);
            }
        }
        let name = self.item.name.trim();
        let query = self.item.query.trim();
        anyhow::ensure!(!name.is_empty(), "Name this search.");
        anyhow::ensure!(!query.is_empty(), "Enter some text or a filter.");
        query::Query::parse(query)?;
        anyhow::ensure!(
            searches.iter().all(|(&id, item)| Some(id) == self.id
                || item.name.to_lowercase() != name.to_lowercase()),
            "This name is already in use."
        );
        searches.insert(
            self.id.unwrap_or_else(new_id),
            SavedSearch {
                name: name.into(),
                query: query.into(),
            },
        );
        Ok(Some(query.into()))
    }

    pub(super) fn show(&mut self, ui: &mut Ui, w: &mut Workspace) -> Option<Option<String>> {
        let mut cancel = false;
        let mut submit = false;
        Frame::new().inner_margin(16).show(ui, |ui| {
            dialog::popup_style(ui);
            if theme::touch(ui.ctx()) {
                ui.spacing_mut().interact_size.y = dialog::TOUCH_SIZE;
            }
            let title = if self.deleting {
                "Delete saved search?"
            } else if self.id.is_some() {
                "Edit saved search"
            } else {
                "Save search"
            };
            let mut open = true;
            dialog::heading(
                ui,
                title,
                theme::icon(ui, Icon::Glyph("bookmark"), 18.).tint(theme::palette().accent),
                &mut open,
            );
            cancel = !open;
            ui.separator();
            if self.deleting {
                let name = self
                    .id
                    .and_then(|id| w.library.searches.get(&id))
                    .map_or("", |item| &item.name);
                ui.add(
                    egui::Label::new(format!(
                        "Remove “{name}” from saved searches? Your pages will stay unchanged."
                    ))
                    .wrap(),
                );
            } else {
                let query_id = ui.make_persistent_id("saved-query");
                if !ui.memory(|m| m.has_focus(query_id)) {
                    submit = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                }
                ui.label(
                    RichText::new("Name")
                        .color(theme::palette().muted)
                        .size(13.),
                );
                let name = ui
                    .add(
                        theme::search_field(&mut self.item.name, "Name your search")
                            .desired_width(f32::INFINITY)
                            .char_limit(96),
                    )
                    .accessible_name("Saved search name");
                if std::mem::take(&mut self.focus) {
                    egui::text_edit::TextEditState::default().store(ui.ctx(), query_id);
                    name.request_focus();
                    let mut state = egui::text_edit::TextEditState::default();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(self.item.name.chars().count()),
                        )));
                    state.store(ui.ctx(), name.id);
                }
                ui.label(
                    RichText::new("Query")
                        .color(theme::palette().muted)
                        .size(13.),
                );
                let query = Frame::new()
                    .fill(theme::palette().paper)
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(7, 3))
                    .stroke(Stroke::new(1., theme::palette().line))
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        self.completion
                            .field(ui, w, &mut self.item.query, query_id, width)
                    })
                    .inner;
                submit |= query.enter.is_some();
                if name.changed() || query.changed {
                    self.error = None;
                }
            }
            if let Some(error) = &self.error {
                ui.colored_label(theme::palette().danger, error);
            }
            ui.add_space(5.);
            ui.horizontal(|ui| {
                if self.id.is_some() && !self.deleting && dialog::danger(ui, "Delete…").clicked()
                {
                    self.deleting = true;
                    self.error = None;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    submit |= if self.deleting {
                        dialog::danger(ui, "Delete search").clicked()
                    } else {
                        dialog::primary(ui, "Save").clicked()
                    };
                    cancel |= ui.button("Cancel").clicked();
                });
            });
        });
        if cancel || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.deleting {
                self.deleting = false;
                return None;
            }
            return Some(None);
        }
        if submit {
            match self.apply(w) {
                Ok(next) => return Some(next),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        None
    }
}

pub(super) fn menu(ui: &mut Ui, w: &Workspace) -> Option<Action> {
    let mut rows: Vec<_> = w.library.searches.iter().collect();
    rows.sort_by_cached_key(|(_, s)| s.name.to_lowercase());
    let mut action = None;
    ui.set_width(ui.ctx().content_rect().width().clamp(165., 332.) - 20.);
    if rows.is_empty() {
        ui.add_space(4.);
        ui.label(RichText::new("No saved searches").font(bold(14.)));
        let help = if theme::touch(ui.ctx()) {
            "Enter a query, then tap the bookmark with a plus sign."
        } else {
            "Enter a query, then choose Save or press Ctrl+S."
        };
        ui.add(egui::Label::new(RichText::new(help).color(theme::palette().muted)).wrap());
        ui.add_space(4.);
    } else {
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 182.).clamp(72., 310.))
            .show(ui, |ui| {
                for (&id, item) in rows {
                    ui.push_id(id, |ui| {
                        ui.horizontal(|ui| {
                            let edit_width = if theme::touch(ui.ctx()) {
                                dialog::TOUCH_SIZE + 8.
                            } else {
                                38.
                            };
                            let width = (ui.available_width() - edit_width).max(90.);
                            let (rect, run) =
                                ui.allocate_exact_size(vec2(width, 46.), Sense::click());
                            let run = run
                                .accessible_name(&item.name)
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if run.hovered() {
                                ui.painter().rect_filled(rect, 6, theme::palette().hover);
                            }
                            for (text, y, size, tint) in [
                                (&item.name, 5., 14.5, theme::palette().ink),
                                (&item.query, 24., 12.5, theme::palette().muted),
                            ] {
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    text.clone(),
                                    FontId::proportional(size),
                                    tint,
                                );
                                job.wrap = egui::text::TextWrapping::truncate_at_width(width - 16.);
                                let galley = ui.fonts_mut(|f| f.layout_job(job));
                                ui.painter().galley(rect.min + vec2(8., y), galley, tint);
                            }
                            if run.clicked() {
                                action = Some(Action::Run(item.query.clone()));
                            }
                            if dialog::touch_icon_button(
                                ui,
                                Icon::Glyph("pencil"),
                                "Edit saved search",
                                true,
                            )
                            .clicked()
                            {
                                action = Some(Action::Edit(Form::edit(id, item)));
                            }
                        });
                    });
                }
            });
    }
    if action.is_some() {
        ui.close();
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_queries_round_trip_are_unique_and_do_not_cache_results() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("saved.sqlite3");
        let (mut store, empty, _) = Store::open(&file)?;
        let mut w = empty.clone();
        let mut form = Form::new(&w, "type:task is:open");
        form.item.name = "Follow up".into();
        form.apply(&mut w)?;
        let mut other = Form::new(&w, "type:heading");
        other.item.name = "follow UP".into();
        assert!(other.apply(&mut w).is_err());
        store.save(&empty, &w, None)?;
        let mut fresh = Store::open(&file)?.1;
        assert_eq!(w, fresh);
        let mut edit = Form::new(&fresh, "type:task is:open");
        edit.item.name = "Done".into();
        edit.item.query = "is:done".into();
        edit.apply(&mut fresh)?;
        assert_eq!(fresh.library.searches.len(), 1);
        store.save(&w, &fresh, None)?;
        let mut after = Store::open(&file)?.1;
        assert_eq!(after, fresh);
        edit.deleting = true;
        edit.apply(&mut after)?;
        store.save(&fresh, &after, None)?;
        assert!(Store::open(&file)?.1.library.searches.is_empty());
        Ok(())
    }
}
