use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::class::HasClasses;
use eframe::egui::{
    self, Align, Atom, Button, Color32, Frame, Label, RichText, ScrollArea, Stroke, TextEdit, Ui,
};

use crate::{
    database::{
        Calculation, Choice, ChoiceColor, Collection, Field, Filter, FilterMode, Layout, Operator,
        Property, PropertyKind, Sort, Value, View, computed::ComputedValues,
    },
    menu,
    model::{Id, Page, Workspace, new_id},
    theme::{self, Icon, bold},
};

mod additional_views;
mod ai_summary;
pub(crate) use additional_views::append_form_files;
pub(crate) mod automation_editor;
mod bulk_edit;
mod columns;
mod computed_properties;
mod conditions;
pub(crate) use conditions::labels as filter_labels;
pub(crate) mod dates;
mod files;
mod formatting;
mod hierarchy;
pub(crate) use files::take_file_request;
mod extra_views;
pub(crate) use extra_views::{
    cover as preview_cover, preview_chart, thumbnail, thumbnail_with_corners,
};
mod grid;
mod grouping;
mod management;
mod relations;
mod settings;
#[cfg(test)]
mod tests;
mod tools;
mod views;
mod wrapping;

use management::{ToolbarAction, create_button, delete_action};
use relations::RelationTargets;
use settings::Dropdown;

type Cells = BTreeMap<Id, Value>;

const TAB_HEIGHT: f32 = 38.0;
const TABLE_HEADER_HEIGHT: f32 = 40.0;
const ROW_HEIGHT: f32 = 38.0;
const TOUCH_TARGET: f32 = 40.0;

// Touch users explicitly opt in to drags that can change data. Scope this
// choice to a single visible view, even if two panes share a database.
const ARRANGE: &str = "arrange-database";

fn can_arrange(ui: &Ui) -> bool {
    !theme::touch(ui.ctx()) || ui.stack().has_class(ARRANGE)
}

fn scroll_source(ui: &Ui) -> egui::scroll_area::ScrollSource {
    if theme::touch(ui.ctx()) {
        egui::scroll_area::ScrollSource::ALL
    } else {
        egui::scroll_area::ScrollSource::default()
    }
}

fn remember_local_undo(ui: &Ui, response: &egui::Response) {
    crate::editor::block_field(response);
    if response.has_focus() {
        ui.data_mut(|data| data.insert_temp(response.id.with("database-local-undo"), true));
    }
}

pub(crate) fn uses_local_undo(ctx: &egui::Context) -> bool {
    ctx.memory(|memory| memory.focused())
        .is_some_and(|focused| {
            ctx.data(|data| data.get_temp::<bool>(focused.with("database-local-undo")))
                .unwrap_or_default()
        })
}

fn cell_changes_key() -> egui::Id {
    egui::Id::unique("inline-record-edits")
}

/// A hint for the notebook's incremental undo path. A form draft only
/// exists in temporary widget state and must never be treated as a record.
pub(crate) fn take_cell_changes(ctx: &egui::Context) -> BTreeSet<(Id, Id)> {
    ctx.data_mut(|d| d.remove_temp(cell_changes_key()))
        .unwrap_or_default()
}

#[derive(Default)]
pub struct DatabaseUi {
    active_views: BTreeMap<Id, Id>,
    // Only the notebook owns the invalidation boundary. Standalone renders
    // (e.g. previews) can receive a different workspace at any time.
    queries: Option<Vec<QueryResult>>,
    record: Option<RecordCache>,
    page_open: Option<(Id, menu::PageOpen)>,
    revealed_property: Option<(Id, Id)>,
    scroll_to_property: bool,
}

struct RecordCache {
    page: Id,
    date: chrono::NaiveDate,
    targets: RelationTargets,
    computed: ComputedValues,
    links: Option<relations::LinkedRecords>,
}

struct QueryResult {
    collection: Id,
    view: View,
    date: chrono::NaiveDate,
    query: Option<String>,
    records: usize,
    targets: RelationTargets,
    computed: ComputedValues,
    rows: Vec<Id>,
    geometry: Geometry,
}

#[derive(Default)]
struct Geometry {
    owner: Option<egui::Id>,
    groups: Option<grouping::Groups>,
    table: columns::Cache,
    board: board::Cache,
}

impl Geometry {
    fn grouped(
        &mut self,
        ui: &Ui,
        db: &Collection,
        view: &View,
        rows: &[Id],
    ) -> (Option<&grouping::Groups>, &mut columns::Cache) {
        // Fold state is scoped to this particular pane or embedded instance.
        if self.owner != Some(ui.scope_id())
            || self.groups.as_ref().is_some_and(grouping::Groups::changed)
        {
            self.owner = Some(ui.scope_id());
            self.groups = grouping::Groups::new(ui, db, view, rows);
            self.table = columns::Cache::default();
        }
        (self.groups.as_ref(), &mut self.table)
    }
}

impl DatabaseUi {
    pub(crate) fn invalidate_queries(&mut self) {
        self.queries = Some(Vec::new());
        self.record = None;
    }

    /// For ordinary cell and body edits only. Schema, title, visibility or
    /// hierarchy changes still go through the full invalidation path.
    pub(crate) fn refresh_rows(
        &mut self,
        workspace: &Workspace,
        changes: &BTreeSet<(Id, Id)>,
        before: Option<&Workspace>,
    ) {
        let Some(queries) = &mut self.queries else {
            return;
        };
        if queries.is_empty() && self.record.is_none() {
            return;
        }
        // Without a before-image this is a record body edit. Only the
        // automatic last-edited field can have changed in the database.
        let mut cells = BTreeSet::new();
        for &(id, row) in changes {
            let db = &workspace.collections[&id];
            for p in &db.properties {
                let changed = match before {
                    Some(old) => {
                        old.collections[&id].records[&row].get(&p.id) != db.records[&row].get(&p.id)
                    }
                    None => p.kind == PropertyKind::Edited,
                };
                if changed {
                    cells.insert((id, row, p.id));
                }
            }
        }
        if cells.is_empty() {
            return;
        }
        // A linked record may have changed in a different database. Drop
        // this one detail pane without invalidating unrelated table queries.
        self.record = None;
        for result in queries {
            let db = &workspace.collections[&result.collection];
            let hidden = result.targets.hidden_pages();
            let (affected, fields) = result.computed.refresh_rows(
                workspace,
                db,
                hidden,
                &result.view,
                result.query.is_some(),
                &cells,
            );
            if affected.is_empty() {
                continue;
            }
            let view = &result.view;
            let uses = |field: Field| matches!(field,Field::Property(id) if fields.contains(&id));
            let order_changed = result.query.is_some()
                || view.sorts.iter().any(|s| uses(s.field))
                || view.configured_filters().any(|filter| uses(filter.field));
            if !order_changed {
                if view.section_by.is_some_and(|id| fields.contains(&id)) {
                    result.geometry = Geometry::default();
                } else {
                    result.geometry.table.invalidate(db, view, &fields);
                    if view.layout == Layout::Board
                        && (view.columns.iter().any(|id| fields.contains(id))
                            || [view.group_by, view.subgroup_by]
                                .into_iter()
                                .flatten()
                                .any(|id| fields.contains(&id)))
                    {
                        result.geometry.board = board::Cache::default();
                    }
                }
                continue;
            }
            // Manual boards have a ranked prefix. For a high fan-out rollup
            // or a text search, a single pass over rows also avoids repeated
            // large insertions. Computations above remain incremental.
            if result.view.manual_order() || affected.len() > 64 || result.query.is_some() {
                result.rows = db.rows(&workspace.pages, &result.view, &result.computed);
                result.rows.retain(|id| !hidden.contains(id));
                if let Some(text) = &result.query {
                    tools::search(
                        text,
                        db,
                        &workspace.pages,
                        &mut result.rows,
                        &result.computed,
                    );
                }
            } else {
                db.refresh_rows(
                    &workspace.pages,
                    &result.view,
                    &result.computed,
                    &mut result.rows,
                    &affected,
                );
            }
            result.geometry = Geometry::default();
        }
    }

    fn cache_query(&mut self, result: QueryResult) {
        // Bound the retained results even on pages with many embeds.
        if let Some(cache) = &mut self.queries {
            if cache.len() == 4 {
                cache.remove(0);
            }
            cache.push(result);
        }
    }

