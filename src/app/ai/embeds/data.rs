//! Read-only database projections shared by assistant cards and typed embeds.
use super::{Action, Spec, short};
use crate::{
    database::{
        Calculation, Collection, Field, FilterMode, Layout, Property, PropertyKind as Kind,
        Value as Cell, View, computed::ComputedValues,
    },
    database_ui, menu,
    model::{Id, Workspace},
    theme::{self, bold},
};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{self, Align, Button, Color32, Frame, Label, RichText, ScrollArea, Ui, vec2};
use std::collections::{BTreeMap, BTreeSet};

mod dates;
mod query;
mod records;
#[cfg(test)]
mod tests;

pub(super) fn view(w: &Workspace, spec: &Spec) -> Result<View> {
    query::resolve(query::collection(w, spec)?, spec)
}

pub(super) fn rows(w: &Workspace, spec: &Spec) -> Result<Vec<Id>> {
    Ok(Projection::new(w, query::collection(w, spec)?, spec)?.ids)
}

struct Data<'a> {
    w: &'a Workspace,
    db: &'a Collection,
    projection: &'a Projection,
}

impl std::ops::Deref for Data<'_> {
    type Target = Projection;
    fn deref(&self) -> &Projection {
        self.projection
    }
}

struct Projection {
    view: View,
    ids: Vec<Id>,
    hidden: BTreeSet<Id>,
    computed: ComputedValues,
}

impl Projection {
    fn new(w: &Workspace, db: &Collection, spec: &Spec) -> Result<Self> {
        let view = query::resolve(db, spec)?;
        let hidden = w.hidden_pages();
        let computed = ComputedValues::for_view_query(w, db, &hidden, &view, false);
        let mut ids = db.rows(&w.pages, &view, &computed);
        ids.retain(|id| !hidden.contains(id));
        if matches!(view.layout, Layout::Table | Layout::List)
            && let Some(p) = view
                .section_by
                .and_then(|id| db.property(id))
                .filter(|p| !p.archived)
        {
            let order = p
                .options
                .iter()
                .enumerate()
                .map(|(i, c)| (c.id, i))
                .collect::<BTreeMap<_, _>>();
            // Group without disturbing the view's sort order within a section.
            ids.sort_by_cached_key(|id| match db.records[id].get(&p.id) {
                Some(Cell::Select(choice)) => order.get(choice).copied().unwrap_or(usize::MAX),
                _ => usize::MAX,
            });
        }
        Ok(Self {
            view,
            ids,
            hidden,
            computed,
        })
    }

    fn fill(&mut self, w: &Workspace, db: &Collection, spec: &Spec, limit: usize) {
        let complete = matches!(spec.kind.as_str(), "metric" | "progress")
            || matches!(
                self.view.layout,
                Layout::Chart | Layout::Pivot | Layout::Heatmap | Layout::Board
            );
        let extra = spec
            .property
            .as_deref()
            .and_then(|s| query::property(db, s).ok())
            .map(|p| p.id);
        let visible = if complete {
            &self.ids[..]
        } else {
            &self.ids[..limit.min(self.ids.len())]
        };
        self.computed
            .populate(w, db, &self.hidden, visible.iter().copied(), |p| {
                self.view.columns.contains(&p.id)
                    || Some(p.id) == extra
                    || Some(p.id) == self.view.visual.axis_date
                    || self.view.visual.measure.is_some_and(|m| m.0 == p.id)
            });
    }
}

