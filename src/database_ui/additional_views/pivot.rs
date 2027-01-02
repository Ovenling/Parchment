//! Sparse pivot cells retain the exact underlying record IDs. Aggregate
//! totals use the original records, so averages are weighted correctly.
use super::*;
use chrono::Datelike;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Group {
    Choice(usize, String),
    Month(i32, u32),
    Text(String),
    Empty,
    Total,
}

impl Group {
    fn from_field(report: &Report<'_>, axis: Option<&Property>, id: Id) -> Self {
        let Some(p) = axis else {
            return Self::Total;
        };
        let Some(value) = report.computed.value(&report.db.records[&id], id, p.id) else {
            return Self::Empty;
        };
        if let Some(day) = value.date() {
            return Self::Month(day.year(), day.month());
        }
        if let Value::Select(choice) = value
            && let Some((rank, choice)) =
                p.options.iter().enumerate().find(|(_, o)| o.id == *choice)
        {
            return Self::Choice(rank, choice.name.clone());
        }
        let text = value.display(&p.options);
        if text.trim().is_empty() {
            Self::Empty
        } else {
            Self::Text(text)
        }
    }
    fn label(&self) -> String {
        match self {
            Self::Choice(_, name) | Self::Text(name) => name.clone(),
            Self::Month(y, m) => format!("{y:04}-{m:02}"),
            Self::Empty => "No value".into(),
            Self::Total => "Total".into(),
        }
    }
}

type Key = (Group, Group);

#[derive(Default)]
struct Matrix {
    rows: Vec<Group>,
    cols: Vec<Group>,
    cells: BTreeMap<Key, Vec<Id>>,
}

impl Matrix {
    fn build(report: &Report<'_>, config: Visual, ids: &[Id]) -> Self {
        let axis = |field: Option<Id>| {
            field
                .and_then(|id| report.db.property(id))
                .filter(|p| Axis::Rows.valid(p, &report.db.properties))
        };
        let (row, col) = (axis(config.pivot_rows), axis(config.pivot_columns));
        let mut rows = BTreeSet::from([Group::Total]);
        let mut cols = rows.clone();
        let mut cells = BTreeMap::<Key, Vec<Id>>::new();
        for &id in ids {
            let a = Group::from_field(report, row, id);
            let b = Group::from_field(report, col, id);
            rows.insert(a.clone());
            cols.insert(b.clone());
            cells.entry((a.clone(), b.clone())).or_default().push(id);
            if row.is_some() {
                cells.entry((Group::Total, b)).or_default().push(id);
            }
            if col.is_some() {
                cells.entry((a, Group::Total)).or_default().push(id);
            }
            if row.is_some() && col.is_some() {
                cells
                    .entry((Group::Total, Group::Total))
                    .or_default()
                    .push(id);
            }
        }
        Self {
            rows: rows.into_iter().collect(),
            cols: cols.into_iter().collect(),
            cells,
        }
    }