    /// Node previews use the same filtering, computed values, and invalidation
    /// as an open view. They never change the view's current search or settings.
    pub(crate) fn with_view_rows<T>(
        &mut self,
        workspace: &Workspace,
        collection: Id,
        view: &View,
        display: impl FnOnce(&[Id], &mut ComputedValues, &BTreeSet<Id>) -> T,
    ) -> T {
        let mut result = self.query_rows(workspace, collection, view, None);
        let output = display(
            &result.rows,
            &mut result.computed,
            result.targets.hidden_pages(),
        );
        self.cache_query(result);
        output
    }

    fn query_rows(
        &mut self,
        workspace: &Workspace,
        collection: Id,
        view: &View,
        query: Option<String>,
    ) -> QueryResult {
        let db = &workspace.collections[&collection];
        let today = chrono::Local::now().date_naive();
        if let Some(cache) = &mut self.queries
            && let Some(index) = cache
                .iter()
                .position(|entry| entry.collection == collection && entry.view.id == view.id)
        {
            let entry = cache.remove(index);
            if entry.view == *view
                && entry.date == today
                && entry.query == query
                && entry.records == db.records.len()
            {
                return entry;
            }
        }
        let targets = RelationTargets::from_workspace(workspace, collection);
        let hidden = targets.hidden_pages();
        let computed =
            ComputedValues::for_cached_view(workspace, db, hidden, view, query.is_some());
        let mut rows = db.rows(&workspace.pages, view, &computed);
        rows.retain(|&id| !targets.is_hidden(id));
        if let Some(text) = &query {
            tools::search(text, db, &workspace.pages, &mut rows, &computed);
        }
        QueryResult {
            collection,
            view: view.clone(),
            date: today,
            query,
            records: db.records.len(),
            targets,
            computed,
            rows,
            geometry: Geometry::default(),
        }
    }
}

#[derive(Default)]
struct RecordSelection {
    current: Option<Id>,
    open: Option<Id>,
    page_open: Option<(Id, menu::PageOpen)>,
}

impl RecordSelection {
    fn activate(&mut self, response: &egui::Response, id: Id) -> bool {
        self.resolve(response, id, menu::page_shortcut(response))
    }

    fn activate_with_menu(
        &mut self,
        response: &egui::Response,
        id: Id,
        extra: impl FnOnce(&mut Ui),
    ) {
        let target = menu::context(response)
            .show(|ui| {
                let target = menu::page_actions(ui);
                extra(ui);
                target
            })
            .and_then(|popup| popup.inner)
            .or_else(|| menu::new_tab_click(response).then_some(menu::PageOpen::NewTab));
        self.resolve(response, id, target);
    }

    fn resolve(
        &mut self,
        response: &egui::Response,
        id: Id,
        target: Option<menu::PageOpen>,
    ) -> bool {
        if let Some(target) = target {
            self.page_open = Some((id, target));
        } else if response.clicked() {
            self.open = Some(id);
        } else {
            return false;
        }
        true
    }
}

#[derive(Clone, Copy)]
struct ViewRows<'a> {
    ids: &'a [Id],
    computed: &'a ComputedValues,
}

/// A list or gallery has the final scroll range only inside its egui closure.
/// Populate display fields for that range before exposing the editable rows.
struct WindowedRows<'a> {
    workspace: &'a mut Workspace,
    collection: Id,
    ids: &'a [Id],
    hidden: &'a std::collections::BTreeSet<Id>,
    computed: &'a mut ComputedValues,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SettingsPanel {
    View,
    Visibility,
    Filters,
    Sort,
    Properties,
    Column(Field),
    AddColumn,
    Computed(Id),
}

impl DatabaseUi {
    /// A search result can point to a field normally hidden on the record.
    /// Reveal it in this tab until navigation, without editing its visibility.
    pub(crate) fn reveal_property(&mut self, page: Id, property: Id) {
        self.revealed_property = Some((page, property));
        self.scroll_to_property = true;
    }

    pub(crate) fn clear_property_reveal(&mut self) {
        self.revealed_property = None;
        self.scroll_to_property = false;
    }

    pub fn selected_view(&self, collection: Id) -> Option<Id> {
        self.active_views.get(&collection).copied()
    }

    pub fn select_view(&mut self, collection: Id, view: Id) {
        self.active_views.insert(collection, view);
    }

    pub fn take_page_open(&mut self) -> Option<(Id, menu::PageOpen)> {
        self.page_open.take()
    }

    pub fn first_record(&self, workspace: &Workspace, collection: Id) -> Option<Id> {
        if workspace.is_hidden(collection) {
            return None;
        }
        let db = workspace.collections.get(&collection)?;
        let view = self
            .active_views
            .get(&collection)
            .and_then(|selected| db.views.iter().find(|view| view.id == *selected))
            .or_else(|| db.views.first())?;
        let hidden = workspace.hidden_pages();
        let computed = ComputedValues::for_view_query(workspace, db, &hidden, view, false);
        db.rows(&workspace.pages, view, &computed)
            .into_iter()
            .find(|id| !hidden.contains(id))
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        workspace: &mut Workspace,
        collection_id: Id,
        view_id: Option<Id>,
        selected_record: Option<Id>,
    ) -> Option<Id> {
        if workspace.is_hidden(collection_id) {
            return None;
        }
        let db = workspace.collections.get(&collection_id)?;
        let selected = view_id.or_else(|| self.active_views.get(&collection_id).copied());
        let mut selected = selected
            .filter(|id| db.views.iter().any(|v| v.id == *id))
            .or_else(|| {
                view_id
                    .is_none()
                    .then(|| db.views.first().map(|v| v.id))
                    .flatten()
            })?;
        let mut record = RecordSelection {
            current: selected_record,
            ..Default::default()
        };
        let mut render = |ui: &mut Ui| {
            ui.push_id((collection_id, view_id), |ui| {
                let top = ui.cursor().top();
                let db = workspace.collections.get_mut(&collection_id).unwrap();
                let settings_id = ui.make_persistent_id(("view-settings", selected));
                let mut panel = Dropdown::load(ui, settings_id);
                let (action, arranging) = database_toolbar(
                    ui,
                    db,
                    &mut selected,
                    view_id.is_some(),
                    &mut panel,
                    &workspace.library.templates,
                );
                if view_id.is_none() {
                    if management::confirm_delete(
                        ui,
                        workspace,
                        collection_id,
                        &mut selected,
                        action,
                    ) {
                        panel = None;
                    }
                    self.select_view(collection_id, selected);
                }
                let settings_id = ui.make_persistent_id(("view-settings", selected));
                let db = &workspace.collections[&collection_id];
                let index = db
                    .views
                    .iter()
                    .position(|view| view.id == selected)
                    .unwrap();
                if let Some((section, chip)) =
                    conditions::show(ui, &db.views[index], &db.properties)
                {
                    Dropdown::toggle(&mut panel, section, &chip, false);
                }
                let view = db.views[index].clone();
                record.open =
                    management::create_record(ui, workspace, collection_id, &view, action);
                let search_id = ui.make_persistent_id(("search", selected));
                let mut body = egui::UiBuilder::new().id_salt(selected);
                if arranging {
                    body.add_class(ARRANGE);
                }
                ui.scope_builder(body, |ui| {
                    let query = tools::search_query(ui, search_id);
                    let mut result = self.query_rows(workspace, collection_id, &view, query);
                    let QueryResult {
                        targets: relation_targets,
                        computed,
                        rows,
                        geometry,
                        ..
                    } = &mut result;
                    let hidden = relation_targets.hidden_pages();
                    let db = workspace.collections.get_mut(&collection_id).unwrap();
                    let height = if view_id.is_some() {
                        284.0
                    } else {
                        let reserved = if view.layout == Layout::Table {
                            TABLE_HEADER_HEIGHT + 46.0
                        } else {
                            18.0
                        };
                        (ui.available_height() - reserved).max(2.0 * ROW_HEIGHT)
                    };
                    let shown = ViewRows {
                        ids: rows,
                        computed,
                    };
                    match view.layout {
                        Layout::Form => {
                            ui.separator();
                            let submission = additional_views::form(
                                ui,
                                &view,
                                db,
                                &mut workspace.pages,
                                relation_targets,
                                shown,
                                height,
                            );
                            record.open = submission.open.or(record.open);
                            record.page_open = submission.page_open;
                        }
                        Layout::Table => {
                            let (groups, cache) = geometry.grouped(ui, db, &view, rows);
                            let grid = columns::table(
                                ui,
                                &view,
                                TableData {
                                    groups,
                                    cache,
                                    workspace,
                                    collection: collection_id,
                                    computed,
                                    relation_targets,
                                    panel: &mut panel,
                                },
                                rows,
                                height,
                                &mut record,
                            );
                            if grid.finish(
                                ui,
                                workspace,
                                collection_id,
                                &view,
                                groups.map_or(rows.as_slice(), |g| g.ids.as_slice()),
                                relation_targets,
                            ) {
                                record.open = Some(
                                    workspace
                                        .collections
                                        .get_mut(&collection_id)
                                        .unwrap()
                                        .add_record_in_view(&mut workspace.pages, &view),
                                );
                            }
                        }
                        Layout::List | Layout::Gallery | Layout::Board => {
                            let displayed = WindowedRows {
                                workspace,
                                collection: collection_id,
                                ids: rows,
                                hidden,
                                computed,
                            };
                            if view.layout == Layout::List {
                                views::list(ui, &view, displayed, height, &mut record, geometry);
                            } else if view.layout == Layout::Board {
                                ui.separator();
                                geometry
                                    .board
                                    .show(ui, &view, displayed, height, &mut record);
                            } else {
                                ui.separator();
                                extra_views::gallery(ui, &view, displayed, height, &mut record);
                            }
                        }
                        layout => {
                            let renderer = match layout {
                                Layout::Calendar => views::calendar,
                                Layout::Timeline => extra_views::timeline,
                                Layout::Chart => extra_views::chart,
                                Layout::Pivot => additional_views::pivot,
                                Layout::Heatmap => additional_views::heatmap,
                                Layout::Board
                                | Layout::Table
                                | Layout::Form
                                | Layout::List
                                | Layout::Gallery => {
                                    unreachable!()
                                }
                            };
                            ui.separator();
                            renderer(
                                ui,
                                &view,
                                db,
                                &mut workspace.pages,
                                shown,
                                height,
                                &mut record,
                            );
                        }
                    }
                    self.cache_query(result);
                });
                // Treat the toolbar, conditions, entire grid and footer as
                // one surface regardless of which cells contain values.
                theme::shade_rows(ui, top);
                if let Some(active) = panel {
                    panel = settings::show(
                        ui,
                        settings_id,
                        workspace,
                        collection_id,
                        Some(index),
                        active,
                        view_id.is_some(),
                    );
                }
                Dropdown::store(ui, settings_id, panel);
            });
        };
        if view_id.is_some() {
            // Embedded views live inside the page's own scrolling surface.
            render(ui);
        } else {
            // Keep all controls reachable when a split leaves less room than
            // the toolbar, filters, search field and minimum useful row area.
            ScrollArea::vertical()
                .id_salt(("database-viewport", collection_id))
                .min_scrolled_height(0.0)
                .auto_shrink([false, true])
                .show(ui, render);
        }
        if record.page_open.is_some() {
            self.page_open = record.page_open;
        }
        record.open
    }

