//! A bulk edit is a draft until the user explicitly applies or clears it.
//! Keep the field list and choices in the same popup, including relations.
use super::*;
use crate::dialog;

#[derive(Clone, Default)]
struct Draft {
    field: Option<Field>,
    text: String,
    checked: Option<bool>,
    ids: Vec<Id>,
    query: String,
    focus: bool,
}

impl Draft {
    fn new(field: Option<Field>) -> Self {
        Self {
            field,
            focus: true,
            ..Default::default()
        }
    }

    fn pick(&mut self, id: Id, single: bool) {
        if single {
            self.ids.clear();
        } else if self.ids.contains(&id) {
            self.ids.retain(|&other| other != id);
            return;
        }
        self.ids.push(id);
    }

    fn value(&self, kind: PropertyKind) -> Option<Value> {
        match kind {
            PropertyKind::Checkbox => self.checked.map(Value::Checkbox),
            PropertyKind::Select => self.ids.first().copied().map(Value::Select),
            PropertyKind::MultiSelect if !self.ids.is_empty() => {
                Some(Value::MultiSelect(self.ids.clone()))
            }
            PropertyKind::Relation if !self.ids.is_empty() => {
                Some(Value::Relation(self.ids.clone()))
            }
            _ if !self.text.is_empty() => Value::parse(kind, &self.text),
            _ => None,
        }
    }

    fn search(&mut self, ui: &mut Ui, hint: &str) -> bool {
        let response = ui.add(theme::search_field(&mut self.query, hint));
        self.focus_input(ui, &response);
        response.changed()
    }

    fn focus_input(&mut self, ui: &Ui, response: &egui::Response) {
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        remember_local_undo(ui, response);
    }
}

fn fields(db: &Collection) -> impl Iterator<Item = (Field, &str, Icon)> {
    std::iter::once((Field::Title, "Name", Icon::FileText)).chain(
        db.properties
            .iter()
            .filter(|p| !p.archived && !p.kind.is_read_only() && p.kind != PropertyKind::Files)
            .map(|p| {
                let name = if p.name.trim().is_empty() {
                    "Untitled"
                } else {
                    &p.name
                };
                (Field::Property(p.id), name, property_icon(p))
            }),
    )
}