    fn grid(&self, ui: &mut Ui, report: &Report<'_>, selected: &mut Option<Key>, height: f32) {
        const ROW: f32 = 32.;
        let canvas = ui.available_width();
        let head = (canvas * 0.30).clamp(68., 168.);
        let width = ((canvas - head - 2.) / self.cols.len() as f32).clamp(92., 182.);
        let size = vec2(
            head + width * self.cols.len() as f32,
            ROW * (self.rows.len() + 1) as f32,
        );
        ScrollArea::both()
            .id_salt("pivot-grid")
            .max_height(height)
            .min_scrolled_height(64.)
            .min_scrolled_width(24.)
            .auto_shrink([false, true])
            .show_viewport(ui, |ui, viewport| {
                let (_, table) = ui.allocate_space(size);
                let origin = table.min;
                let labels = origin + viewport.min.to_vec2();
                let top = labels.y + ROW;
                let left = labels.x + head;
                let mut clip = ui
                    .clip_rect()
                    .intersect(Rect::from_min_size(labels, viewport.size()));
                clip.min.x = left;
                clip.min.y = top;
                let cells = ui.painter().with_clip_rect(clip);
                let visible = |start: f32, span: f32, unit: f32, count: usize| {
                    let first = (start / unit).floor() as usize;
                    first..(first + 2 + (span / unit).ceil() as usize).min(count)
                };
                let cols = visible(viewport.min.x, viewport.width(), width, self.cols.len());
                let rows = visible(viewport.min.y, viewport.height(), ROW, self.rows.len());
                let heading = |rect: Rect, label: &str, accent: bool| {
                    ui.painter()
                        .rect_filled(rect.shrink(0.5), 3., theme::palette().surface);
                    extra_views::text(
                        ui,
                        rect.shrink2(vec2(9., 0.)),
                        label,
                        bold(13.),
                        if accent {
                            theme::palette().accent
                        } else {
                            theme::palette().nav_text
                        },
                    );
                    ui.interact(
                        rect,
                        ui.make_persistent_id((
                            "header",
                            rect.min.x.to_bits(),
                            rect.min.y.to_bits(),
                        )),
                        Sense::hover(),
                    )
                    .on_hover_text(label);
                };
                for i in rows {
                    let row = &self.rows[i];
                    let y = origin.y + (i + 1) as f32 * ROW;
                    for j in cols.clone() {
                        let col = &self.cols[j];
                        let key = (row.clone(), col.clone());
                        let point = origin + vec2(head + width * j as f32, ROW * (i + 1) as f32);
                        let rect = Rect::from_min_size(point, vec2(width, ROW)).shrink(0.5);
                        if !rect.intersects(clip) {
                            continue;
                        }
                        let total = *row == Group::Total || *col == Group::Total;
                        let mut fill = if total {
                            theme::palette().surface
                        } else {
                            theme::palette().inspector
                        };
                        let label = if let Some(ids) = self.cells.get(&key) {
                            let value = report.label(report.value(ids));
                            let hint = format!(
                                "{} · {}\n{} · {}",
                                row.label(),
                                col.label(),
                                value,
                                tools::count_label(ids.len())
                            );
                            let response = ui
                                .interact(
                                    rect.intersect(clip),
                                    ui.make_persistent_id(("pivot", i, j)),
                                    Sense::click(),
                                )
                                .accessible_name(&hint)
                                .on_hover_text(hint)
                                .on_hover_cursor(CursorIcon::PointingHand);
                            if response.clicked() {
                                *selected = (selected.as_ref() != Some(&key)).then(|| key.clone());
                            }
                            if selected.as_ref() == Some(&key) {
                                fill = theme::palette().tint;
                            } else if response.hovered() || response.has_focus() {
                                fill = theme::palette().hover;
                            }
                            value
                        } else {
                            "—".into()
                        };
                        cells.rect_filled(rect, 3., fill);
                        let ink = if selected.as_ref() == Some(&key) {
                            theme::palette().accent
                        } else if total {
                            theme::palette().ink
                        } else {
                            theme::palette().nav_text
                        };
                        cells.with_clip_rect(rect.intersect(clip)).text(
                            rect.right_center() - vec2(10., 0.),
                            egui::Align2::RIGHT_CENTER,
                            label,
                            if total {
                                bold(13.5)
                            } else {
                                FontId::proportional(13.5)
                            },
                            ink,
                        );
                    }
                    heading(
                        Rect::from_min_size(egui::pos2(labels.x, y), vec2(head, ROW)),
                        &row.label(),
                        *row == Group::Total,
                    );
                }
                for j in cols {
                    let col = &self.cols[j];
                    let x = origin.x + head + width * j as f32;
                    heading(
                        Rect::from_min_size(egui::pos2(x, labels.y), vec2(width, ROW)),
                        &col.label(),
                        *col == Group::Total,
                    );
                }
                heading(
                    Rect::from_min_size(labels, vec2(head, ROW)),
                    "Groups",
                    false,
                );
            });
    }
}