    pub fn record_properties(
        &mut self,
        ui: &mut Ui,
        workspace: &mut Workspace,
        page_id: Id,
    ) -> Option<Id> {
        let collection = workspace
            .collections
            .values()
            .find(|c| c.records.contains_key(&page_id))
            .map(|c| c.id)?;
        let date = chrono::Local::now().date_naive();
        let mut cache = self
            .record
            .take()
            .filter(|c| c.page == page_id && c.date == date)
            .unwrap_or_else(|| {
                let targets = RelationTargets::from_workspace(workspace, collection);
                let computed = ComputedValues::for_record(
                    workspace,
                    collection,
                    page_id,
                    targets.hidden_pages(),
                );
                RecordCache {
                    page: page_id,
                    date,
                    targets,
                    computed,
                    links: None,
                }
            });
        let targets = &cache.targets;
        let computed = &cache.computed;
        let db = workspace.collections.get_mut(&collection).unwrap();
        let cells = db.records.get_mut(&page_id).unwrap();
        let context = RecordCellContext {
            collection,
            current: page_id,
            pages: &workspace.pages,
            targets,
            computed,
        };
        let layout = &db.tracking.layout;
        let two = layout.two_columns && ui.available_width() >= 548.;
        let show_related = !layout.hide_related;
        let owner = ui.make_persistent_id(("record-calculation", collection, page_id));
        let mut panel = Dropdown::load(ui, owner);
        let reveal = self
            .revealed_property
            .and_then(|(page, property)| (page == page_id).then_some(property));
        let scroll = reveal.is_some() && std::mem::take(&mut self.scroll_to_property);
        ui.push_id(("record-properties", page_id), |ui| {
            let touch = theme::touch(ui.ctx());
            ui.spacing_mut().item_spacing.y = if touch { 6.0 } else { 2.0 };
            let toggle = ui.make_persistent_id("show-empty");
            let mut expanded = ui.data(|d| d.get_temp::<bool>(toggle)).unwrap_or(false);
            let mut empty = 0;
            let visible: Vec<_> = layout
                .ordered(&db.properties)
                .into_iter()
                .filter(|p| !p.archived && (!p.hidden_in_record || reveal == Some(p.id)))
                .filter(|p| {
                    if !layout.hide_empty
                        || p.kind == PropertyKind::AiSummary
                        || reveal == Some(p.id)
                        || computed.error(page_id, p.id).is_some()
                        || computed
                            .value(cells, page_id, p.id)
                            .is_some_and(Value::is_filled)
                    {
                        return true;
                    }
                    empty += 1;
                    expanded
                })
                .collect();
            let mut draw = |ui: &mut Ui, property: &Property| {
                let available = ui.available_width();
                let label_width = (available * 0.33).clamp(78.0, 144.0);
                let value_width = (available - label_width - 4.0).clamp(68.0, 300.0);
                ui.push_id(property.id, |ui| {
                    let computed = property.kind.is_computed();
                    let matched = reveal == Some(property.id);
                    let row = ui.horizontal(|ui| {
                        if touch {
                            ui.spacing_mut().interact_size.y = TOUCH_TARGET;
                        }
                        ui.spacing_mut().item_spacing.x = 0.0;
                        column(ui, label_width, 30.0, |ui| {
                            let tint = if matched {
                                theme::palette().accent
                            } else {
                                theme::palette().muted
                            };
                            ui.add(theme::icon(ui, property_icon(property), 16.0).tint(tint));
                            ui.add_space(9.0);
                            let label =
                                Label::new(RichText::new(&property.name).color(tint).size(14.5))
                                    .truncate();
                            if computed {
                                ui.add(label.selectable(false));
                            } else {
                                ui.add(label).on_hover_text(&property.name);
                            }
                        });
                        ui.push_id(property.id, |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let width = if computed {
                                value_width - 24.0
                            } else {
                                value_width
                            };
                            cell(ui, property, cells, width, CellLayout::Form, context);
                            if computed {
                                ui.add_space(24.0);
                            }
                        });
                    });
                    if matched && scroll {
                        row.response.scroll_to_me(Some(Align::Center));
                    }
                    if computed {
                        let trigger = ui.interact(
                            row.response.rect,
                            owner.with(property.id),
                            egui::Sense::click(),
                        );
                        let section = SettingsPanel::Computed(property.id);
                        if trigger.clicked() {
                            Dropdown::toggle(&mut panel, section, &trigger, false);
                        }
                        let active = panel.is_some_and(|open| open.active == section);
                        if touch || trigger.hovered() || trigger.has_focus() || active {
                            let color = if active || trigger.has_focus() {
                                theme::palette().accent
                            } else {
                                theme::palette().muted
                            };
                            let rect = egui::Rect::from_center_size(
                                trigger.rect.right_center() - egui::vec2(12.0, 0.0),
                                egui::Vec2::splat(15.0),
                            );
                            theme::icon(ui, Icon::Pencil, 15.0)
                                .tint(color)
                                .paint_at(ui, rect);
                        }
                        let hint = calculation_hint(property);
                        let error = context.computed.error(page_id, property.id);
                        trigger
                            .accessible_name(format!("{hint} for {}", property.name))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(error.map_or_else(
                                || hint.to_owned(),
                                |message| format!("{message}\n{hint}"),
                            ));
                    }
                });
            };
            if two {
                for pair in visible.chunks(2) {
                    ui.columns(2, |columns| {
                        for (col, property) in columns.iter_mut().zip(pair) {
                            draw(col, property);
                        }
                    });
                }
            } else {
                for property in visible {
                    draw(ui, property);
                }
            }
            if empty > 0 {
                let label = if expanded {
                    "Hide empty properties".to_owned()
                } else {
                    format!("Show empty properties ({empty})")
                };
                if ui
                    .add(
                        Button::new(RichText::new(label).color(theme::palette().muted).size(13.))
                            .frame_when_inactive(false),
                    )
                    .clicked()
                {
                    expanded = !expanded;
                    ui.data_mut(|d| d.insert_temp(toggle, expanded));
                }
            }
        });
        let mut selection = RecordSelection::default();
        hierarchy::show(
            ui,
            db,
            &mut workspace.pages,
            page_id,
            targets,
            &mut selection,
        );
        if let Some(active) = panel {
            panel = settings::show(ui, owner, workspace, collection, None, active, false);
        }
        Dropdown::store(ui, owner, panel);
        ui.add_space(5.0);
        if show_related {
            cache
                .links
                .get_or_insert_with(|| {
                    relations::LinkedRecords::new(
                        workspace,
                        collection,
                        page_id,
                        targets.hidden_pages(),
                    )
                })
                .show(ui, &workspace.pages, page_id, &mut selection);
        }
        if self.queries.is_some() {
            self.record = Some(cache);
        }
        if selection.page_open.is_some() {
            self.page_open = selection.page_open;
        }
        selection.open
    }
}

