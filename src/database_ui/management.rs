//! Saved view removal and creation of records from database-specific templates.
use super::*;
use crate::{dialog, model::Template};
use egui::vec2;

#[derive(Clone, Copy)]
pub(super) enum ToolbarAction {
    New,
    FromTemplate(Id),
    Delete(Id),
}

pub(super) fn create_button(
    ui: &mut Ui,
    embedded: bool,
    collection: Id,
    templates: &BTreeMap<Id, Template>,
) -> Option<ToolbarAction> {
    let compact = ui.available_width() < 300.0
        || ((embedded || theme::phone(ui.ctx())) && ui.available_width() < 360.0);
    let touch = theme::touch(ui.ctx());
    let height = if touch {
        TOUCH_TARGET
    } else if embedded {
        29.0
    } else {
        32.0
    };
    let mut corners = egui::CornerRadius::same(6);
    let spacing = ui.spacing().item_spacing.x;
    let mut action = None;
    // The toolbar lays out from right to left. Keep one-click blank creation
    // and only split the button when this database has record templates.
    let options = || {
        templates
            .iter()
            .filter(|(_, t)| t.record_collection() == Some(collection))
    };
    if options().next().is_some() {
        let mut right = corners;
        right.nw = 0;
        right.sw = 0;
        corners.ne = 0;
        corners.se = 0;
        ui.spacing_mut().item_spacing.x = 1.0;
        let button = Button::image(
            theme::icon(ui, Icon::ChevronDown, 14.0).tint(theme::palette().on_primary),
        )
        .min_size(vec2(if touch { TOUCH_TARGET } else { 26.0 }, height))
        .fill(theme::palette().primary)
        .corner_radius(right);
        menu::trigger(button)
            .ui(ui, |ui| {
                menu::prepare(ui);
                dialog::section(ui, "New from template");
                ui.separator();
                let mut rows: Vec<_> = options().collect();
                rows.sort_by_cached_key(|(_, template)| template.name.to_lowercase());
                ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for (&id, template) in rows {
                        if ui
                            .push_id(id, |ui| menu::action(ui, Icon::FileText, &template.name))
                            .inner
                            .clicked()
                        {
                            action = Some(ToolbarAction::FromTemplate(id));
                            ui.close();
                        }
                    }
                });
            })
            .0
            .accessible_name("New from template")
            .on_hover_text("New from template");
    }
    ui.spacing_mut().item_spacing.x = spacing;
    let icon = theme::icon(ui, Icon::Plus, 15.0).tint(theme::palette().on_primary);
    let button = if compact {
        Button::image(icon)
    } else {
        Button::new((
            icon,
            RichText::new("New")
                .color(theme::palette().on_primary)
                .font(bold(14.0)),
        ))
    };
    if ui
        .add(
            button
                .fill(theme::palette().primary)
                .gap(4.0)
                .corner_radius(corners)
                .min_size(vec2(if compact { height.max(30.0) } else { 74.0 }, height)),
        )
        .accessible_name("+ Record")
        .on_hover_text("New record")
        .clicked()
    {
        action = Some(ToolbarAction::New);
    }
    action
}

pub(super) fn create_record(
    ui: &mut Ui,
    workspace: &mut Workspace,
    collection: Id,
    view: &View,
    action: Option<ToolbarAction>,
) -> Option<Id> {
    let key = ui.make_persistent_id("record-template-error");
    let mut error = ui.data_mut(|d| d.remove_temp::<String>(key));
    match action {
        Some(ToolbarAction::New) => {
            let db = workspace.collections.get_mut(&collection)?;
            return Some(db.add_record_in_view(&mut workspace.pages, view));
        }
        Some(ToolbarAction::FromTemplate(template)) => {
            match workspace.use_template(template, None) {
                Ok(record) => {
                    let db = workspace.collections.get_mut(&collection)?;
                    let defaults = db.record_defaults(view);
                    let cells = db.records.get_mut(&record)?;
                    apply_defaults(cells, defaults);
                    return Some(record);
                }
                Err(reason) => error = Some(reason.to_string()),
            }
        }
        _ => {}
    }
    if let Some(error) = error {
        let dismissed = ui
            .horizontal(|ui| {
                let close = dialog::icon_button(ui, Icon::X, "Dismiss", true).clicked();
                ui.colored_label(theme::palette().danger, &error);
                close
            })
            .inner;
        if !dismissed {
            ui.data_mut(|d| d.insert_temp(key, error));
        }
    }
    None
}

