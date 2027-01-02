//! Saved input and analysis views. Aggregates and their source rows are built
//! from the same filtered, searched and sorted IDs as the other layouts.
use super::*;
use crate::{database::visual::Visual, dialog};
use egui::{CursorIcon, FontId, Rect, Sense, StrokeKind, vec2};

mod form;
mod heatmap;
mod pivot;
pub(crate) use form::append_form_files;
pub(super) use form::form;
pub(super) use heatmap::heatmap;
pub(super) use pivot::pivot;

#[derive(Clone, Copy)]
enum Axis {
    Rows,
    Columns,
    Date,
}
impl Axis {
    fn label(self) -> &'static str {
        match self {
            Self::Rows => "Rows",
            Self::Columns => "Columns",
            Self::Date => "Date property",
        }
    }
    fn valid(self, field: &Property, props: &[Property]) -> bool {
        if field.archived {
            return false;
        }
        let kind = field.result_kind(props);
        match self {
            Self::Date => matches!(
                kind,
                PropertyKind::Date | PropertyKind::Created | PropertyKind::Edited
            ),
            Self::Rows | Self::Columns => !matches!(
                kind,
                PropertyKind::Files | PropertyKind::Relation | PropertyKind::MultiSelect
            ),
        }
    }
    fn picker(self, ui: &mut Ui, props: &[Property], config: &mut Visual, width: f32) {
        let (axis, exclude, icon, empty) = match self {
            Self::Rows => (
                &mut config.pivot_rows,
                config.pivot_columns,
                Icon::List,
                "All records",
            ),
            Self::Columns => (
                &mut config.pivot_columns,
                config.pivot_rows,
                Icon::Columns3,
                "No columns",
            ),
            Self::Date => (&mut config.axis_date, None, Icon::Calendar, "Choose date"),
        };
        let selected = props
            .iter()
            .find(|p| Some(p.id) == *axis && self.valid(p, props));
        let name = selected.map_or_else(|| empty.to_owned(), super::settings::property_name);
        menu::combo(("report-axis", self.label()))
            .width(width)
            .truncate()
            .selected_text((
                theme::icon(ui, icon, 14.).tint(theme::palette().muted),
                name.as_str(),
            ))
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                dialog::section(ui, self.label());
                if !matches!(self, Self::Date) {
                    menu::choose(ui, axis, None, empty);
                }
                for field in props
                    .iter()
                    .filter(|p| self.valid(p, props) && Some(p.id) != exclude)
                {
                    menu::choose(
                        ui,
                        axis,
                        Some(field.id),
                        super::settings::property_name(field),
                    );
                }
            })
            .response
            .accessible_name(self.label())
            .on_hover_text(format!("{} · {name}", self.label()));
    }
}

fn measure_picker(ui: &mut Ui, props: &[Property], config: &mut Visual, width: f32) {
    let label = config
        .measure
        .and_then(|(id, op)| {
            props
                .iter()
                .find(|p| p.id == id && !p.archived && p.result_kind(props).is_numeric())
                .map(|p| format!("{} · {}", op.label(), p.name))
        })
        .unwrap_or_else(|| "Count records".to_owned());
    menu::combo("report-measure")
        .width(width)
        .truncate()
        .selected_text((
            theme::icon(ui, Icon::Glyph("sigma"), 15.).tint(theme::palette().muted),
            label.as_str(),
        ))
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            dialog::section(ui, "Measure");
            menu::choose(ui, &mut config.measure, None, "Count records");
            for field in props
                .iter()
                .filter(|p| !p.archived && p.result_kind(props).is_numeric())
            {
                ui.separator();
                for op in [
                    Calculation::Sum,
                    Calculation::Average,
                    Calculation::Min,
                    Calculation::Max,
                ] {
                    menu::choose(
                        ui,
                        &mut config.measure,
                        Some((field.id, op)),
                        format!("{} · {}", op.label(), field.name),
                    );
                }
            }
        })
        .response
        .accessible_name("Measure")
        .on_hover_text(label);
}

pub(super) fn settings(ui: &mut Ui, view: &mut View, props: &[Property]) {
    let axes: &[Axis] = match view.layout {
        Layout::Form => {
            ui.checkbox(&mut view.visual.form_require_name, "Require a record name");
            ui.checkbox(
                &mut view.visual.form_open_record,
                "Open the record after submission",
            );
            ui.weak("Visible editable properties appear in the form, in the order below.");
            return;
        }
        Layout::Pivot => &[Axis::Rows, Axis::Columns],
        Layout::Heatmap => &[Axis::Date],
        _ => return,
    };
    for &axis in axes {
        super::settings::field(ui, axis.label(), |ui| {
            axis.picker(ui, props, &mut view.visual, ui.available_width());
        });
    }
    super::settings::field(ui, "Measure", |ui| {
        measure_picker(ui, props, &mut view.visual, ui.available_width());
    });
}