pub(in crate::database_ui) fn pivot(
    ui: &mut Ui,
    view: &View,
    db: &mut Collection,
    pages: &mut SharedMap<Page>,
    rows: ViewRows<'_>,
    height: f32,
    record: &mut RecordSelection,
) {
    let top = ui.next_widget_position().y;
    let mut config = view.visual;
    ui.horizontal_wrapped(|ui| {
        let available = ui.available_width();
        let width = if available >= 365. {
            ((available - 26.) / 3.).min(188.)
        } else {
            ((available - 12.) / 2.).max(80.)
        };
        Axis::Rows.picker(ui, &db.properties, &mut config, width);
        Axis::Columns.picker(ui, &db.properties, &mut config, width);
        measure_picker(ui, &db.properties, &mut config, width);
    });
    save_config(db, view, config);
    if rows.ids.is_empty() {
        ui.weak("No matching records");
        return;
    }
    let report = Report::new(db, rows.computed, config);
    let matrix = Matrix::build(&report, config, rows.ids);
    let id = ui.make_persistent_id(("pivot-source", config.pivot_rows, config.pivot_columns));
    let mut selected = ui
        .data(|d| d.get_temp::<Key>(id))
        .filter(|k| matrix.cells.contains_key(k));
    let body = (height - (ui.next_widget_position().y - top)).max(74.);
    let max = if selected.is_some() {
        (body * 0.58).max(74.)
    } else {
        body
    };
    matrix.grid(ui, &report, &mut selected, max);
    if let Some((a, b)) = &selected
        && let Some(ids) = matrix.cells.get(&(a.clone(), b.clone()))
    {
        let title = match (a, b) {
            (Group::Total, Group::Total) => "All matching records".to_owned(),
            (Group::Total, b) => b.label(),
            (a, Group::Total) => a.label(),
            _ => format!("{} · {}", a.label(), b.label()),
        };
        let list = extra_views::Records::new(db, pages, view, rows.computed);
        if details(
            ui,
            &list,
            &title,
            ids,
            height - (ui.next_widget_position().y - top),
            record,
        ) {
            selected = None;
        }
    }
    ui.data_mut(|d| {
        if let Some(k) = selected {
            d.insert_temp(id, k);
        } else {
            d.remove::<Key>(id);
        }
    });
}

#[test]
fn sparse_totals_and_drilldown_respect_filtered_order_and_weighted_averages() {
    let mut db = Collection::new("Sales");
    let status = db.properties[0].id;
    let choice = db.properties[0].options[0].id;
    let paid = db.add_property("Paid", PropertyKind::Checkbox);
    let amount = db.add_property("Amount", PropertyKind::Number);
    db.add_view("Summary", Layout::Pivot);
    let mut config = db.views.last().unwrap().visual;
    assert_eq!(config.pivot_rows, Some(status));
    assert_eq!(config.pivot_columns, Some(paid));
    config.measure = Some((amount, Calculation::Average));
    let mut pages = SharedMap::default();
    let [a, b, c, hidden] = ["A", "B", "C", "D"].map(|name| db.add_record(&mut pages, name));
    for (id, v) in [(a, 12.), (b, 16.), (c, 2.), (hidden, 280.)] {
        let cells = db.records.get_mut(&id).unwrap();
        cells.insert(amount, Value::Number(v));
        cells.insert(paid, Value::Checkbox(id != c));
        if id != c {
            cells.insert(status, Value::Select(choice));
        }
    }
    let values = ComputedValues::default();
    let report = Report::new(&db, &values, config);
    let matrix = Matrix::build(&report, config, &[c, b, a]);
    let total = &matrix.cells[&(Group::Total, Group::Total)];
    assert_eq!(total, &[c, b, a]);
    assert!((report.value(total).unwrap() - 10.).abs() < 0.001);
    let key = (matrix.rows[0].clone(), Group::Text("Checked".into()));
    assert_eq!(matrix.cells[&key], [b, a]);
    assert_eq!(report.value(&matrix.cells[&key]), Some(14.));
    assert_eq!(matrix.cells[&(Group::Empty, Group::Total)], [c]);
    assert!(!matrix.cells.contains_key(&(Group::Empty, key.1)));
}