fn apply_defaults(cells: &mut Cells, defaults: Cells) {
    for (id, value) in defaults {
        if let (Some(Value::MultiSelect(current)), Value::MultiSelect(add)) =
            (cells.get_mut(&id), &value)
        {
            for option in add {
                if !current.contains(option) {
                    current.push(*option);
                }
            }
        } else {
            cells.insert(id, value);
        }
    }
}

pub(super) fn delete_action(ui: &mut Ui, db: &Collection) -> bool {
    ui.separator();
    if db.views.len() < 2 {
        menu::enabled_action(ui, false, Icon::Trash2, "Delete view…")
            .on_disabled_hover_text("Keep at least one view in this database.");
    } else if menu::danger(ui, Icon::Trash2, "Delete view…").clicked() {
        ui.close();
        return true;
    }
    false
}

pub(super) fn confirm_delete(
    ui: &Ui,
    workspace: &mut Workspace,
    collection: Id,
    selected: &mut Id,
    action: Option<ToolbarAction>,
) -> bool {
    // Scope confirmation to the originating pane. Dropping the pane also
    // drops the request, and a reordered tab cannot change which view it names.
    type Pending = egui::cache::FramePublisher<egui::Id, Id>;
    let id = ui.make_persistent_id("remove-saved-view");
    let target = match action {
        Some(ToolbarAction::Delete(view)) => view,
        _ => match ui.memory_mut(|m| m.caches.cache::<Pending>().get(&id).copied()) {
            Some(view) => view,
            None => return false,
        },
    };
    let views = &workspace.collections[&collection].views;
    let Some(view) = views.iter().find(|v| v.id == target) else {
        return false;
    };
    let Some(next) = views.iter().find(|v| v.id != target) else {
        return false;
    };
    let mut open = true;
    let mut confirmed = false;
    let modal = egui::Modal::new(id)
        .frame(dialog::frame())
        .backdrop_color(Color32::from_black_alpha(144))
        .show(ui.ctx(), |ui| {
            ui.set_width(dialog::available(ui.ctx()).x.clamp(160.0, 412.0));
            dialog::form_style(ui);
            dialog::heading(
                ui,
                "Delete view?",
                theme::icon(ui, Icon::Trash2, 17.0).tint(theme::palette().danger),
                &mut open,
            );
            ui.label(format!(
                "Deleting “{}” keeps all records. Pages and templates using this view will show “{}” instead.",
                view.name, next.name,
            ));
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                confirmed = dialog::danger(ui, "Delete view").clicked();
                if ui.button("Cancel").clicked() {
                    open = false;
                }
            });
        });
    if confirmed {
        return remove_view(workspace, collection, target, selected);
    }
    if open && !modal.should_close() {
        ui.memory_mut(|m| m.caches.cache::<Pending>().set(id, target));
    }
    false
}

