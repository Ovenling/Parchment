//! Keep the default checklist local to the page. Alternative sources never
//! rewrite children, database rows or filters.
use super::*;
use crate::{database::PropertyKind, database_ui::DatabaseUi, model::Workspace};
use egui::{Button, DragValue, RichText as Label};
use parchment_core::widgets::progress::Source;
#[derive(Default)]
pub(super) struct Progress {
    pub done: usize,
    pub total: usize,
}

impl Progress {
    /// Folded tasks still count. Moving a checklist across section boundaries
    /// updates both sections without introducing a second persisted task list.
    pub fn read(blocks: &[Block], i: usize) -> Self {
        let mut progress = Self::default();
        if blocks[i].kind == BlockKind::Progress && blocks[i].progress.is_none() {
            for child in &blocks[i + 1..edit::subtree_end(blocks, i)] {
                if let BlockKind::Checklist { checked } = child.kind {
                    progress.total += 1;
                    progress.done += usize::from(checked);
                }
            }
        }
        progress
    }

    pub(super) fn meter(
        &self,
        ui: &mut Ui,
        block: &mut Block,
        locked: bool,
        host: &mut Host<'_>,
    ) -> bool {
        let mut add = false;
        if !locked {
            let mut selected = match block.progress.as_deref() {
                None => Mode::Checklist,
                Some(Source::Manual { .. }) => Mode::Manual,
                Some(Source::Database { .. }) => Mode::Database,
            };
            let old = selected;
            let separate = ui.available_width() < 410.;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5., 4.);
                menu::combo("progress-mode")
                    .width(120_f32.min(ui.available_width()))
                    .truncate()
                    .selected_text(selected.label())
                    .show_ui(ui, |ui| {
                        menu::prepare_combo(ui);
                        for mode in [Mode::Checklist, Mode::Manual, Mode::Database] {
                            menu::choose(ui, &mut selected, mode, mode.label());
                        }
                    })
                    .response
                    .accessible_name("Progress source");
                if selected != old {
                    block.progress = match selected {
                        Mode::Checklist => None,
                        Mode::Manual => Some(Box::new(Source::Manual {
                            value: 0.,
                            target: 100.,
                        })),
                        Mode::Database => Some(Box::new(Source::Database {
                            view: None,
                            property: None,
                            status: None,
                            target: 100.,
                        })),
                    };
                }
                match block.progress.as_deref_mut() {
                    None => {
                        add = ui
                            .add(
                                Button::new((
                                    theme::icon(ui, Icon::Plus, 14.).tint(theme::palette().accent),
                                    Label::new("Add task")
                                        .size(13.5)
                                        .color(theme::palette().accent),
                                ))
                                .frame_when_inactive(false),
                            )
                            .clicked();
                    }
                    Some(Source::Manual { value, target }) if !separate => {
                        number(ui, "Value", value, 0.);
                        number(ui, "Target", target, 0.000001);
                    }
                    Some(source @ Source::Database { .. }) => {
                        if ui.available_size_before_wrap().x < 120. {
                            ui.end_row();
                        }
                        host(ui, Embedded::ProgressView(source));
                    }
                    Some(_) => {}
                }
            });
            if separate
                && let Some(Source::Manual { value, target }) = block.progress.as_deref_mut()
            {
                ui.horizontal_wrapped(|ui| {
                    number(ui, "Value", value, 0.);
                    number(ui, "Target", target, 0.000001);
                });
            }
        }
        match block.progress.as_deref_mut() {
            None => bar(ui, self.done as f64, self.total as f64),
            Some(Source::Manual { value, target }) => bar(ui, *value, *target),
            Some(source @ Source::Database { .. }) => {
                host(ui, Embedded::Progress(source));
            }
        }
        add
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Checklist,
    Manual,
    Database,
}
impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Checklist => "Checklist",
            Self::Manual => "Manual",
            Self::Database => "Database",
        }
    }
}

fn number(ui: &mut Ui, name: &str, value: &mut f64, min: f64) {
    ui.allocate_ui_with_layout(
        vec2(129., 27.),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(Label::new(name).size(13.).color(theme::palette().muted));
            let old = *value;
            let field = ui
                .add_sized(
                    [74., 26.],
                    DragValue::new(value)
                        .range(min..=f64::MAX)
                        .max_decimals(6)
                        .update_while_editing(false),
                )
                .accessible_name(name);
            block_field(&field);
            if !value.is_finite() || *value < min {
                *value = old;
            }
        },
    );
}