impl Data<'_> {
    fn props(&self) -> Vec<&Property> {
        self.view
            .columns
            .iter()
            .filter_map(|&id| self.db.property(id).filter(|p| !p.archived))
            .collect()
    }

    fn value(&self, page: Id, key: Id) -> Option<&Cell> {
        self.computed.value(self.db.records.get(&page)?, page, key)
    }

    fn text(&self, page: Id, p: &Property) -> String {
        display(self.w, self.db, &self.computed, page, p)
    }

    fn name(&self, field: Field) -> &str {
        match field {
            Field::Title => self.view.title_label(),
            Field::Property(id) => self.db.property(id).map_or("Missing", |p| p.name.as_str()),
        }
    }

    fn summary(&self, ui: &mut Ui, spec: &Spec) {
        let v = &self.view;
        let mut clauses = Vec::new();
        if spec.view.is_some() {
            clauses.push(v.name.clone());
        }
        clauses.push(if self.ids.len() == 1 {
            "1 record".into()
        } else {
            format!("{} records", self.ids.len())
        });
        if !v.manual_order() && (!spec.sorts.is_empty() || spec.view.is_some()) {
            clauses.extend(v.sorts.iter().map(|s| {
                format!(
                    "{} {}",
                    self.name(s.field),
                    if s.descending { "↓" } else { "↑" }
                )
            }));
        }
        ui.add(
            Label::new(
                RichText::new(clauses.join("  ·  "))
                    .size(12.5)
                    .color(theme::palette().muted),
            )
            .wrap(),
        );
        let conditions =
            database_ui::filter_labels(&v.filters, &v.groups, v.title_label(), &self.db.properties);
        if !conditions.is_empty() {
            let expr = conditions.join(if v.filter_mode == FilterMode::Any {
                " or "
            } else {
                " and "
            });
            ui.add(
                Label::new(
                    RichText::new(short(&expr, 320))
                        .size(13.)
                        .color(theme::palette().accent),
                )
                .wrap(),
            )
            .on_hover_text(expr);
        }
    }

    fn calculation(&self, measure: Option<(Id, Calculation)>) -> (String, String) {
        let Some((id, op)) = measure else {
            return ("Records".into(), self.ids.len().to_string());
        };
        let Some(p) = self.db.property(id) else {
            return ("Missing property".into(), "—".into());
        };
        let label = format!("{} · {}", p.name, op.label());
        let value = self
            .db
            .calculate(id, op, &self.ids, &self.computed)
            .map_or_else(
                || "—".into(),
                |n| {
                    if matches!(op, Calculation::CountFilled | Calculation::CountEmpty) {
                        n.to_string()
                    } else {
                        database_ui::display_value(p, &Cell::Number(n), &self.w.pages)
                    }
                },
            );
        (label, value)
    }

    fn progress(&self, ui: &mut Ui, spec: &Spec) -> Result<()> {
        let prop = if let Some(s) = spec.property.as_deref() {
            query::property(self.db, s)?
        } else {
            self.db
                .properties
                .iter()
                .find(|p| !p.archived && p.kind == Kind::Checkbox)
                .or_else(|| {
                    self.view
                        .group_by
                        .and_then(|id| self.db.property(id).filter(|p| !p.archived))
                })
                .context("Choose a checkbox or status property")?
        };
        let (expected, label) = match prop.result_kind(&self.db.properties) {
            Kind::Checkbox => (Cell::Checkbox(true), "Checked"),
            Kind::Select => {
                let name = spec
                    .query
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Done");
                let choice = prop
                    .options
                    .iter()
                    .find(|c| {
                        c.name.eq_ignore_ascii_case(name) || name.parse::<Id>().ok() == Some(c.id)
                    })
                    .context("Choose a completion status")?;
                (Cell::Select(choice.id), choice.name.as_str())
            }
            _ => bail!("Progress requires a checkbox or status property"),
        };
        let done = self
            .ids
            .iter()
            .filter(|&&id| self.value(id, prop.id) == Some(&expected))
            .count();
        let part = done as f32 / self.ids.len().max(1) as f32;
        ui.label(RichText::new(format!("{} · {label}", prop.name)).size(13.));
        ui.add(
            egui::ProgressBar::new(part)
                .text(format!(
                    "{done} / {}   ·   {:.0}%",
                    self.ids.len(),
                    100. * part
                ))
                .desired_height(19.),
        );
        Ok(())
    }
}

use crate::database_ui::record_value as display;

fn activate(response: egui::Response, id: Id, actions: &mut Vec<Action>) {
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(shortcut) = menu::page_shortcut(&response) {
        actions.push(Action::Shortcut(id, shortcut));
    } else if response.clicked() {
        actions.push(Action::Open(id));
    }
}

fn page_link(ui: &mut Ui, w: &Workspace, id: Id, width: f32, actions: &mut Vec<Action>) {
    let title = w.item_name(id);
    let r = ui
        .add_sized(
            [width.max(18.), row_height(ui)],
            Button::new((
                RichText::new(title)
                    .size(13.5)
                    .color(theme::palette().accent),
                egui::Atom::grow(),
            ))
            .frame_when_inactive(false)
            .truncate(),
        )
        .on_hover_text(title);
    activate(r, id, actions);
}

fn row_height(ui: &Ui) -> f32 {
    if theme::touch(ui.ctx()) { 36. } else { 26. }
}

fn text(ui: &mut Ui, s: &str, width: f32, tint: Color32) {
    ui.add_sized(
        [width.max(12.), row_height(ui)],
        Label::new(RichText::new(short(s, 180)).size(13.).color(tint))
            .truncate()
            .halign(Align::Min),
    )
    .on_hover_text(short(s, 1600));
}

