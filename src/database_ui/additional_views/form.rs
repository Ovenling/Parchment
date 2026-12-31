//! A form lives only in pane-local UI state until the entire record is valid.
//! A new token binds every pending system picker to the unsaved submission.
use super::*;
use crate::{attachments::Placement, database::valid_property_value, model::Attachment};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;

#[derive(Clone)]
struct Draft {
    token: Id,
    title: String,
    input: BTreeMap<Id, String>,
    values: BTreeMap<Id, Option<Value>>,
    message: Option<String>,
    submitted: Option<Id>,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            token: new_id(),
            title: String::new(),
            input: BTreeMap::new(),
            values: BTreeMap::new(),
            message: None,
            submitted: None,
        }
    }
}

pub(crate) fn append_form_files(
    ctx: &egui::Context,
    key: egui::Id,
    token: Id,
    field: Id,
    files: Vec<Arc<Attachment>>,
) -> Result<()> {
    ctx.data_mut(|d| {
        let mut draft = d
            .get_temp::<Draft>(key)
            .filter(|f| f.token == token)
            .context("The form has been cleared or submitted")?;
        let Value::Files(current) = draft
            .values
            .entry(field)
            .or_default()
            .get_or_insert_with(|| Value::Files(Vec::new()))
        else {
            anyhow::bail!("The field type changed")
        };
        current.extend(files);
        draft.input.remove(&field);
        d.insert_temp(key, draft);
        Ok(())
    })
}

impl Draft {
    fn submit(
        &self,
        db: &mut Collection,
        pages: &mut BTreeMap<Id, Page>,
        view: &View,
        targets: &RelationTargets,
    ) -> Result<Id> {
        ensure!(
            !view.visual.form_require_name || !self.title.trim().is_empty(),
            "Enter a record name"
        );
        let mut values = db.record_defaults(view);
        for p in visible_properties(db, view)
            .into_iter()
            .filter(|p| !p.kind.is_read_only())
        {
            let next = if let Some(raw) = self.input.get(&p.id) {
                if raw.trim().is_empty() {
                    None
                } else {
                    Some(Value::parse(p.kind, raw).with_context(|| {
                        format!(
                            "Enter a valid {} for {}",
                            p.kind.label().to_lowercase(),
                            p.name
                        )
                    })?)
                }
            } else if let Some(v) = self.values.get(&p.id) {
                v.clone()
            } else {
                continue;
            };
            if let Some(value) = &next {
                ensure!(
                    valid_property_value(p, value),
                    "Check the value of {}",
                    p.name
                );
                if let Value::Relation(ids) = value {
                    let available =
                        targets.records(p.relation_target.context("Missing relation target")?);
                    ensure!(
                        ids.iter()
                            .all(|id| available.contains(id) && !targets.is_hidden(*id)),
                        "Check the linked records in {}",
                        p.name
                    );
                }
            }
            store_value(&mut values, p.id, next);
        }
        let id = db.add_record(pages, self.title.trim());
        db.records.get_mut(&id).unwrap().extend(values);
        Ok(id)
    }

    fn field(
        &mut self,
        ui: &mut Ui,
        key: egui::Id,
        p: &Property,
        default: Option<&Value>,
        context: RecordCellContext<'_>,
    ) {
        let width = ui.available_width();
        if matches!(
            p.kind,
            PropertyKind::Text | PropertyKind::Number | PropertyKind::Url
        ) {
            let mut text = self
                .input
                .get(&p.id)
                .cloned()
                .unwrap_or_else(|| default.map_or_else(String::new, |v| v.display(&[])));
            let hint = match p.kind {
                PropertyKind::Url => "https://…",
                PropertyKind::Number => "Enter a number",
                _ => "Add text",
            };
            let field = ui
                .add(theme::search_field(&mut text, hint).margin(egui::Margin::symmetric(8, 6)))
                .accessible_name(&p.name);
            remember_local_undo(ui, &field);
            if field.changed() {
                self.values.remove(&p.id);
                self.input.insert(p.id, text);
                self.message = None;
            }
            return;
        }
        let old = self.values.get(&p.id).map_or(default, Option::as_ref);
        let change = if p.kind == PropertyKind::Files {
            files::picker(ui, old, width, self.token, Placement::Form(key, p.id))
        } else {
            let mut cells = Cells::new();
            store_value(&mut cells, p.id, old.cloned());
            cell(ui, p, &mut cells, width, CellLayout::Form, context);
            (cells.get(&p.id) != old).then(|| cells.remove(&p.id))
        };
        if let Some(next) = change {
            self.input.remove(&p.id);
            self.values.insert(p.id, next);
            self.message = None;
        }
    }
}