fn bar(ui: &mut Ui, value: f64, target: f64) {
    let fraction = if target > 0. {
        (value / target).clamp(0., 1.) as f32
    } else {
        0.
    };
    let color = if fraction >= 1. {
        theme::palette().success
    } else {
        theme::palette().accent
    };
    let format = |v: f64| {
        format!("{v:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    };
    let amount = if target > 0. {
        format!("{} of {}", format(value), format(target))
    } else {
        "No items".to_owned()
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.;
        ui.label(
            Label::new(format!("{:.0}%", 100. * fraction))
                .font(theme::bold(13.5))
                .color(color),
        );
        let natural = ui
            .painter()
            .layout_no_wrap(amount.clone(), egui::FontId::proportional(13.), color)
            .size()
            .x
            + 2.;
        let width = natural.min((ui.available_width() - 45.).max(12.));
        ui.add_sized(
            [width, 22.],
            egui::Label::new(Label::new(&amount).size(13.).color(theme::palette().muted))
                .truncate()
                .halign(egui::Align::Min),
        )
        .on_hover_text(&amount);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width().max(5.), 7.), Sense::hover());
        ui.painter().rect_filled(rect, 4, theme::palette().line);
        if fraction > 0. {
            ui.painter().rect_filled(
                Rect::from_min_size(rect.min, vec2(rect.width() * fraction, rect.height())),
                4,
                color,
            );
        }
        response.on_hover_text(amount);
    });
}

pub(crate) fn view_picker(ui: &mut Ui, source: &mut Source, w: &Workspace) {
    let previous = source.view(w);
    let label = previous.map_or_else(
        || "Choose database view…".into(),
        |(db, v)| format!("{} · {}", db.name, v.name),
    );
    let Source::Database {
        view,
        property,
        status,
        ..
    } = source
    else {
        return;
    };
    let before = *view;
    menu::combo("progress-view")
        .width(ui.available_size_before_wrap().x)
        .truncate()
        .selected_text(&label)
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            let mut dbs: Vec<_> = w
                .collections
                .values()
                .filter(|db| !w.is_hidden(db.id))
                .collect();
            dbs.sort_by_cached_key(|db| db.name.to_lowercase());
            if dbs.is_empty() {
                ui.weak("Create a database first.");
            }
            for db in dbs {
                crate::dialog::section(ui, &db.name);
                for v in &db.views {
                    menu::choose(ui, view, Some(v.id), &v.name);
                }
            }
        })
        .response
        .accessible_name("Progress database view")
        .on_hover_text(label);
    if *view != before
        && !previous.is_some_and(|(db, _)| db.views.iter().any(|v| Some(v.id) == *view))
    {
        *property = None;
        *status = None;
    }
}