fn remove_view(workspace: &mut Workspace, collection: Id, target: Id, selected: &mut Id) -> bool {
    let Some(db) = workspace.collections.get_mut(&collection) else {
        return false;
    };
    let views = &mut db.views;
    let Some(index) = views.iter().position(|view| view.id == target) else {
        return false;
    };
    if views.len() == 1 {
        return false;
    }
    views.remove(index);
    let fallback = views[0].id;
    if *selected == target {
        *selected = fallback;
    }
    workspace.replace_embedded_view(target, fallback);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, BlockKind};

    #[test]
    fn deleting_a_view_preserves_records_and_retargets_pages_templates_and_stale_tabs() {
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Tasks");
        let collection = db.id;
        let record = db.add_record(&mut workspace.pages, "Clean kettle");
        let first = db.views[0].id;
        let deleted = db.views[1].id;
        workspace.collections.insert(collection, db);
        let page = workspace.add_page("Dashboard", None);
        workspace
            .pages
            .get_mut(&page)
            .unwrap()
            .blocks
            .push(Block::of(BlockKind::DatabaseView { view: deleted }));
        use parchment_core::widgets::progress::Source;
        let mut meter = Block::of(BlockKind::Progress);
        meter.progress = Some(Box::new(Source::Database {
            view: Some(deleted),
            property: None,
            status: None,
            target: 5.,
        }));
        workspace.pages.get_mut(&page).unwrap().blocks.push(meter);
        let template = workspace.save_template(page, "Morning", true).unwrap();
        let nested = workspace.add_page("Tabbed", None);
        workspace.pages.get_mut(&nested).unwrap().blocks =
            vec![Block::in_layout(vec![Block::of(BlockKind::DatabaseView {
                view: deleted,
            })])];
        let nested_template = workspace
            .save_template(nested, "Tabbed copy", true)
            .unwrap();
        let mut other = DatabaseUi::default();
        other.select_view(collection, deleted);
        let mut selected = deleted;
        assert!(remove_view(
            &mut workspace,
            collection,
            deleted,
            &mut selected
        ));
        assert_eq!(selected, first);
        let created = workspace.use_template(template, None).unwrap();
        for id in [page, created] {
            assert_eq!(
                workspace.pages[&id].blocks[2]
                    .progress
                    .as_deref()
                    .unwrap()
                    .view(&workspace)
                    .unwrap()
                    .1
                    .id,
                first
            );
            assert_eq!(
                workspace.pages[&id].blocks[1].kind,
                BlockKind::DatabaseView { view: first }
            );
        }
        let nested_copy = workspace.use_template(nested_template, None).unwrap();
        for id in [nested, nested_copy] {
            assert!(
                workspace.pages[&id]
                    .find_block(|b| b.kind == (BlockKind::DatabaseView { view: first }))
                    .is_some()
            );
        }
        assert_eq!(other.first_record(&workspace, collection), Some(record));
        let before = workspace.clone();
        for id in [deleted, first] {
            assert!(!remove_view(&mut workspace, collection, id, &mut selected));
        }
        assert_eq!(workspace, before);
        workspace.validate().unwrap();
    }

    #[test]
    fn templates_keep_their_contents_and_pick_up_new_record_defaults_from_the_view() {
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Tasks");
        let collection = db.id;
        let status = db.properties[0].id;
        let done = db.properties[0].options[2].id;
        let tags = db.add_property("Tags", PropertyKind::MultiSelect);
        let options = [Choice::new("Work"), Choice::new("Kitchen")];
        let [work, kitchen] = options.each_ref().map(|choice| choice.id);
        db.properties.last_mut().unwrap().options.extend(options);
        let source = db.add_record(&mut workspace.pages, "Weekly");
        let initial = db.records.get_mut(&source).unwrap();
        initial.insert(status, Value::Select(db.properties[0].options[0].id));
        initial.insert(tags, Value::MultiSelect(vec![kitchen]));
        let mut view = db.views[0].clone();
        view.filters = vec![
            Filter {
                field: Field::Property(status),
                op: Operator::Is,
                value: Some(Value::Select(done)),
            },
            Filter {
                field: Field::Property(tags),
                op: Operator::Contains,
                value: Some(Value::Select(work)),
            },
        ];
        workspace.collections.insert(collection, db);
        let template = workspace.save_template(source, "Weekly", true).unwrap();
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut created = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            created.get_or_insert_with(|| {
                create_record(
                    ui,
                    &mut workspace,
                    collection,
                    &view,
                    Some(ToolbarAction::FromTemplate(template)),
                )
                .unwrap()
            });
        })
        .drop_without_applying_deltas();
        let db = &workspace.collections[&collection];
        let record = created.unwrap();
        assert_eq!(db.records[&record][&status], Value::Select(done));
        assert_eq!(
            db.records[&record][&tags],
            Value::MultiSelect(vec![kitchen, work])
        );
        assert_eq!(
            db.records[&source][&tags],
            Value::MultiSelect(vec![kitchen])
        );
        assert_eq!(
            db.rows(&workspace.pages, &view, &ComputedValues::default()),
            [record]
        );
        workspace.validate().unwrap();
    }
}
