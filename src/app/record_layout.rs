//! Record pages share their layout across views. Keep changes in a draft
//! until Apply so cancel and undo operate on the whole layout.
use super::*;

pub(super) struct LayoutEditor {
    db: Id,
    order: Vec<Id>,
    hidden: BTreeSet<Id>,
    two: bool,
    hide_empty: bool,
    related: bool,
}
impl LayoutEditor {
    fn new(db: &Collection) -> Self {
        let layout = &db.tracking.layout;
        Self {
            db: db.id,
            order: layout
                .ordered(&db.properties)
                .iter()
                .filter(|p| !p.archived)
                .map(|p| p.id)
                .collect(),
            hidden: db
                .properties
                .iter()
                .filter(|p| p.hidden_in_record)
                .map(|p| p.id)
                .collect(),
            two: layout.two_columns,
            hide_empty: layout.hide_empty,
            related: !layout.hide_related,
        }
    }

    fn apply(self, db: &mut Collection) {
        for p in &mut db.properties {
            if !p.archived {
                p.hidden_in_record = self.hidden.contains(&p.id);
            }
        }
        let state = &mut db.tracking.layout;
        state.order = self.order;
        state.two_columns = self.two;
        state.hide_empty = self.hide_empty;
        state.hide_related = !self.related;
    }

    fn edit(&mut self, ui: &mut Ui, db: &Collection) {
        ui.label(
            RichText::new(format!("Applies to every record in {}", db.name))
                .color(theme::palette().muted)
                .size(13.),
        );
        dialog::segmented(
            ui,
            &mut self.two,
            &[
                (false, "One column", Some(Icon::List)),
                (true, "Two columns", Some(Icon::Columns2)),
            ],
        );
        ui.weak("Narrow panes use one column.");
        ui.checkbox(&mut self.hide_empty, "Collapse empty properties");
        ui.checkbox(&mut self.related, "Show related records");
        ui.separator();
        dialog::section(ui, "Property order and visibility");
        let mut reorder = None;
        for (i, &id) in self.order.iter().enumerate() {
            let Some(property) = db.property(id) else {
                continue;
            };
            ui.push_id(id, |ui| {
                ui.horizontal(|ui| {
                    let mut visible = !self.hidden.contains(&id);
                    if theme::checkbox(ui, &mut visible)
                        .accessible_name(format!("Show {}", property.name))
                        .changed()
                    {
                        if visible {
                            self.hidden.remove(&id);
                        } else {
                            self.hidden.insert(id);
                        }
                    }
                    let width = (ui.available_width() - 78.).max(36.);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 28.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.add(
                                egui::Label::new(RichText::new(&property.name).color(if visible {
                                    theme::palette().ink
                                } else {
                                    theme::palette().muted
                                }))
                                .truncate(),
                            )
                            .on_hover_text(&property.name);
                        },
                    );
                    if dialog::icon_button(ui, Icon::ArrowUp, "Move up", i > 0).clicked() {
                        reorder = Some((i, i - 1));
                    }
                    if dialog::icon_button(
                        ui,
                        Icon::ArrowDown,
                        "Move down",
                        i + 1 < self.order.len(),
                    )
                    .clicked()
                    {
                        reorder = Some((i, i + 1));
                    }
                });
            });
        }
        if let Some((a, b)) = reorder {
            self.order.swap(a, b);
        }
    }
}

impl Notebook {
    pub(super) fn layout_item(&mut self, ui: &mut Ui, id: Id) {
        if menu::action(ui, Icon::Glyph("layout-panel-top"), "Record layout").clicked() {
            self.record_layout = self.workspace.collections.get(&id).map(LayoutEditor::new);
            ui.close();
        }
    }
    pub(super) fn layout_editor(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.record_layout.take() else {
            return;
        };
        let Some(db) = self.workspace.collections.get_mut(&draft.db) else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        let modal = egui::Modal::new(egui::Id::unique(("record-layout", db.id)))
            .frame(dialog::frame())
            .show(ctx, |ui| {
                ui.set_width(dialog::available(ctx).x.clamp(230., 472.));
                dialog::form_style(ui);
                dialog::heading(
                    ui,
                    "Record layout",
                    theme::icon(ui, Icon::Glyph("layout-panel-top"), 18.)
                        .tint(theme::palette().accent),
                    &mut open,
                );
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 150.).clamp(90., 540.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| draft.edit(ui, db));
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    apply = dialog::primary(ui, "Apply").clicked();
                    if ui.button("Cancel").clicked() {
                        open = false;
                    }
                    if ui.button("Reset").clicked() {
                        draft.order = db
                            .properties
                            .iter()
                            .filter(|p| !p.archived)
                            .map(|p| p.id)
                            .collect();
                        draft.hidden.clear();
                        draft.two = false;
                        draft.hide_empty = false;
                        draft.related = true;
                    }
                });
            });
        if apply {
            draft.apply(db);
        } else if open && !modal.should_close() {
            self.record_layout = Some(draft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::PropertyKind;
    #[test]
    fn hierarchy_and_record_layout_persist_and_remap() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Projects");
        let database = db.id;
        let status = db.properties[0].id;
        let priority = db.add_property("Priority", PropertyKind::Number);
        let parent = db.add_record(&mut w.pages, "Root");
        let child = db.add_record(&mut w.pages, "Leaf");
        assert!(db.set_parent_record(child, Some(parent)));
        assert!(!db.set_parent_record(parent, Some(child)));
        assert!(!db.set_parent_record(child, Some(database)));
        let mut edit = LayoutEditor::new(&db);
        edit.order.reverse();
        edit.two = true;
        edit.hide_empty = true;
        edit.related = false;
        edit.hidden.insert(status);
        edit.apply(&mut db);
        assert_eq!(db.tracking.layout.order, [priority, status]);
        w.collections.insert(database, db);
        let copy = w.duplicate(database, true)?;
        let db = &w.collections[&copy];
        assert!(
            db.tracking.layout.two_columns
                && db.tracking.layout.hide_empty
                && db.tracking.layout.hide_related
        );
        assert_eq!(
            db.tracking.layout.order,
            [db.properties[1].id, db.properties[0].id]
        );
        assert!(db.properties[0].hidden_in_record);
        let (&leaf, &root) = db.tracking.parents.first_key_value().unwrap();
        assert_ne!(leaf, child);
        assert_eq!(w.item_name(root), "Root");
        assert_eq!(w.item_name(leaf), "Leaf");
        let batch = w.duplicate_records(database, &[child, parent])?;
        assert_eq!(
            w.collections[&database].tracking.parents[&batch[0]],
            batch[1]
        );
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("records.sqlite3");
        Store::save_copy(&w, None, &path, None)?;
        let (_, mut saved, _) = Store::open(&path)?;
        assert_eq!(saved, w);
        saved.trash_records(database, &[parent])?;
        saved.delete_forever(Some(parent))?;
        assert!(
            !saved.collections[&database]
                .tracking
                .parents
                .contains_key(&child)
        );
        saved.delete_property(database, priority)?;
        assert_eq!(saved.collections[&database].tracking.layout.order, [status]);
        saved.validate()
    }
}