pub(in crate::database_ui) fn form(
    ui: &mut Ui,
    view: &View,
    db: &mut Collection,
    pages: &mut BTreeMap<Id, Page>,
    targets: &RelationTargets,
    rows: ViewRows<'_>,
    height: f32,
) -> RecordSelection {
    let key = ui.make_persistent_id("record-form");
    let mut draft = ui.data(|d| d.get_temp::<Draft>(key)).unwrap_or_default();
    let mut selection = RecordSelection::default();
    let mut submit = false;
    let mut cancel = false;
    let defaults = db.record_defaults(view);
    let context = RecordCellContext {
        collection: db.id,
        current: draft.token,
        pages,
        targets,
        computed: rows.computed,
    };
    ScrollArea::vertical()
        .max_height(height)
        .min_scrolled_height(88.)
        .id_salt(("form-body", draft.token))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let width = ui.available_width().min(576.);
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(width, 0.),
                    egui::Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 6.;
                        ui.horizontal(|ui| {
                            ui.add(
                                theme::icon(ui, Icon::Glyph("form"), 17.)
                                    .tint(theme::palette().accent),
                            );
                            ui.label(RichText::new("New record").font(bold(16.)));
                            ui.weak(tools::count_label(rows.ids.len()));
                        });
                        if let Some(created) = draft
                            .submitted
                            .filter(|id| db.records.contains_key(id) && !targets.is_hidden(*id))
                        {
                            selection.activate(&ui.link("Record created · Open"), created);
                        }
                        ui.add_space(4.);
                        let name = if view.visual.form_require_name {
                            format!("{} *", title_label(view))
                        } else {
                            title_label(view).to_owned()
                        };
                        ui.label(
                            RichText::new(&name)
                                .size(13.)
                                .color(theme::palette().nav_text),
                        );
                        let title = ui
                            .add(
                                theme::search_field(&mut draft.title, "Record name")
                                    .margin(egui::Margin::symmetric(8, 6)),
                            )
                            .accessible_name(&name);
                        remember_local_undo(ui, &title);
                        if title.changed() {
                            draft.message = None;
                        }
                        for p in visible_properties(db, view)
                            .into_iter()
                            .filter(|p| !p.kind.is_read_only())
                        {
                            ui.add_space(3.);
                            ui.push_id((p.id, p.kind.label()), |ui| {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        theme::icon(ui, property_icon(p), 14.)
                                            .tint(theme::palette().muted),
                                    );
                                    ui.add(
                                        Label::new(
                                            RichText::new(&p.name)
                                                .size(13.)
                                                .color(theme::palette().nav_text),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&p.name);
                                });
                                ui.horizontal(|ui| {
                                    draft.field(ui, key, p, defaults.get(&p.id), context)
                                });
                            });
                        }
                        if let Some(message) = &draft.message {
                            ui.colored_label(theme::palette().danger, message);
                        }
                        ui.add_space(4.);
                        ui.horizontal_wrapped(|ui| {
                            submit = dialog::primary(ui, "Create record").clicked();
                            cancel = ui
                                .add(Button::new("Cancel").frame_when_inactive(false))
                                .clicked();
                        });
                    },
                );
            });
        });
    if cancel {
        draft = Draft::default();
    } else if submit {
        match draft.submit(db, pages, view, targets) {
            Ok(created) => {
                draft = Draft {
                    submitted: Some(created),
                    ..Default::default()
                };
                if view.visual.form_open_record {
                    selection.open = Some(created);
                }
            }
            Err(e) => draft.message = Some(e.to_string()),
        }
    }
    ui.data_mut(|d| d.insert_temp(key, draft));
    selection
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_discards_text_and_create_commits_one_record() {
        use egui::{Event, Pos2};
        let mut db = Collection::new("Requests");
        let mut pages = BTreeMap::new();
        db.add_view("New", Layout::Form);
        let mut view = db.views.last().unwrap().clone();
        view.visual.form_require_name = true;
        view.visual.form_open_record = true;
        let targets = RelationTargets::from_workspace(&Workspace::default(), db.id);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut frame = |events| {
            let mut opened = None;
            let mut draft_title = String::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(436.);
                    opened = form(
                        ui,
                        &view,
                        &mut db,
                        &mut pages,
                        &targets,
                        ViewRows {
                            ids: &[],
                            computed: &ComputedValues::default(),
                        },
                        520.,
                    )
                    .open;
                    let key = ui.make_persistent_id("record-form");
                    draft_title = ui.data(|d| d.get_temp::<Draft>(key)).unwrap().title;
                },
            );
            let mut labels = BTreeMap::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(t) = &shape.shape {
                    labels.insert(t.galley.job.text.clone(), t.pos + t.galley.size() * 0.5);
                }
            }
            output.drop_without_applying_deltas();
            (labels, opened, draft_title)
        };
        frame(vec![]);
        let initial = frame(vec![]).0;
        let mut click = |pos: Pos2, events| {
            let button = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos)]);
            frame(vec![button(true)]);
            let opened = frame(vec![button(false)]).1;
            frame(events);
            let (labels, _, title) = frame(vec![]);
            (labels, opened, title)
        };
        let (draft, _, title) = click(initial["Record name"], vec![Event::Text("Discard".into())]);
        assert_eq!(title, "Discard");
        let (cleared, opened, title) = click(draft["Cancel"], vec![]);
        assert!(opened.is_none() && title.is_empty() && cleared.contains_key("Record name"));
        let (draft, _, title) = click(cleared["Record name"], vec![Event::Text("Keep".into())]);
        assert_eq!(title, "Keep");
        let (_, opened, _) = click(draft["Create record"], vec![]);
        assert_eq!(db.records.len(), 1);
        assert_eq!(pages[&opened.unwrap()].title, "Keep");
    }

    #[test]
    fn draft_submission_checks_values_and_keeps_hidden_filter_defaults() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Orders");
        let status = db.properties[0].id;
        let status_value = Value::Select(db.properties[0].options[1].id);
        let qty = db.add_property("Quantity", PropertyKind::Number);
        let url = db.add_property("Link", PropertyKind::Url);
        let done = db.add_property("Paid", PropertyKind::Checkbox);
        db.add_view("Order form", Layout::Form);
        let mut view = db.views.last().unwrap().clone();
        view.visual.form_require_name = true;
        view.columns.retain(|&id| id != status);
        view.filters.push(Filter {
            field: Field::Property(status),
            op: Operator::Is,
            value: Some(status_value.clone()),
        });
        let targets = RelationTargets::from_workspace(&w, db.id);
        let mut draft = Draft::default();
        assert!(
            draft
                .submit(&mut db, &mut w.pages, &view, &targets)
                .is_err()
        );
        draft.title = "Desk lamp".into();
        draft.input.insert(qty, "12".into());
        draft.input.insert(url, "Invalid URL".into());
        draft.values.insert(done, Some(Value::Checkbox(true)));
        assert!(
            draft
                .submit(&mut db, &mut w.pages, &view, &targets)
                .is_err()
        );
        assert!(db.records.is_empty() && w.pages.is_empty());
        draft.input.insert(url, "https://example.org".into());
        let id = draft.submit(&mut db, &mut w.pages, &view, &targets)?;
        let cells = &db.records[&id];
        assert_eq!(w.pages[&id].title, "Desk lamp");
        assert_eq!(cells[&qty], Value::Number(12.));
        assert_eq!(cells[&done], Value::Checkbox(true));
        assert_eq!(cells[&status], status_value);
        assert_eq!(cells[&url], Value::Url("https://example.org".into()));
        w.collections.insert(db.id, db);
        w.validate()
    }

    #[test]
    fn late_file_after_cancel_cannot_leak_into_another_submission() -> Result<()> {
        let ctx = egui::Context::default();
        let key = egui::Id::unique("form");
        let draft = Draft::default();
        let token = draft.token;
        let file = Arc::new(Attachment {
            name: "report.csv".into(),
            bytes: vec![1, 2, 3].into(),
        });
        let field = new_id();
        ctx.data_mut(|d| d.insert_temp(key, draft));
        append_form_files(&ctx, key, token, field, vec![file.clone()])?;
        assert_eq!(
            ctx.data(|d| d.get_temp::<Draft>(key)).unwrap().values[&field],
            Some(Value::Files(vec![file.clone()]))
        );
        ctx.data_mut(|d| d.insert_temp(key, Draft::default()));
        assert!(append_form_files(&ctx, key, token, field, vec![file]).is_err());
        assert!(
            ctx.data(|d| d.get_temp::<Draft>(key))
                .unwrap()
                .values
                .is_empty()
        );
        Ok(())
    }
}