fn save_config(db: &mut Collection, view: &View, config: Visual) {
    if view.visual != config
        && let Some(saved) = db.views.iter_mut().find(|v| v.id == view.id)
    {
        saved.visual = config;
    }
}

struct Report<'a> {
    db: &'a Collection,
    computed: &'a ComputedValues,
    measure: Option<(&'a Property, Calculation)>,
}
impl<'a> Report<'a> {
    fn new(db: &'a Collection, computed: &'a ComputedValues, config: Visual) -> Self {
        let measure = config.measure.and_then(|(id, op)| {
            db.property(id)
                .filter(|p| !p.archived && p.result_kind(&db.properties).is_numeric())
                .map(|p| (p, op))
        });
        Self {
            db,
            computed,
            measure,
        }
    }
    fn value(&self, ids: &[Id]) -> Option<f64> {
        match self.measure {
            None => Some(ids.len() as f64),
            Some((field, op)) => self.db.calculate(field.id, op, ids, self.computed),
        }
    }
    fn label(&self, value: Option<f64>) -> String {
        let Some(n) = value else { return "—".into() };
        match self.measure {
            Some((p, _)) if p.currency.is_some() => format_number(p, n),
            _ if n.fract() == 0. => n.to_string(),
            _ => format!("{n:.2}"),
        }
    }
}

fn details(
    ui: &mut Ui,
    records: &extra_views::Records<'_>,
    title: &str,
    ids: &[Id],
    height: f32,
    record: &mut RecordSelection,
) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            close = dialog::icon_button(ui, Icon::X, "Close records", true).clicked();
            ui.label(
                RichText::new(tools::count_label(ids.len()))
                    .size(13.)
                    .color(theme::palette().muted),
            );
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(RichText::new(title).font(bold(14.))).truncate())
                    .on_hover_text(title);
            });
        });
    });
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.;
        ScrollArea::vertical()
            .id_salt(("view-records", title))
            .max_height((height - 38.).max(46.))
            .min_scrolled_height(44.)
            .auto_shrink([false, true])
            .show_rows(ui, 44., ids.len(), |ui, range| {
                for i in range {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
                    records.record_row(ui, rect, ids[i], Id::nil(), record);
                }
            });
    });
    close
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_layouts_save_and_remap_fields_on_database_copy() -> anyhow::Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Readings");
        let id = db.id;
        let when = db.add_property("When", PropertyKind::Date);
        let amount = db.add_property("Amount", PropertyKind::Number);
        let form = db.add_view("Entry", Layout::Form);
        db.views.last_mut().unwrap().visual.form_require_name = true;
        db.views.last_mut().unwrap().visual.form_open_record = true;
        db.add_view("Values", Layout::Pivot);
        db.views.last_mut().unwrap().visual.measure = Some((amount, Calculation::Average));
        db.add_view("Year", Layout::Heatmap);
        db.views.last_mut().unwrap().visual.heat_year = Some(2025);
        assert_eq!(db.views.last().unwrap().visual.axis_date, Some(when));
        w.collections.insert(id, db);
        let copied = w.duplicate(id, true)?;
        let db = &w.collections[&copied];
        let views = &db.views;
        assert_ne!(views[2].id, form);
        assert!(views[2].visual.form_require_name && views[2].visual.form_open_record);
        assert_eq!(views[3].visual.pivot_rows, Some(db.properties[0].id));
        assert_eq!(views[3].visual.pivot_columns, Some(db.properties[1].id));
        assert_eq!(
            views[3].visual.measure,
            Some((db.properties[2].id, Calculation::Average))
        );
        assert_eq!(views[4].visual.axis_date, Some(db.properties[1].id));
        assert_eq!(views[4].visual.heat_year, Some(2025));
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("reports.sqlite3");
        let (mut store, empty, _) = crate::storage::Store::open(&path)?;
        store.save(&empty, &w, None)?;
        drop(store);
        let (_, reopened, _) = crate::storage::Store::open(&path)?;
        assert_eq!(reopened, w);
        Ok(())
    }

    #[test]
    fn three_new_views_fit_narrow_panes_without_creating_records() {
        let mut db = Collection::new("Readings");
        let mut pages = SharedMap::default();
        let when = db.add_property("Measurement date", PropertyKind::Date);
        let amount = db.add_property("The long name of the measured value", PropertyKind::Number);
        let record = db.add_record(&mut pages, "One");
        db.records
            .get_mut(&record)
            .unwrap()
            .insert(when, Value::Date(chrono::Local::now().date_naive()));
        db.records
            .get_mut(&record)
            .unwrap()
            .insert(amount, Value::Number(3.));
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let computed = ComputedValues::default();
        let targets = RelationTargets::from_workspace(&Workspace::default(), db.id);
        for kind in [Layout::Pivot, Layout::Heatmap, Layout::Form] {
            db.add_view(kind.label(), kind);
            let mut view = db.views.last().unwrap().clone();
            view.visual.measure = Some((amount, Calculation::Average));
            for width in [218., 340., 481., 740.] {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 660.))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        let rows = ViewRows {
                            ids: &[record],
                            computed: &computed,
                        };
                        let mut selection = RecordSelection::default();
                        match kind {
                            Layout::Form => {
                                assert!(
                                    form(ui, &view, &mut db, &mut pages, &targets, rows, 512.)
                                        .open
                                        .is_none()
                                );
                            }
                            Layout::Pivot => {
                                pivot(ui, &view, &mut db, &mut pages, rows, 512., &mut selection)
                            }
                            Layout::Heatmap => {
                                heatmap(ui, &view, &mut db, &mut pages, rows, 512., &mut selection)
                            }
                            _ => unreachable!(),
                        }
                        assert!(
                            ui.min_rect().width() <= width + 1.,
                            "{kind:?} overflow at {width}: {:?}",
                            ui.min_rect()
                        );
                    },
                )
                .drop_without_applying_deltas();
            }
        }
        assert_eq!(db.records.len(), 1);
    }
}