/// Only keep drag editing armed while the corresponding view is visible.
fn arrange_button(ui: &mut Ui, view: &View) -> bool {
    type Modes = egui::cache::FramePublisher<egui::Id, bool>;
    let hint = match view.layout {
        Layout::Board => "Drag cards or columns to rearrange them",
        Layout::Calendar => "Drag records to change dates",
        Layout::Timeline => "Drag bars to edit the timeline",
        Layout::Table => "Drag headers to move or resize columns",
        _ => return false,
    };
    let key = ui.make_persistent_id((ARRANGE, view.id, view.layout.label()));
    let mut on = ui.memory_mut(|m| {
        m.caches
            .cache::<Modes>()
            .get(&key)
            .copied()
            .unwrap_or(false)
    });
    let label = if on { "Done" } else { "Arrange" };
    let glyph = if on { Icon::Check } else { Icon::Glyph("move") };
    let icon = theme::icon(ui, glyph, 16.).tint(if on {
        theme::palette().accent
    } else {
        theme::palette().muted
    });
    // Leave enough room beside the control for the editable database name.
    let label_width = 88.;
    let title_width = if theme::phone(ui.ctx()) { 180. } else { 137. };
    let button = if ui.available_width() >= title_width + label_width {
        Button::new((icon, RichText::new(label).size(13.5)))
            .min_size(egui::vec2(label_width, TOUCH_TARGET))
    } else {
        Button::image(icon).min_size(egui::Vec2::splat(TOUCH_TARGET))
    };
    if ui
        .add(button.selected(on).frame_when_inactive(false))
        .accessible_name(label)
        .on_hover_text(if on { "Finish arranging" } else { hint })
        .clicked()
    {
        on = !on;
    }
    ui.memory_mut(|m| m.caches.cache::<Modes>().set(key, on));
    on
}

fn database_toolbar(
    ui: &mut Ui,
    db: &mut Collection,
    selected: &mut Id,
    embedded: bool,
    panel: &mut Option<Dropdown>,
    templates: &BTreeMap<Id, crate::model::Template>,
) -> (Option<ToolbarAction>, bool) {
    let mut action = None;
    let mut arranging = false;
    let touch = theme::touch(ui.ctx());
    let short = !embedded && ui.available_height() < 240.0;
    let current = db.views.iter().find(|v| v.id == *selected).unwrap();
    let original = current.id;
    let form = current.layout == Layout::Form;
    if short {
        ui.spacing_mut().item_spacing.y = 2.0;
    }
    if !embedded || touch {
        ui.allocate_ui_with_layout(
            egui::vec2(
                ui.available_width(),
                if touch {
                    TOUCH_TARGET
                } else if short {
                    30.0
                } else {
                    36.0
                },
            ),
            egui::Layout::right_to_left(Align::Center),
            |ui| {
                if !form {
                    action = create_button(ui, embedded, db.id, templates);
                }
                if touch {
                    arranging = arrange_button(ui, current);
                }
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    if embedded {
                        ui.add(Label::new(RichText::new(&db.name).font(bold(16.))).truncate());
                        return;
                    }
                    let title_font = bold(if touch || short || ui.available_width() < 205.0 {
                        21.0
                    } else {
                        29.0
                    });
                    theme::title_edit(
                        ui,
                        &mut db.name,
                        ("database-title", db.id),
                        title_font,
                        "Untitled database",
                    )
                    .response
                    .response
                    .accessible_name("Database name");
                });
            },
        );
        ui.add_space(3.0);
    }

    let search_id = ui.make_persistent_id(("search", *selected));
    ui.allocate_ui_with_layout(
        egui::vec2(
            ui.available_width(),
            if touch {
                TOUCH_TARGET
            } else if embedded || short {
                32.0
            } else {
                TAB_HEIGHT
            },
        ),
        egui::Layout::right_to_left(Align::Center),
        |ui| {
            let compact = ui.available_width() < 435.0;
            ui.spacing_mut().item_spacing.x = if compact { 1.0 } else { 4.0 };
            if compact {
                ui.spacing_mut().button_padding.x = 4.0;
            }
            if embedded && !form && !touch {
                action = create_button(ui, true, db.id, templates);
            }
            let current = db.views.iter().find(|view| view.id == *selected).unwrap();
            let embedded_title = embedded.then(|| {
                (
                    view_icon(current.layout),
                    if touch {
                        current.name.clone()
                    } else {
                        format!("{}  ·  {}", db.name, current.name)
                    },
                )
            });
            for (action, icon, name) in [
                (SettingsPanel::Sort, Icon::ArrowUpDown, "Sort"),
                (
                    SettingsPanel::Visibility,
                    Icon::Columns3,
                    "Visible properties",
                ),
                (SettingsPanel::Filters, Icon::Filter, "Filter"),
            ] {
                let applied = conditions::active(current, action);
                let is_open = panel.is_some_and(|p| p.active == action);
                let color = if applied || is_open {
                    theme::palette().accent
                } else {
                    theme::palette().muted
                };
                let response = ui
                    .add(toolbar_icon(ui, icon, color).selected(is_open || applied))
                    .accessible_name(name)
                    .on_hover_text(name);
                if response.clicked() {
                    Dropdown::toggle(panel, action, &response, true);
                }
            }
            let searching = tools::search_open(ui, search_id);
            if ui
                .add(quiet_icon(ui, Icon::Search).selected(searching))
                .accessible_name("Search records")
                .on_hover_text("Search records")
                .clicked()
            {
                tools::toggle_search(ui, search_id);
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                if touch {
                    ui.spacing_mut().interact_size.y = TOUCH_TARGET;
                }
                if let Some((icon, name)) = embedded_title {
                    let title = ui
                        .add(
                            Button::new((
                                theme::icon(ui, icon, 16.).tint(theme::palette().accent),
                                RichText::new(&name).font(bold(14.)),
                            ))
                            .right_text(
                                theme::icon(ui, Icon::ChevronDown, 14.)
                                    .tint(theme::palette().muted),
                            )
                            .frame_when_inactive(false)
                            .truncate(),
                        )
                        .on_hover_text("View settings");
                    if title.clicked() {
                        Dropdown::toggle(panel, SettingsPanel::View, &title, false);
                    }
                } else if let Some(id) = saved_view_tabs(ui, db, selected, panel) {
                    action = Some(ToolbarAction::Delete(id));
                }
            });
        },
    );
    (action, arranging && original == *selected)
}

