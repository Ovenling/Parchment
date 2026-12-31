use super::*;
use crate::dialog;

#[derive(Clone)]
struct Draft {
    state: Comparison,
    search: String,
}

pub(super) fn show(ui: &Ui, state: &mut Comparison, w: &Workspace, open: bool) {
    let id = ui.make_persistent_id("compare-picker");
    type Drafts = egui::cache::FramePublisher<egui::Id, Draft>;
    let mut draft = if open {
        let mut state = state.clone();
        if state.database.is_none() {
            let mut databases = w.collections.keys().copied().filter(|&id| !w.is_hidden(id));
            if let Some(db) = databases.next()
                && databases.next().is_none()
            {
                state.database = Some(db);
            }
        }
        Draft {
            state,
            search: String::new(),
        }
    } else if let Some(draft) = ui.memory_mut(|m| m.caches.cache::<Drafts>().get(&id).cloned()) {
        draft
    } else {
        return;
    };
    let mut visible = true;
    let mut apply = false;
    let response = egui::Modal::new(id)
        .frame(dialog::adaptive_frame(ui.ctx()))
        .show(ui.ctx(), |ui| {
            let available = dialog::adaptive_available(ui.ctx());
            ui.set_width(available.x.clamp(152., 480.));
            dialog::adaptive_form_style(ui);
            dialog::heading(
                ui,
                "Choose records",
                theme::icon(ui, Kind::RecordComparison.icon(), 18.).tint(theme::palette().accent),
                &mut visible,
            );
            ui.separator();
            let current = draft.state.database;
            let db = current
                .filter(|&id| !w.is_hidden(id))
                .and_then(|id| w.collections.get(&id));
            let mut next = current;
            menu::combo("database")
                .selected_text(db.map_or("Choose database…", |db| db.name.as_str()))
                .width(ui.available_width())
                .truncate()
                .show_ui(ui, |ui| {
                    menu::prepare_combo(ui);
                    let mut entries: Vec<_> = w
                        .collections
                        .values()
                        .filter(|db| !w.is_hidden(db.id))
                        .collect();
                    entries.sort_by_cached_key(|db| db.name.to_lowercase());
                    if entries.is_empty() {
                        ui.weak("Create a database first.");
                    }
                    for db in entries {
                        if menu::choice(ui, current == Some(db.id), &db.name).clicked() {
                            next = Some(db.id);
                        }
                    }
                })
                .response
                .accessible_name("Comparison database");
            if next != current {
                draft.state.database = next;
                draft.state.records.clear();
                draft.search.clear();
            }
            let mut count = 0;
            if let Some(db) = db.filter(|_| current == next) {
                let field = ui
                    .add(
                        theme::search_field(&mut draft.search, "Find records")
                            .desired_width(ui.available_width()),
                    )
                    .accessible_name("Find records");
                if open && !theme::touch(ui.ctx()) {
                    field.request_focus();
                }
                let hidden = w.hidden_pages();
                let selected = &mut draft.state.records;
                let lookup = |id: &Id| {
                    w.pages
                        .get(id)
                        .filter(|_| db.records.contains_key(id) && !hidden.contains(id))
                };
                count = selected.iter().filter_map(lookup).count();
                let q = draft.search.trim().to_lowercase();
                let mut choices: Vec<_> = db
                    .records
                    .keys()
                    .filter_map(lookup)
                    .filter(|p| {
                        !selected.contains(&p.id) && p.display_title().to_lowercase().contains(&q)
                    })
                    .collect();
                choices.sort_by_cached_key(|p| p.display_title().to_lowercase());
                let chosen: Vec<_> = selected
                    .iter()
                    .enumerate()
                    .filter_map(|(i, id)| {
                        let name = lookup(id).map_or("Unavailable record", Page::display_title);
                        name.to_lowercase()
                            .contains(&q)
                            .then_some((Some(i), *id, name))
                    })
                    .chain(choices.iter().map(|p| (None, p.id, p.display_title())))
                    .collect();
                let height = if theme::touch(ui.ctx()) { 42. } else { 32. };
                let list_height = (available.y - 204.).clamp(44., 340.);
                if chosen.is_empty() {
                    ui.weak("No matching records.");
                }
                ScrollArea::vertical()
                    .id_salt("records")
                    .auto_shrink([false, true])
                    .max_height(list_height)
                    .show_rows(ui, height, chosen.len(), |ui, rows| {
                        for row in rows {
                            let (at, id, title) = chosen[row];
                            ui.push_id(id, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.;
                                    let width = (ui.available_width()
                                        - if at.is_some() { 64. } else { 0. })
                                    .max(1.);
                                    let check = if at.is_some() {
                                        Icon::CheckSquare
                                    } else {
                                        Icon::Glyph("square")
                                    };
                                    let tint = if at.is_some() {
                                        theme::palette().accent
                                    } else {
                                        theme::palette().muted
                                    };
                                    let button = Button::new((
                                        theme::icon(ui, check, 16.).tint(tint),
                                        title,
                                        egui::Atom::grow(),
                                    ))
                                    .selected(at.is_some())
                                    .frame_when_inactive(false)
                                    .truncate();
                                    if ui
                                        .add_sized([width, height], button)
                                        .accessible_name(format!("Select {title}"))
                                        .on_hover_text(title)
                                        .clicked()
                                    {
                                        if let Some(i) = at {
                                            selected.remove(i);
                                        } else {
                                            selected.push(id);
                                        }
                                    }
                                    if let Some(i) = at {
                                        if tool(ui, Icon::ArrowUp, "Move earlier", false, i > 0)
                                            .clicked()
                                        {
                                            selected.swap(i, i - 1);
                                        }
                                        if tool(
                                            ui,
                                            Icon::ArrowDown,
                                            "Move later",
                                            false,
                                            i + 1 < selected.len(),
                                        )
                                        .clicked()
                                        {
                                            selected.swap(i, i + 1);
                                        }
                                    }
                                });
                            });
                        }
                    });
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.weak(format!("{count} selected"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    apply = ui
                        .add_enabled_ui(count >= 2, |ui| dialog::primary(ui, "Apply"))
                        .inner
                        .clicked();
                    if ui.button("Cancel").clicked() {
                        visible = false;
                    }
                });
            });
        });
    if apply {
        *state = draft.state;
    } else if visible && !response.should_close() {
        ui.memory_mut(|m| m.caches.cache::<Drafts>().set(id, draft));
    }
}