pub(super) fn show(
    ui: &mut Ui,
    trigger: &egui::Response,
    db: &Collection,
    pages: &BTreeMap<Id, Page>,
    targets: &RelationTargets,
    selection: &[Id],
    suggested: Option<Field>,
) -> Option<(Field, Option<Value>)> {
    if selection.is_empty() {
        return None;
    }
    let state = trigger.id.with("bulk-draft");
    let mut edit = None;
    let popup = egui::Popup::menu(trigger)
        .style(menu::style)
        .gap(5.0)
        .frame(Frame::popup(ui.style()).inner_margin(9).corner_radius(9))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let key = state.with((db.id, selection, suggested));
            let stored = ui.data(|d| d.get_temp::<(egui::Id, Draft)>(state));
            let mut draft = match stored {
                Some((previous, draft)) if previous == key && !trigger.clicked() => draft,
                _ => Draft::new(suggested),
            };
            ui.set_width((ui.ctx().content_rect().width() - 36.0).clamp(208.0, 284.0));
            ui.visuals_mut().text_edit_bg_color = Some(theme::palette().paper);
            ui.spacing_mut().item_spacing.y = 5.0;
            ui.horizontal(|ui| {
                dialog::section(ui, &format!("Edit {}", tools::count_label(selection.len())));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if dialog::icon_button(ui, Icon::X, "Cancel", true).clicked() {
                        ui.close();
                    }
                });
            });
            let height = (ui.ctx().content_rect().height() - 216.0).clamp(65.0, 190.0);
            if let Some((field, name, icon)) = fields(db).find(|(f, _, _)| Some(*f) == draft.field)
            {
                let button = Button::new((
                    theme::icon(ui, icon, 15.0).tint(theme::palette().muted),
                    RichText::new(name).size(14.0),
                    Atom::grow(),
                    theme::icon(ui, Icon::ChevronDown, 15.0).tint(theme::palette().muted),
                ))
                .fill(theme::palette().control)
                .truncate();
                if ui.add(button).on_hover_text("Change property").clicked() {
                    draft = Draft::new(None);
                } else {
                    let property = match field {
                        Field::Title => None,
                        Field::Property(id) => db.property(id),
                    };
                    let kind = property.map_or(PropertyKind::Text, |p| p.kind);
                    ui.push_id((key, field), |ui| match kind {
                        PropertyKind::Checkbox => dialog::segmented(
                            ui,
                            &mut draft.checked,
                            &[
                                (Some(true), "Checked", Some(Icon::Check)),
                                (Some(false), "Unchecked", None),
                            ],
                        ),
                        PropertyKind::Select
                        | PropertyKind::MultiSelect
                        | PropertyKind::Relation => {
                            choices(
                                ui,
                                &mut draft,
                                property.unwrap(),
                                pages,
                                targets,
                                selection,
                                height,
                            );
                        }
                        _ => {
                            let hint = match kind {
                                PropertyKind::Number => "Enter a number",
                                PropertyKind::Date => "YYYY-MM-DD",
                                PropertyKind::Url => "https://…",
                                _ => "Enter a new value",
                            };
                            let response = ui
                                .add(theme::search_field(&mut draft.text, hint))
                                .accessible_name(name);
                            draft.focus_input(ui, &response);
                            if !draft.text.is_empty() && draft.value(kind).is_none() {
                                let message = match kind {
                                    PropertyKind::Date => "Use a valid date in YYYY-MM-DD format.",
                                    PropertyKind::Url => "Use an HTTP or HTTPS URL.",
                                    _ => "Enter a valid number.",
                                };
                                ui.colored_label(theme::palette().danger, message);
                            }
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                Button::new((
                                    theme::icon(ui, Icon::Eraser, 15.0)
                                        .tint(theme::palette().muted),
                                    "Clear values",
                                ))
                                .frame_when_inactive(false),
                            )
                            .clicked()
                        {
                            edit = Some((field, None));
                            ui.close();
                        }
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            let value = draft.value(kind);
                            if ui
                                .add_enabled_ui(value.is_some(), |ui| dialog::primary(ui, "Apply"))
                                .inner
                                .clicked()
                            {
                                edit = Some((field, value));
                                ui.close();
                            }
                        });
                    });
                }
            } else {
                draft.field = None;
                let reset = fields(db).count() > 6 && draft.search(ui, "Find a property");
                let needle = draft.query.trim().to_lowercase();
                list(height, reset).show(ui, |ui| {
                    let mut any = false;
                    for (field, name, icon) in
                        fields(db).filter(|(_, name, _)| name.to_lowercase().contains(&needle))
                    {
                        any = true;
                        if menu::action(ui, icon, name).clicked() {
                            draft = Draft::new(Some(field));
                        }
                    }
                    if !any {
                        ui.weak("No matching properties");
                    }
                });
            }
            ui.data_mut(|d| d.insert_temp(state, (key, draft)));
        });
    if popup.is_none_or(|p| p.response.should_close()) {
        ui.data_mut(|d| d.remove::<(egui::Id, Draft)>(state));
    }
    edit
}

fn list(height: f32, reset: bool) -> ScrollArea {
    let list = ScrollArea::vertical()
        .max_height(height)
        .auto_shrink([false, true]);
    if reset {
        list.vertical_scroll_offset(0.0)
    } else {
        list
    }
}