// The current chat owns a small LRU. Database cards can be large, so
// scrolling through history must not retain one result set per message.
// A frozen card uses its own snapshot, even after the source has changed.
#[derive(Default)]
pub(in crate::app::ai) struct Cache {
    entries: Vec<Entry>,
    pub(super) revision: u64,
}

struct Entry {
    spec: Spec,
    snapshot: Option<Id>,
    day: chrono::NaiveDate,
    limit: usize,
    records: usize,
    projection: Projection,
}

impl Cache {
    pub(in crate::app::ai) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.entries.clear();
    }

    fn query<'a>(
        &'a mut self,
        w: &'a Workspace,
        spec: &Spec,
        limit: usize,
        snapshot: Option<Id>,
    ) -> Result<Data<'a>> {
        let db = query::collection(w, spec)?;
        let day = chrono::Local::now().date_naive();
        // A floating chat can draw after the editor removed a row, before
        // the notebook dispatches invalidations at the end of this frame.
        let records = db.records.len();
        let entry = if let Some(i) = self.entries.iter().position(|e| {
            e.snapshot == snapshot
                && e.day == day
                && e.limit == limit
                && e.records == records
                && e.spec == *spec
        }) {
            self.entries.remove(i)
        } else {
            let mut projection = Projection::new(w, db, spec)?;
            projection.fill(w, db, spec, limit);
            Entry {
                spec: spec.clone(),
                snapshot,
                day,
                limit,
                records,
                projection,
            }
        };
        if self.entries.len() == 8 {
            self.entries.remove(0);
        }
        self.entries.push(entry);
        Ok(Data {
            w,
            db,
            projection: &self.entries.last().unwrap().projection,
        })
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        spec: &Spec,
        actions: &mut Vec<Action>,
        snapshot: Option<Id>,
    ) -> Result<()> {
        if matches!(spec.kind.as_str(), "record" | "property") {
            return records::record(ui, w, spec);
        }
        if spec.kind == "comparison" {
            return records::comparison(ui, w, spec, actions);
        }
        let limit = spec.count(ui);
        let data = self.query(w, spec, limit, snapshot)?;
        render(ui, data, spec, actions)
    }
}

#[cfg(test)]
fn show(ui: &mut Ui, w: &Workspace, spec: &Spec, actions: &mut Vec<Action>) -> Result<()> {
    Cache::default().show(ui, w, spec, actions, None)
}

fn render(ui: &mut Ui, data: Data<'_>, spec: &Spec, actions: &mut Vec<Action>) -> Result<()> {
    let w = data.w;
    data.summary(ui, spec);
    let n = spec.count(ui).min(data.ids.len());
    match spec.kind.as_str() {
        "metric" => {
            let (label, value) = data.calculation(query::measure(data.db, spec)?);
            ui.add(
                Label::new(
                    RichText::new(value)
                        .font(bold(23.))
                        .color(theme::palette().ink),
                )
                .wrap(),
            );
            ui.label(RichText::new(label).color(theme::palette().muted).size(13.));
            return Ok(());
        }
        "progress" => return data.progress(ui, spec),
        _ => {}
    }
    if n == 0 {
        ui.weak("No matching records");
        return Ok(());
    }
    let height = if ui.available_width() > 500. {
        430.
    } else {
        270.
    };
    match data.view.layout {
        Layout::Chart => {
            let v = &data.view;
            let (label, _) = data.calculation(v.visual.measure);
            let axis = v
                .visual
                .axis_date
                .or(v.group_by)
                .and_then(|id| data.db.property(id))
                .map(|p| p.name.as_str())
                .unwrap_or("All");
            ui.add(Label::new(RichText::new(format!("{label} by {axis}")).size(13.)).wrap());
            if let Some(id) = database_ui::preview_chart(
                ui,
                v,
                data.db,
                &w.pages,
                &data.ids,
                &data.computed,
                height,
            ) {
                actions.push(Action::Open(id));
            }
        }
        Layout::Calendar | Layout::Timeline => dates::show(ui, &data, spec, n, actions)?,
        _ => records::show(ui, &data, n, actions),
    }
    if n < data.ids.len()
        && !matches!(
            data.view.layout,
            Layout::Chart | Layout::Calendar | Layout::Timeline | Layout::Board
        )
    {
        ui.weak(format!("Showing {n} of {} records", data.ids.len()));
    }
    Ok(())
}