#[cfg(test)]
mod interaction {
    use super::*;
    use chrono::NaiveDate;
    use egui::{Event, Pos2};

    #[test]
    fn report_cells_open_only_their_underlying_rows() {
        for layout in [Layout::Pivot, Layout::Heatmap] {
            let mut db = Collection::new("Readings");
            let date = db.add_property("When", PropertyKind::Date);
            let amount = db.add_property("Value", PropertyKind::Number);
            let mut pages = SharedMap::default();
            let a = db.add_record(&mut pages, "Visible");
            let b = db.add_record(&mut pages, "Other");
            for (id, day, n) in [(a, 1, 42.), (b, 2, 11.)] {
                let cells = db.records.get_mut(&id).unwrap();
                cells.insert(amount, Value::Number(n));
                cells.insert(
                    date,
                    Value::Date(NaiveDate::from_ymd_opt(2024, 1, day).unwrap()),
                );
            }
            db.add_view("Report", layout);
            let mut view = db.views.last().unwrap().clone();
            view.visual.heat_year = Some(2024);
            view.visual.pivot_rows = Some(amount);
            view.visual.pivot_columns = None;
            view.visual.measure = Some((amount, Calculation::Sum));
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut frame = |events| {
                let mut record = RecordSelection::default();
                let output = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(480.);
                        let render = if layout == Layout::Pivot {
                            pivot
                        } else {
                            heatmap
                        };
                        render(
                            ui,
                            &view,
                            &mut db,
                            &mut pages,
                            ViewRows {
                                ids: &[a, b],
                                computed: &ComputedValues::default(),
                            },
                            520.,
                            &mut record,
                        );
                    },
                );
                let mut labels = BTreeMap::new();
                for shape in &output.shapes {
                    match &shape.shape {
                        egui::Shape::Text(t) => {
                            let key = t.galley.job.text.clone();
                            let center = t.pos + t.galley.size() * 0.5;
                            if layout == Layout::Pivot && key == "42" && center.x > 150. {
                                labels.insert("cell".to_owned(), center);
                            }
                            labels.insert(key, center);
                        }
                        egui::Shape::Rect(r)
                            if layout == Layout::Heatmap
                                && r.fill == theme::palette().accent
                                && r.rect.width() == 10. =>
                        {
                            labels.insert("cell".to_owned(), r.rect.center());
                        }
                        _ => {}
                    }
                }
                output.drop_without_applying_deltas();
                (labels, record.open)
            };
            let initial = frame(vec![]).0;
            let mut click = |pos: Pos2| {
                let button = |pressed| Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(vec![Event::PointerMoved(pos), button(true)]);
                let opened = frame(vec![button(false)]).1;
                (frame(vec![]).0, opened)
            };
            let (details, opened) = click(initial["cell"]);
            assert_eq!(opened, None);
            assert!(!details.contains_key("Other"));
            assert_eq!(click(details["Visible"]).1, Some(a));
        }
    }
}