fn saved_view_tabs(
    ui: &mut Ui,
    db: &mut Collection,
    selected: &mut Id,
    panel: &mut Option<Dropdown>,
) -> Option<Id> {
    let touch = theme::touch(ui.ctx());
    if ui.available_width() < 180.0 || (touch && ui.available_width() < 380.0) {
        return saved_view_menu(ui, db, selected, panel, false);
    }
    let available = ui.available_width();
    let controls = if touch { 90.0 } else { 70.0 };
    let compact = available < 340.0;
    let gap = if compact { 4.0 } else { 6.0 };
    ui.spacing_mut().item_spacing.x = gap;
    let active = db
        .views
        .iter()
        .position(|view| view.id == *selected)
        .unwrap();
    let metrics: Vec<_> = db
        .views
        .iter()
        .map(|view| ViewTab::measure(ui, view, compact, (available - 76.0).min(224.0)))
        .collect();
    let widths: Vec<_> = metrics.iter().map(|tab| tab.width + gap).collect();
    let overflow = widths.iter().sum::<f32>() + if touch { TOUCH_TARGET } else { 34.0 } > available;
    let key = ui.make_persistent_id("first-saved-view");
    let range = ui.data_mut(|data| {
        let first = data.get_temp_mut_or_default::<usize>(key);
        let visible = if overflow {
            visible_tabs(&widths, available - controls, active, *first)
        } else {
            0..db.views.len()
        };
        *first = visible.start;
        visible
    });
    let mut move_view = None;
    let mut delete = None;
    for index in range {
        let view = &db.views[index];
        let tab = ui
            .push_id(view.id, |ui| {
                view_tab(ui, view, *selected == view.id, &metrics[index])
            })
            .inner;
        if tab.clicked() {
            if *selected == view.id {
                Dropdown::toggle(panel, SettingsPanel::View, &tab, false);
            } else {
                *panel = None;
                *selected = view.id;
            }
        }
        menu::context(&tab).show(|ui| {
            if menu::action(ui, Icon::SlidersHorizontal, "View settings").clicked() {
                *selected = view.id;
                *panel = Some(Dropdown::new(SettingsPanel::View, &tab, false));
                ui.close();
            }
            if menu::action(ui, Icon::Columns3, "Properties").clicked() {
                *selected = view.id;
                *panel = Some(Dropdown::new(SettingsPanel::Properties, &tab, false));
                ui.close();
            }
            ui.separator();
            if menu::enabled_action(ui, index > 0, Icon::ArrowLeft, "Move view left").clicked() {
                move_view = Some((index, index - 1));
                ui.close();
            }
            if menu::enabled_action(
                ui,
                index + 1 < db.views.len(),
                Icon::ArrowRight,
                "Move view right",
            )
            .clicked()
            {
                move_view = Some((index, index + 1));
                ui.close();
            }
            if delete_action(ui, db) {
                delete = Some(view.id);
            }
        });
    }
    if let Some((from, to)) = move_view {
        db.views.swap(from, to);
    }
    if overflow {
        ui.add_space((ui.available_width() - controls).max(0.0));
        delete = saved_view_menu(ui, db, selected, panel, true).or(delete);
    }
    add_view_menu(ui, db, selected, panel);
    delete
}

// Keep a contiguous strip of complete tabs. Selecting a tab already in the
// strip leaves the neighboring buttons in place.
fn visible_tabs(
    widths: &[f32],
    available: f32,
    active: usize,
    first: usize,
) -> std::ops::Range<usize> {
    let mut start = first.min(active);
    let mut end = active + 1;
    let mut used = widths[start..end].iter().sum::<f32>();
    while used > available && start < active {
        used -= widths[start];
        start += 1;
    }
    while end < widths.len() && used + widths[end] <= available {
        used += widths[end];
        end += 1;
    }
    while start > 0 && used + widths[start - 1] <= available {
        start -= 1;
        used += widths[start];
    }
    start..end
}

fn saved_view_menu(
    ui: &mut Ui,
    db: &mut Collection,
    selected: &mut Id,
    panel: &mut Option<Dropdown>,
    overflow: bool,
) -> Option<Id> {
    let view = db.views.iter().find(|v| v.id == *selected).unwrap();
    let name = view.name.clone();
    let label = if ui.available_width() < 68.0 {
        ""
    } else {
        &name
    };
    let button = if overflow {
        quiet_icon(ui, Icon::ChevronDown)
    } else {
        Button::new((
            theme::icon(ui, view_icon(view.layout), 15.0),
            RichText::new(label).size(13.0),
            Atom::grow(),
            theme::icon(ui, Icon::ChevronDown, 13.0),
        ))
        .frame_when_inactive(false)
        .gap(3.0)
        .truncate()
    };
    let mut section = None;
    let mut delete = None;
    let trigger = menu::trigger(button)
        .ui(ui, |ui| {
            menu::prepare(ui);
            let touch = theme::touch(ui.ctx());
            menu::bounded(ui, |ui| {
                let mut choose_view = |ui: &mut Ui| {
                    for view in &db.views {
                        let icon = theme::icon(ui, view_icon(view.layout), 15.0);
                        if menu::option(ui, view.id == *selected, (icon, &view.name), &view.name)
                            .clicked()
                        {
                            if *selected == view.id {
                                section = Some(SettingsPanel::View);
                            } else {
                                *selected = view.id;
                                *panel = None;
                            }
                            ui.close();
                        }
                    }
                };
                if touch {
                    choose_view(ui);
                } else {
                    ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, choose_view);
                }
                ui.separator();
                if !overflow && !touch {
                    menu::submenu(ui, Icon::Plus, "Add view", |ui| {
                        view_actions(ui, db, selected, &mut section);
                    });
                }
                if menu::action(ui, Icon::SlidersHorizontal, "View settings").clicked() {
                    section = Some(SettingsPanel::View);
                    ui.close();
                }
                if touch && !overflow {
                    // Keep touch actions in one scrolling menu. A second
                    // side-by-side menu cannot fit on a portrait phone.
                    if menu::action(ui, Icon::Columns3, "Properties").clicked() {
                        section = Some(SettingsPanel::Properties);
                        ui.close();
                    }
                    duplicate_view(ui, db, selected);
                }
                if delete_action(ui, db) {
                    delete = Some(*selected);
                }
                if touch && !overflow {
                    ui.separator();
                    crate::dialog::section(ui, "Add view");
                    add_view_options(ui, db, selected);
                }
            });
        })
        .0
        .accessible_name(format!("Saved views, {name}"))
        .on_hover_text(if overflow {
            "All views".to_owned()
        } else {
            name
        });
    if let Some(section) = section {
        *panel = Some(Dropdown::new(section, &trigger, false));
    }
    delete
}

fn add_view_menu(
    ui: &mut Ui,
    db: &mut Collection,
    selected: &mut Id,
    panel: &mut Option<Dropdown>,
) {
    let mut section = None;
    let trigger = menu::trigger(quiet_icon(ui, Icon::Plus))
        .ui(ui, |ui| {
            menu::bounded(ui, |ui| view_actions(ui, db, selected, &mut section));
        })
        .0
        .accessible_name("+ View")
        .on_hover_text("Add a saved view");
    if let Some(section) = section {
        *panel = Some(Dropdown::new(section, &trigger, false));
    }
}

fn add_view_options(ui: &mut Ui, db: &mut Collection, selected: &mut Id) {
    for layout in Layout::ALL {
        let name = layout.label();
        if menu::action(ui, view_icon(layout), name).clicked() {
            let mut title = name.to_owned();
            let mut suffix = 2;
            while db.views.iter().any(|view| view.name == title) {
                title = format!("{name} {suffix}");
                suffix += 1;
            }
            *selected = db.add_view(title, layout);
            ui.close();
        }
    }
}

fn view_actions(
    ui: &mut Ui,
    db: &mut Collection,
    selected: &mut Id,
    section: &mut Option<SettingsPanel>,
) {
    add_view_options(ui, db, selected);
    ui.separator();
    if menu::action(ui, Icon::Columns3, "Properties").clicked() {
        *section = Some(SettingsPanel::Properties);
        ui.close();
    }
    if menu::action(ui, Icon::SlidersHorizontal, "View settings").clicked() {
        *section = Some(SettingsPanel::View);
        ui.close();
    }
    duplicate_view(ui, db, selected);
}

fn duplicate_view(ui: &mut Ui, db: &mut Collection, selected: &mut Id) {
    if menu::action(ui, Icon::Copy, "Duplicate current view").clicked()
        && let Some(mut view) = db.views.iter().find(|v| v.id == *selected).cloned()
    {
        view.id = new_id();
        view.name = format!("{} copy", view.name);
        *selected = view.id;
        db.views.push(view);
        ui.close();
    }
}

fn quiet_icon(ui: &Ui, icon: Icon) -> Button<'static> {
    toolbar_icon(ui, icon, theme::palette().muted)
}

fn toolbar_icon(ui: &Ui, icon: Icon, color: Color32) -> Button<'static> {
    let touch = theme::touch(ui.ctx());
    Button::image(theme::icon(ui, icon, if touch { 19.0 } else { 17.0 }).tint(color))
        .frame_when_inactive(false)
        .min_size(egui::Vec2::splat(if touch { TOUCH_TARGET } else { 30.0 }))
}