pub(crate) fn database(
    ui: &mut Ui,
    source: &mut Source,
    w: &Workspace,
    databases: &mut DatabaseUi,
    locked: bool,
) {
    let Some((db, v)) = source.view(w) else {
        if matches!(source, Source::Database { view: Some(_), .. }) {
            ui.weak("Database view unavailable.");
        }
        return;
    };
    if locked {
        ui.add(egui::Label::new(format!("{} · {}", db.name, v.name)).truncate());
    }
    let Source::Database {
        property,
        status,
        target,
        ..
    } = source
    else {
        return;
    };
    let field = |id: Option<Id>| id.and_then(|id| db.property(id)).filter(|p| !p.archived);
    let description = |field: &crate::database::Property| {
        if field.result_kind(&db.properties).is_numeric() {
            format!("Sum of {}", field.name)
        } else {
            field.name.clone()
        }
    };
    let name = field(*property).map_or_else(
        || {
            if property.is_some() {
                "Unavailable property".into()
            } else {
                "Record count".into()
            }
        },
        description,
    );
    let before = *property;
    ui.horizontal_wrapped(|ui| {
        if locked {
            ui.add(egui::Label::new(name).truncate());
        } else {
            menu::combo("measure")
                .width(if ui.available_width() >= 288. {
                    (ui.available_width() * 0.49).min(220.)
                } else {
                    ui.available_width()
                })
                .truncate()
                .selected_text(name)
                .show_ui(ui, |ui| {
                    menu::prepare_combo(ui);
                    menu::choose(ui, property, None, "Record count");
                    for p in db.properties.iter().filter(|p| !p.archived) {
                        let kind = p.result_kind(&db.properties);
                        if kind.is_numeric()
                            || matches!(kind, PropertyKind::Select | PropertyKind::Checkbox)
                        {
                            menu::choose(ui, property, Some(p.id), description(p));
                        }
                    }
                })
                .response
                .accessible_name("Measure progress by");
        }
        if before != *property {
            *status = None;
        }
        let prop = field(*property);
        if let Some(p) = prop
            && p.kind == PropertyKind::Select
        {
            let name = p
                .options
                .iter()
                .find(|opt| Some(opt.id) == *status)
                .map_or("Choose status…", |opt| opt.name.as_str());
            if locked {
                ui.add(egui::Label::new(name).truncate());
            } else {
                menu::combo("completion-status")
                    .width(if ui.max_rect().width() >= 288. {
                        (ui.max_rect().width() * 0.47).min(164.)
                    } else {
                        ui.max_rect().width()
                    })
                    .truncate()
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        menu::prepare_combo(ui);
                        for choice in &p.options {
                            menu::choose(ui, status, Some(choice.id), &choice.name);
                        }
                    })
                    .response
                    .accessible_name("Completed status");
            }
        } else if !locked
            && (property.is_none()
                || prop.is_some_and(|p| p.result_kind(&db.properties).is_numeric()))
        {
            number(ui, "Target", target, 0.000001);
        }
    });
    if let Some((value, total)) = databases.with_view_rows(w, db.id, v, |rows, computed, hidden| {
        source.measure(w, db, rows, computed, hidden)
    }) {
        bar(ui, value, total);
    } else {
        ui.weak("Choose an available property and completion value.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Collection;
    #[test]
    fn manual_and_database_progress_fit_narrow_blocks() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::configure(&ctx);
        let mut w = Workspace::default();
        let db = Collection::new("Book cloth");
        let view = Some(db.views[0].id);
        let property = Some(db.properties[0].id);
        let status = Some(db.properties[0].options[1].id);
        w.collections.insert(db.id, db);
        let mut failures = vec![];
        for source in [
            Source::Manual {
                value: 48.,
                target: 80.,
            },
            Source::Database {
                view,
                property,
                status,
                target: 100.,
            },
            Source::Database {
                view,
                property: None,
                status: None,
                target: 10.,
            },
        ] {
            for width in [142., 175., 215., 242., 285., 318., 339., 420., 780.] {
                let mut block = Block::of(BlockKind::Progress);
                block.progress = Some(Box::new(source.clone()));
                let output = ctx.run_ui(Default::default(), |ui| {
                    ui.set_width(width);
                    Progress::default().meter(ui, &mut block, false, &mut |ui, slot| {
                        match slot {
                            Embedded::ProgressView(source) => view_picker(ui, source, &w),
                            Embedded::Progress(source) => {
                                database(ui, source, &w, &mut DatabaseUi::default(), false)
                            }
                            _ => unreachable!(),
                        }
                        None
                    });
                    if ui.min_rect().width() > width + 1. {
                        failures.push((width, ui.min_rect().width(), source.clone()));
                    }
                });
                if matches!(source, Source::Database { .. }) {
                    let nodes = &output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes;
                    let bounds = |label: &str| {
                        nodes
                            .iter()
                            .find_map(|(_, n)| {
                                (n.label() == Some(label)).then(|| n.bounds()).flatten()
                            })
                            .unwrap()
                    };
                    let mode = bounds("Progress source");
                    let picker = bounds("Progress database view");
                    if width >= 285. {
                        assert!((picker.y0 - mode.y0).abs() <= 1., "{width}");
                        assert!(picker.x0 >= mode.x1);
                    }
                    assert!(
                        (picker.x1 - mode.x0 - width as f64).abs() <= 1.,
                        "{width} {picker:?}"
                    );
                }
                output.drop_without_applying_deltas();
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }
}