fn choices(
    ui: &mut Ui,
    draft: &mut Draft,
    property: &Property,
    pages: &BTreeMap<Id, Page>,
    targets: &RelationTargets,
    selection: &[Id],
    height: f32,
) {
    let relation = property.kind == PropertyKind::Relation;
    let single = property.kind == PropertyKind::Select;
    if !single {
        let item = if relation { "links" } else { "tags" };
        ui.label(
            RichText::new(format!("Replace {item}  ·  {} selected", draft.ids.len()))
                .size(13.0)
                .color(theme::palette().muted),
        );
    }
    let reset = if relation {
        draft.search(ui, "Find a record")
    } else {
        property.options.len() > 6 && draft.search(ui, "Find an option")
    };
    let needle = draft.query.trim().to_lowercase();
    let matches = |text: &str| text.to_lowercase().contains(&needle);
    ui.spacing_mut().item_spacing.y = 2.0;
    if relation {
        let selected: std::collections::BTreeSet<_> = selection.iter().copied().collect();
        let mut records: Vec<_> = property
            .relation_target
            .into_iter()
            .flat_map(|id| targets.records(id))
            .filter(|&&id| !selected.contains(&id) && !targets.is_hidden(id))
            .filter_map(|id| pages.get(id))
            .filter(|p| matches(p.display_title()))
            .collect();
        records.sort_by_cached_key(|p| p.display_title().to_lowercase());
        if records.is_empty() {
            ui.weak("No matching records");
        }
        list(height, reset).show_rows(ui, 30.0, records.len(), |ui, range| {
            for page in &records[range] {
                let icon = crate::page_icons::image(
                    ui,
                    page.icon.as_deref(),
                    Icon::FileText,
                    15.0,
                    theme::palette().muted,
                );
                let label = page.display_title();
                if menu::option(ui, draft.ids.contains(&page.id), (icon, label), label).clicked() {
                    draft.pick(page.id, false);
                }
            }
        });
    } else {
        list(height, reset).show(ui, |ui| {
            let mut any = false;
            for choice in property.options.iter().filter(|c| matches(&c.name)) {
                any = true;
                let marker = dot(choice_colors(Some(choice)).0, 15.0);
                if menu::option(
                    ui,
                    draft.ids.contains(&choice.id),
                    (marker, choice.name.as_str()),
                    &choice.name,
                )
                .clicked()
                {
                    draft.pick(choice.id, single);
                }
            }
            if !any {
                ui.weak("No matching options");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2};

    #[test]
    fn empty_is_not_false_and_bad_input_never_becomes_a_clear() {
        let mut draft = Draft::default();
        assert_eq!(draft.value(PropertyKind::Checkbox), None);
        draft.checked = Some(false);
        assert_eq!(
            draft.value(PropertyKind::Checkbox),
            Some(Value::Checkbox(false))
        );
        for (kind, text) in [
            (PropertyKind::Number, "NaN"),
            (PropertyKind::Date, "2026-02-31"),
            (PropertyKind::Url, "file:///tmp"),
        ] {
            draft.text = text.into();
            assert_eq!(draft.value(kind), None);
        }
    }

    #[test]
    fn field_list_includes_hidden_but_not_computed_or_archived_properties() {
        let mut db = Collection::new("Projects");
        let status = db.properties[0].id;
        db.views[0].columns.clear();
        db.add_property("Estimated", PropertyKind::Formula);
        db.add_property("Spent", PropertyKind::Rollup);
        db.add_property("Old", PropertyKind::Text);
        db.properties.last_mut().unwrap().archived = true;
        assert_eq!(
            fields(&db).map(|(f, _, _)| f).collect::<Vec<_>>(),
            [Field::Title, Field::Property(status)],
        );
    }

    #[test]
    fn property_and_multiple_tag_clicks_only_commit_on_apply() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut w = Workspace::default();
        let mut db = Collection::new("Projects");
        let tags = db.add_property("Tags", PropertyKind::MultiSelect);
        let a = Choice::new("Home");
        let b = Choice::new("Work");
        let ids = vec![a.id, b.id];
        db.properties.last_mut().unwrap().options = vec![a, b];
        let rows = ["One", "Two"].map(|name| db.add_record(&mut w.pages, name));
        let targets = RelationTargets::from_workspace(&w, db.id);
        let frame = |events| {
            let mut result = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let button = ui.button("Bulk edit");
                    if let Some(edit) = show(ui, &button, &db, &w.pages, &targets, &rows, None) {
                        result = Some(edit);
                    }
                },
            );
            let mut labels = BTreeMap::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    labels.insert(
                        text.galley.job.text.clone(),
                        text.pos + text.galley.size() * 0.5,
                    );
                }
            }
            output.drop_without_applying_deltas();
            (labels, result)
        };
        let click = |pos: Pos2| {
            let event = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            assert!(
                frame(vec![Event::PointerMoved(pos), event(true)])
                    .1
                    .is_none()
            );
            let result = frame(vec![event(false)]).1;
            (frame(vec![]).0, result)
        };
        let (mut labels, _) = frame(vec![]);
        for name in ["Bulk edit", "Tags", "Home", "Work"] {
            let (next, change) = click(labels[name]);
            assert!(change.is_none());
            labels = next;
        }
        assert_eq!(
            click(labels["Apply"]).1,
            Some((Field::Property(tags), Some(Value::MultiSelect(ids))))
        );
    }
}