pub(crate) fn view_icon(layout: Layout) -> Icon {
    match layout {
        Layout::Table => Icon::Table,
        Layout::Board => Icon::Columns3,
        Layout::List => Icon::List,
        Layout::Calendar => Icon::Calendar,
        Layout::Gallery => Icon::Gallery,
        Layout::Timeline => Icon::Timeline,
        Layout::Chart => Icon::Chart,
        Layout::Form => Icon::Glyph("form"),
        Layout::Pivot => Icon::Glyph("table-properties"),
        Layout::Heatmap => Icon::Glyph("grid-3x3"),
    }
}

struct ViewTab {
    width: f32,
    icon: f32,
    inset: f32,
    gap: f32,
    text: std::sync::Arc<egui::Galley>,
}

impl ViewTab {
    fn measure(ui: &Ui, view: &View, compact: bool, max_width: f32) -> Self {
        let (size, icon, inset, gap) = if compact {
            (14.0, 15.0, 2.0, 5.0)
        } else {
            (15.0, 16.0, 9.0, 7.0)
        };
        let padding = icon + gap + 2.0 * inset;
        let mut job = egui::text::LayoutJob::simple_singleline(
            view.name.clone(),
            egui::FontId::proportional(size),
            Color32::PLACEHOLDER,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_width - padding);
        let text = ui.painter().layout_job(job);
        let width = (text.size().x + padding).ceil().min(max_width);
        Self {
            width,
            icon,
            inset,
            gap,
            text,
        }
    }
}

fn view_tab(ui: &mut Ui, view: &View, selected: bool, metrics: &ViewTab) -> egui::Response {
    let ViewTab {
        width,
        icon,
        inset,
        gap,
        ..
    } = *metrics;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, TAB_HEIGHT), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Tab, ui.is_enabled(), selected, &view.name)
    });
    if ui.is_rect_visible(rect) {
        if response.hovered() && !selected {
            ui.painter().rect_filled(
                rect.shrink2(egui::vec2(0.0, 4.0)),
                5,
                theme::palette().hover,
            );
        }
        let center = rect.left_center() + egui::vec2(inset + icon * 0.5, 0.0);
        let tint = if selected {
            theme::palette().ink
        } else {
            theme::palette().muted
        };
        theme::icon(ui, view_icon(view.layout), icon)
            .tint(tint)
            .paint_at(
                ui,
                egui::Rect::from_center_size(center, egui::Vec2::splat(icon)),
            );
        let origin = center + egui::vec2(icon * 0.5 + gap, -metrics.text.size().y * 0.5);
        ui.painter().galley(origin, metrics.text.clone(), tint);
    }
    if selected {
        let rect = response.rect;
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 1.0,
            Stroke::new(2.0, theme::palette().accent),
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.shrink(2.0),
            4.0,
            Stroke::new(1.0, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
    }
    if metrics.text.elided {
        response.on_hover_text(&view.name)
    } else {
        response
    }
}

struct TableData<'a> {
    groups: Option<&'a grouping::Groups>,
    cache: &'a mut columns::Cache,
    workspace: &'a mut Workspace,
    collection: Id,
    computed: &'a mut ComputedValues,
    relation_targets: &'a RelationTargets,
    panel: &'a mut Option<Dropdown>,
}

pub(crate) fn visible_properties<'a>(db: &'a Collection, view: &View) -> Vec<&'a Property> {
    view.columns
        .iter()
        .filter_map(|&id| db.property(id).filter(|p| !p.archived))
        .collect()
}

pub(crate) fn title_label(view: &View) -> &str {
    match view.title_label() {
        name if name.trim().is_empty() => "Name",
        name => name,
    }
}

pub(crate) fn property_icon(property: &Property) -> Icon {
    if property.currency.is_some()
        && matches!(property.kind, PropertyKind::Rollup | PropertyKind::Number)
    {
        return Icon::Coins;
    }
    kind_icon(property.kind)
}

fn kind_icon(kind: PropertyKind) -> Icon {
    match kind {
        PropertyKind::Text => Icon::Type,
        PropertyKind::AiSummary => Icon::Glyph("sparkles"),
        PropertyKind::Url | PropertyKind::Relation => Icon::Link,
        PropertyKind::Select => Icon::CircleDot,
        PropertyKind::MultiSelect => Icon::Tags,
        PropertyKind::Date => Icon::Calendar,
        PropertyKind::Checkbox => Icon::CheckSquare,
        PropertyKind::Formula => Icon::FunctionSquare,
        PropertyKind::Rollup => Icon::RefreshCw,
        PropertyKind::AutoId => Icon::Glyph("list-ordered"),
        PropertyKind::Created => Icon::Glyph("calendar-plus"),
        PropertyKind::Edited => Icon::Glyph("file-clock"),
        PropertyKind::Files => Icon::Glyph("paperclip"),
        PropertyKind::Number => Icon::Hash,
    }
}

fn column(ui: &mut Ui, width: f32, height: f32, content: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_width(width);
            ui.set_min_height(height);
            content(ui);
        },
    );
}

mod board;
#[cfg(test)]
use board::{DraggedCard, board_card};

fn store_value(cells: &mut Cells, property: Id, value: Option<Value>) {
    if let Some(value) = value {
        cells.insert(property, value);
    } else {
        cells.remove(&property);
    }
}

enum CellLayout {
    Row,
    Form,
}

impl CellLayout {
    // The unused part of a table cell should behave like its compact widget.
    // Keep a single tab stop, and leave the record panel's layout alone.
    fn remaining_area(&self, ui: &Ui) -> Option<egui::Response> {
        let gap = ui.available_rect_before_wrap();
        (matches!(self, Self::Row) && gap.is_positive()).then(|| {
            ui.interact(gap, ui.make_persistent_id("cell-gap"), egui::Sense::CLICK)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
        })
    }

    fn number_label(&self, ui: &mut Ui, width: f32, label: Label) -> egui::Response {
        let align = match self {
            Self::Row => Align::Max,
            Self::Form => Align::Min,
        };
        ui.allocate_ui_with_layout(
            egui::vec2(width, 26.0),
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight)
                .with_main_align(align),
            |ui| ui.add(label.halign(align).truncate()),
        )
        .inner
    }
}

fn format_number(property: &Property, number: f64) -> String {
    let Some(prefix) = property.currency.as_deref().filter(|s| !s.is_empty()) else {
        return number.to_string();
    };
    if number.fract() == 0.0 {
        format!("{prefix}{number:.0}")
    } else {
        format!("{prefix}{number:.2}")
    }
}

pub(crate) fn record_value(
    w: &Workspace,
    db: &Collection,
    computed: &ComputedValues,
    page: Id,
    prop: &Property,
) -> String {
    if computed.error(page, prop.id).is_some() {
        return "Calculation error".into();
    }
    let Some(value) = computed.value(&db.records[&page], page, prop.id) else {
        return "—".into();
    };
    match value {
        Value::Relation(ids) => {
            let list = ids
                .iter()
                .filter(|&&id| !w.is_hidden(id))
                .map(|&id| w.item_name(id))
                .collect::<Vec<_>>();
            if list.is_empty() {
                "—".into()
            } else {
                list.join(", ")
            }
        }
        _ => display_value(prop, value, &w.pages),
    }
}

pub(crate) fn display_value(
    property: &Property,
    value: &Value,
    pages: &BTreeMap<Id, Page>,
) -> String {
    match value {
        Value::Number(number) => format_number(property, *number),
        _ => value.display_with_pages(&property.options, pages),
    }
}

fn number_cell(
    ui: &mut Ui,
    property: &Property,
    value: Option<&Value>,
    width: f32,
    layout: &CellLayout,
) -> Option<Option<Value>> {
    let edit = ui.make_persistent_id("cell-text");
    if ui.memory(|memory| memory.has_focus(edit)) {
        return text_value(
            ui,
            property.kind,
            value,
            width,
            TextFlow::Single("—"),
            &property.name,
            layout,
        );
    }
    ui.data_mut(|data| data.remove::<CellDraft>(edit));
    let text = match value {
        Some(Value::Number(number)) => format_number(property, *number),
        _ => "—".to_owned(),
    };
    let response = layout
        .number_label(
            ui,
            width,
            Label::new(RichText::new(&text).size(if width < 68.0 { 14.0 } else { 15.0 }))
                .sense(egui::Sense::click())
                .selectable(false),
        )
        .accessible_name(format!("{}: {text}", property.name))
        .on_hover_cursor(egui::CursorIcon::Text);
    if response.clicked() {
        ui.memory_mut(|memory| memory.request_focus(edit));
        ui.ctx().request_repaint();
    }
    let mut change = None;
    menu::context(&response).show(|ui| {
        if menu::action(ui, Icon::Eraser, "Clear value").clicked() {
            change = Some(None);
            ui.close();
        }
    });
    change
}

pub(crate) fn choice_colors(choice: Option<&Choice>) -> (Color32, Color32) {
    choice_palette(choice.map_or(ChoiceColor::Neutral, Choice::effective_color))
}

fn choice_palette(color: ChoiceColor) -> (Color32, Color32) {
    use Color32 as C;
    if theme::light() {
        use crate::{editor::TextColorUi as _, model::TextColor};
        let hue = match color {
            ChoiceColor::Neutral => return (theme::palette().muted, theme::palette().control),
            ChoiceColor::Red => TextColor::Red,
            ChoiceColor::Orange => TextColor::Orange,
            ChoiceColor::Lime => return (C::from_rgb(78, 101, 7), C::from_rgb(232, 243, 201)),
            ChoiceColor::Green => TextColor::Green,
            ChoiceColor::Blue => TextColor::Blue,
            ChoiceColor::Purple => TextColor::Purple,
            ChoiceColor::Pink => TextColor::Pink,
        };
        return (hue.foreground(), hue.background());
    }
    match color {
        ChoiceColor::Neutral => (theme::palette().muted, theme::palette().control),
        ChoiceColor::Red => (C::from_rgb(255, 125, 130), C::from_rgb(67, 38, 44)),
        ChoiceColor::Orange => (C::from_rgb(255, 175, 80), C::from_rgb(64, 48, 34)),
        ChoiceColor::Lime => (C::from_rgb(178, 207, 99), C::from_rgb(52, 60, 37)),
        ChoiceColor::Green => (C::from_rgb(83, 206, 155), C::from_rgb(30, 61, 52)),
        ChoiceColor::Blue => (C::from_rgb(116, 177, 255), C::from_rgb(32, 50, 77)),
        ChoiceColor::Purple => (C::from_rgb(190, 151, 255), C::from_rgb(55, 42, 76)),
        ChoiceColor::Pink => (C::from_rgb(249, 142, 197), C::from_rgb(71, 39, 59)),
    }
}

fn dot(color: Color32, size: f32) -> Atom<'static> {
    Atom::paint(egui::Vec2::splat(size), move |ui, args| {
        ui.painter().circle_filled(args.rect.center(), 4.0, color);
    })
}

fn selected_choice<'a>(property: &'a Property, value: Option<&Value>) -> Option<&'a Choice> {
    let Value::Select(id) = value? else {
        return None;
    };
    property.options.iter().find(|choice| choice.id == *id)
}

fn select_cell(
    ui: &mut Ui,
    property: &Property,
    value: Option<&Value>,
    width: f32,
    layout: &CellLayout,
) -> Option<Option<Value>> {
    let mut change = None;
    let option = selected_choice(property, value);
    let name = option.map_or("—", |option| option.name.as_str());
    let (color, tint) = choice_colors(option);
    let marker = dot(color, 9.0);
    let text = RichText::new(name)
        .size(if width < 115.0 { 13.0 } else { 13.5 })
        .color(theme::palette().ink);
    let button = match layout {
        CellLayout::Row => Button::new((marker, text))
            .fill(tint)
            .corner_radius(8)
            .min_size(egui::vec2(0.0, 24.0)),
        CellLayout::Form => Button::new((marker, text, theme::icon(ui, Icon::ChevronDown, 13.0)))
            .min_size(egui::vec2(width.min(128.0), 25.0))
            .fill(tint)
            .corner_radius(7),
    };
    let response = ui
        .add(button.gap(5.0).truncate())
        .accessible_name(format!("{}: {name}", property.name))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = match layout.remaining_area(ui) {
        Some(gap) => response.union(gap),
        None => response,
    };
    let popup = egui::Popup::menu(&response)
        .gap(5.0)
        .style(menu::style)
        .show(|ui| {
            ui.set_width(200.0);
            let empty = (
                theme::icon(ui, Icon::CircleSlash, 15.0).tint(theme::palette().muted),
                RichText::new("No value")
                    .size(14.0)
                    .color(theme::palette().muted),
            );
            if menu::option(ui, value.is_none(), empty, "No value").clicked() {
                change = Some(None);
                ui.close();
            }
            if !property.options.is_empty() {
                ui.separator();
            }
            ScrollArea::vertical()
                .max_height((ui.ctx().content_rect().height() - 92.).clamp(60., 265.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for choice in &property.options {
                        let selected = Value::Select(choice.id);
                        let marker = dot(choice_colors(Some(choice)).0, 15.0);
                        let content = (marker, RichText::new(&choice.name).size(14.0));
                        if menu::option(ui, value == Some(&selected), content, &choice.name)
                            .clicked()
                        {
                            change = Some(Some(selected));
                            ui.close();
                        }
                    }
                });
        });
    if popup.is_none() {
        response.on_hover_text(name);
    }
    change
}

#[derive(Clone, Copy)]
struct RecordCellContext<'a> {
    collection: Id,
    current: Id,
    pages: &'a BTreeMap<Id, Page>,
    targets: &'a RelationTargets,
    computed: &'a ComputedValues,
}

fn calculation_hint(property: &Property) -> &'static str {
    if property.kind == PropertyKind::Formula {
        "Edit formula"
    } else {
        "Edit rollup"
    }
}

fn cell(
    ui: &mut Ui,
    property: &Property,
    cells: &mut Cells,
    width: f32,
    layout: CellLayout,
    context: RecordCellContext<'_>,
) -> Option<egui::Response> {
    let value = cells.get(&property.id);
    let change = match property.kind {
        PropertyKind::AiSummary => {
            ai_summary::cell(ui, property, value, width, context);
            None
        }
        PropertyKind::Date => dates::cell(ui, value, width, &property.name),
        PropertyKind::Files => files::cell(ui, value, width, context.current, property.id),
        PropertyKind::AutoId | PropertyKind::Created | PropertyKind::Edited => {
            let text = value.map_or_else(|| "—".into(), |v| v.display(&[]));
            let hint = format!("{} · {} · Automatic", property.name, text);
            let label = Label::new(text).truncate();
            if property.kind == PropertyKind::AutoId {
                layout.number_label(ui, width, label).on_hover_text(hint);
            } else {
                ui.add_sized([width, 24.0], label).on_hover_text(hint);
            }
            None
        }
        PropertyKind::Select => select_cell(ui, property, value, width, &layout),
        PropertyKind::Number => number_cell(ui, property, value, width, &layout),
        PropertyKind::MultiSelect => multi_select_cell(ui, property, value, width),
        PropertyKind::Relation => relations::cell(
            ui,
            property,
            value,
            width,
            context.current,
            context.pages,
            context.targets,
        ),
        PropertyKind::Formula | PropertyKind::Rollup => {
            let error = context.computed.error(context.current, property.id);
            let display = error.map_or_else(
                || {
                    context
                        .computed
                        .value(cells, context.current, property.id)
                        .map_or_else(
                            || "—".to_owned(),
                            |value| display_value(property, value, context.pages),
                        )
                },
                |_| "Error".to_owned(),
            );
            let display_text = RichText::new(&display).size(if width < 68.0 { 14.0 } else { 15.0 });
            let display_text = if error.is_some() {
                display_text.color(ui.visuals().error_fg_color)
            } else {
                display_text
            };
            if matches!(layout, CellLayout::Row) {
                let hint = calculation_hint(property);
                let response =
                    layout
                        .number_label(
                            ui,
                            width,
                            Label::new(display_text)
                                .selectable(false)
                                .sense(egui::Sense::click()),
                        )
                        .accessible_name(format!("{hint} for {}: {display}", property.name))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(error.map_or_else(
                            || hint.to_owned(),
                            |message| format!("{message}\n{hint}"),
                        ));
                return response.clicked().then_some(response);
            }
            // The entire property row acts as one button in the record editor.
            layout
                .number_label(ui, width, Label::new(display_text).selectable(false))
                .accessible_name(format!("{}: {display}", property.name));
            None
        }
        PropertyKind::Url if matches!(layout, CellLayout::Form) && width >= 134.0 => {
            ui.horizontal(|ui| {
                let input_width = width - ui.spacing().item_spacing.x - 44.0;
                let change = text_value(
                    ui,
                    property.kind,
                    value,
                    input_width,
                    TextFlow::Single("https://…"),
                    &property.name,
                    &layout,
                );
                let saved_value = match &change {
                    Some(value) => value.as_ref(),
                    None => value,
                };
                if ui
                    .add_enabled(saved_value.is_some(), egui::Link::new("Open"))
                    .accessible_name(format!("Open {} URL", property.name))
                    .on_hover_text("Open saved URL in browser")
                    .clicked()
                    && let Some(value) = saved_value
                {
                    open_url(ui, value);
                }
                change
            })
            .inner
        }
        PropertyKind::Checkbox => {
            let mut checked = matches!(value, Some(Value::Checkbox(true)));
            let response = ui
                .add(egui::Checkbox::without_text(&mut checked).indeterminate(value.is_none()))
                .accessible_name(&property.name)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let mut change = response.changed().then_some(Some(Value::Checkbox(checked)));
            let response = if let Some(gap) = layout.remaining_area(ui) {
                if gap.clicked() {
                    change = Some(Some(Value::Checkbox(!checked)));
                }
                response.union(gap)
            } else {
                response
            };
            menu::context(&response).show(|ui| {
                if menu::action(ui, Icon::Eraser, "Clear value").clicked() {
                    change = Some(None);
                    ui.close();
                }
            });
            change
        }
        kind => {
            let flow = match kind {
                PropertyKind::Text if property.wrap_text => TextFlow::Wrapped,
                PropertyKind::Date => TextFlow::Single("YYYY-MM-DD"),
                PropertyKind::Url => TextFlow::Single("https://…"),
                _ => TextFlow::Single("—"),
            };
            text_value(ui, kind, value, width, flow, &property.name, &layout)
        }
    };
    if let Some(change) = change {
        if change.as_ref() != value && context.pages.contains_key(&context.current) {
            ui.data_mut(|d| {
                d.get_temp_mut_or_default::<BTreeSet<(Id, Id)>>(cell_changes_key())
                    .insert((context.collection, context.current));
            });
        }
        store_value(cells, property.id, change);
    }
    None
}

fn multi_select_cell(
    ui: &mut Ui,
    property: &Property,
    value: Option<&Value>,
    width: f32,
) -> Option<Option<Value>> {
    let mut selected = match value {
        Some(Value::MultiSelect(ids)) => ids.clone(),
        _ => Vec::new(),
    };
    let description = value.filter(|_| !selected.is_empty()).map_or_else(
        || "No value".to_owned(),
        |value| value.display(&property.options),
    );
    let visible_name = if selected.is_empty() {
        "—"
    } else {
        description.as_str()
    };
    let mut changed = false;
    menu::combo("multi-select")
        .width(width)
        .truncate()
        .selected_text(RichText::new(visible_name).size(14.0))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            if property.options.is_empty() {
                ui.weak("Add options in Properties.");
                return;
            }
            for choice in &property.options {
                let checked = selected.contains(&choice.id);
                if menu::choice(ui, checked, &choice.name).clicked() {
                    if checked {
                        selected.retain(|id| *id != choice.id);
                    } else {
                        selected.push(choice.id);
                    }
                    changed = true;
                }
            }
            ui.separator();
            if menu::enabled_action(ui, !selected.is_empty(), Icon::Eraser, "Clear selection")
                .clicked()
            {
                selected.clear();
                changed = true;
            }
        })
        .response
        .accessible_name(format!("{}: {description}", property.name));
    changed.then(|| (!selected.is_empty()).then_some(Value::MultiSelect(selected)))
}

fn open_url(ui: &Ui, value: &Value) {
    if let Value::Url(url) = value
        && let Some(Value::Url(url)) = Value::parse(PropertyKind::Url, url)
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

#[derive(Clone)]
struct CellDraft {
    before: Option<Value>,
    last_value: Option<Value>,
    text: String,
}

enum TextFlow {
    Single(&'static str),
    Wrapped,
}

/// Keep the caret's draft while a typed value cannot yet be parsed.
fn text_value(
    ui: &mut Ui,
    kind: PropertyKind,
    value: Option<&Value>,
    width: f32,
    flow: TextFlow,
    label: &str,
    layout: &CellLayout,
) -> Option<Option<Value>> {
    let id = ui.make_persistent_id("cell-text");
    let mut draft = ui
        .data(|d| d.get_temp::<CellDraft>(id))
        .filter(|draft| draft.last_value.as_ref() == value)
        .unwrap_or_else(|| CellDraft {
            before: value.cloned(),
            last_value: value.cloned(),
            text: value.map_or_else(String::new, |v| v.display(&[])),
        });
    let escape = ui.memory(|m| m.has_focus(id))
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    if escape {
        draft.text = draft
            .before
            .as_ref()
            .map_or_else(String::new, |v| v.display(&[]));
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    // A clipped URL can look like a different address. Ellipsize only the
    // unfocused rendering, leaving the complete buffer available for edits.
    let mut preview = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.as_str().to_owned(),
            egui::TextStyle::Body.resolve(ui.style()),
            theme::palette().ink,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((width - 6.0).max(1.0));
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let mut wrap = |ui: &Ui, text: &dyn egui::TextBuffer, space: f32| {
        wrapping::galley(ui, kind, text.as_str(), space)
    };
    let wrapped = matches!(flow, TextFlow::Wrapped);
    // Enter still accepts the edit. Shift+Enter adds an explicit line break.
    let finish = wrapped
        && !escape
        && ui.memory(|m| m.has_focus(id))
        && ui.input_mut(|i| {
            // consume_key(NONE, Enter) also accepts Shift+Enter.
            let before = i.events.len();
            i.events.retain(|event| {
                !matches!(event, egui::Event::Key {
                key: egui::Key::Enter, pressed: true, modifiers, ..
            } if modifiers.is_none())
            });
            before != i.events.len()
        });
    let mut editor = match flow {
        TextFlow::Single(hint) => TextEdit::singleline(&mut draft.text).hint_text(hint),
        TextFlow::Wrapped => TextEdit::multiline(&mut draft.text)
            .desired_rows(1)
            .hint_text("—")
            .layouter(&mut wrap)
            .return_key(egui::KeyboardShortcut::new(
                egui::Modifiers::SHIFT,
                egui::Key::Enter,
            )),
    }
    .id(id)
    // Keep focus until we have handled Escape and restored the old value.
    .event_filter(egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        escape: true,
        tab: false,
    })
    .desired_width(width);
    if matches!(layout, CellLayout::Row) {
        editor = editor
            .align(if kind == PropertyKind::Number {
                egui::Align2::RIGHT_CENTER
            } else {
                egui::Align2::LEFT_CENTER
            })
            .margin(egui::Margin::symmetric(wrapping::TEXT_MARGIN, 5));
        if !ui.memory(|memory| memory.has_focus(id)) {
            editor = editor.frame(Frame::new()).hint_text("—");
            if !wrapped {
                editor = editor.layouter(&mut preview);
            }
        }
    }
    let output = editor.show(ui);
    let mut response = output.response.response.accessible_name(label);
    if finish {
        response.surrender_focus();
    }
    crate::editor::block_field(&response);
    if output.galley.elided {
        response = response.on_hover_text(&draft.text);
    }
    let parsed = Value::parse(kind, &draft.text);
    let mut change = if escape {
        Some(draft.before.clone())
    } else if response.changed() {
        if draft.text.is_empty() && kind != PropertyKind::Text {
            Some(None)
        } else {
            parsed.clone().map(Some)
        }
    } else {
        None
    };
    if !draft.text.is_empty() && parsed.is_none() {
        let rect = response.rect;
        let color = ui.visuals().error_fg_color;
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            egui::Stroke::new(1.5, color),
        );
        response.clone().on_hover_text(match kind {
            PropertyKind::Date => "Enter a valid date as YYYY-MM-DD",
            PropertyKind::Url => "Enter an absolute HTTP or HTTPS URL",
            _ => "Enter a finite number",
        });
    }
    menu::context(&response).show(|ui| {
        if let Some(value @ Value::Url(_)) = &parsed
            && menu::action(ui, Icon::ExternalLink, "Open link").clicked()
        {
            open_url(ui, value);
            ui.close();
        }
        if menu::action(ui, Icon::Eraser, "Clear value").clicked() {
            change = Some(None);
            ui.memory_mut(|m| m.surrender_focus(id));
            ui.close();
        }
    });
    if let Some(change) = &change {
        draft.last_value.clone_from(change);
    }
    let focused = response.has_focus();
    ui.data_mut(|d| {
        if focused {
            d.insert_temp(id, draft);
        } else {
            d.remove::<CellDraft>(id);
        }
    });
    change
}
