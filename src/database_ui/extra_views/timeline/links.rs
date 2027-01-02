use super::*;
use std::collections::BTreeSet;

pub(super) fn control(ui: &mut Ui, db: &mut Collection, view: &View) -> Option<Id> {
    let eligible = |p: &Property| {
        !p.archived && p.kind == PropertyKind::Relation && p.relation_target == Some(db.id)
    };
    let selected = view
        .visual
        .dependency
        .and_then(|id| db.property(id))
        .filter(|p| eligible(p));
    let mut field = selected.map(|p| p.id);
    let mut add = false;
    let icon = theme::icon(ui, Icon::Glyph("waypoints"), 16.0).tint(if field.is_some() {
        theme::palette().accent
    } else {
        theme::palette().muted
    });
    let button = if ui.available_width() > 426.0 {
        Button::new((
            icon,
            "Dependencies",
            theme::icon(ui, Icon::ChevronDown, 13.0).tint(theme::palette().muted),
        ))
    } else {
        Button::image(icon)
    };
    menu::trigger(button.frame_when_inactive(false).selected(field.is_some()))
        .ui(ui, |ui| {
            menu::prepare(ui);
            crate::dialog::section(ui, "Prerequisite relation");
            menu::choose(ui, &mut field, None, "Hide dependencies");
            for p in db.properties.iter().filter(|p| eligible(p)) {
                menu::choose(ui, &mut field, Some(p.id), p.name.as_str());
            }
            ui.separator();
            if menu::action(ui, Icon::Plus, "New dependency relation").clicked() {
                add = true;
                ui.close();
            }
            ui.set_max_width(240.0);
            let help = "Drag from a prerequisite’s dot to its dependent bar. Right-click a bar to edit links.";
            ui.add(Label::new(RichText::new(help).size(12.5).color(theme::palette().muted)).wrap());
        })
        .0.accessible_name("Timeline dependencies")
        .on_hover_text(selected.map_or_else(
            || "Show dependencies".to_string(),
            |p| format!("Dependencies · {}\nDrag between bars to link records", p.name)
        ));
    if add {
        let mut name = "Depends on".to_owned();
        let mut number = 2;
        while db.properties.iter().any(|p| p.name == name) {
            name = format!("Depends on {number}");
            number += 1;
        }
        field = Some(db.add_relation(name, db.id));
    }
    if field != view.visual.dependency
        && let Some(saved) = db.views.iter_mut().find(|v| v.id == view.id)
    {
        saved.visual.dependency = field;
    }
    field
}

fn dependencies(db: &Collection, page: Id, field: Id) -> &[Id] {
    match db.records.get(&page).and_then(|cells| cells.get(&field)) {
        Some(Value::Relation(ids)) => ids,
        _ => &[],
    }
}

fn conflict(db: &Collection, date: Id, page: Id, prerequisite: Id) -> bool {
    let schedule = |id| db.records.get(&id)?.get(&date)?.schedule();
    let (Some(current), Some(previous)) = (schedule(page), schedule(prerequisite)) else {
        return false;
    };
    let day = previous.end.unwrap_or(previous.start);
    let time = if previous.end.is_some() {
        previous.end_time
    } else {
        previous.time
    };
    day > current.start
        || (day == current.start
            && time
                .zip(current.time)
                .is_some_and(|(end, start)| end > start))
}

/// The underlying property is also editable as a normal relation. Reject
/// cycles created by the timeline and tolerate existing ones when rendering.
fn creates_cycle(db: &Collection, field: Id, page: Id, prerequisite: Id) -> bool {
    let mut pending = vec![prerequisite];
    let mut seen = BTreeSet::new();
    while let Some(at) = pending.pop() {
        if at == page {
            return true;
        }
        if seen.insert(at) {
            pending.extend(dependencies(db, at, field));
        }
    }
    false
}

fn toggle(db: &mut Collection, field: Id, page: Id, prerequisite: Id) {
    if !db.records.contains_key(&page) || !db.records.contains_key(&prerequisite) {
        return;
    }
    let mut ids = dependencies(db, page, field).to_vec();
    if let Some(index) = ids.iter().position(|&id| id == prerequisite) {
        ids.remove(index);
    } else if !creates_cycle(db, field, page, prerequisite) {
        ids.push(prerequisite);
    } else {
        return;
    }
    store_value(
        db.records.get_mut(&page).unwrap(),
        field,
        (!ids.is_empty()).then_some(Value::Relation(ids)),
    );
}

#[derive(Default)]
pub(super) struct Links {
    field: Option<Id>,
    bars: BTreeMap<Id, Rect>,
    drag: Option<(Id, bool)>,
    edit: Option<(Id, Id)>,
}

impl Links {
    pub(super) fn new(field: Option<Id>) -> Self {
        Self {
            field,
            ..Self::default()
        }
    }

    pub(super) fn menu(&mut self, ui: &mut Ui, records: &Records<'_>, id: Id, shown: &[Id]) {
        let Some(field) = self.field else {
            return;
        };
        menu::submenu(ui, Icon::Glyph("waypoints"), "Depends on", |ui| {
            menu::prepare(ui);
            let linked = dependencies(records.db, id, field);
            let candidates: Vec<_> = linked
                .iter()
                .copied()
                .chain(
                    shown
                        .iter()
                        .copied()
                        .filter(|other| *other != id && !linked.contains(other)),
                )
                .collect();
            if candidates.is_empty() {
                ui.weak("No other visible records");
            }
            ScrollArea::vertical().max_height(238.0).show_rows(
                ui,
                if theme::touch(ui.ctx()) {
                    crate::dialog::TOUCH_SIZE
                } else {
                    30.0
                },
                candidates.len(),
                |ui, range| {
                    for &other in &candidates[range] {
                        let on = linked.contains(&other);
                        let allowed = on || !creates_cycle(records.db, field, id, other);
                        let name = records
                            .pages
                            .get(&other)
                            .map_or("Missing record", Page::display_title);
                        if ui
                            .add_enabled_ui(allowed, |ui| menu::choice(ui, on, name))
                            .inner
                            .on_disabled_hover_text("This link would create a dependency cycle.")
                            .clicked()
                        {
                            self.edit = Some((id, other));
                            ui.close();
                        }
                    }
                },
            );
        });
    }

    pub(super) fn bar(&mut self, ui: &Ui, id: Id, rect: Rect, active: bool) {
        if self.field.is_none() {
            return;
        }
        self.bars.insert(id, rect);
        if !can_arrange(ui) {
            return;
        }
        let center = port(rect);
        let drag = ui
            .interact(
                Rect::from_center_size(center, Vec2::splat(13.0)),
                ui.make_persistent_id(("dependency", id)),
                Sense::drag(),
            )
            .on_hover_and_drag_cursor(CursorIcon::Crosshair)
            .on_hover_text("Drag to a dependent record");
        let released = drag.drag_stopped_by(PointerButton::Primary);
        if drag.dragged_by(PointerButton::Primary) || released {
            self.drag = Some((id, released));
        }
        if active || drag.hovered() || drag.dragged() || ui.rect_contains_pointer(rect.expand(6.0))
        {
            ui.painter().circle(
                center,
                4.5,
                theme::palette().accent,
                Stroke::new(1.5, theme::palette().paper),
            );
        }
    }

    pub(super) fn details(&self, ui: &mut Ui, records: &Records<'_>, date: Id, id: Id) {
        let Some(field) = self.field else {
            return;
        };
        let links = dependencies(records.db, id, field);
        if !links.is_empty() {
            ui.separator();
            ui.weak("Depends on");
        }
        for &other in links {
            let Some(p) = records.pages.get(&other) else {
                continue;
            };
            if conflict(records.db, date, id, other) {
                ui.colored_label(
                    theme::palette().danger,
                    format!("{} · finishes after this starts", p.display_title()),
                );
            } else {
                ui.label(p.display_title());
            }
        }
    }

    pub(super) fn show(&mut self, ui: &Ui, records: &Records<'_>, date: Id) {
        let Some(field) = self.field else {
            return;
        };
        for (&id, &to) in &self.bars {
            for &other in dependencies(records.db, id, field) {
                let Some(&from) = self.bars.get(&other) else {
                    continue;
                };
                let late = conflict(records.db, date, id, other);
                let color = if late {
                    theme::palette().danger
                } else {
                    theme::palette().accent
                };
                let highlight = ui.rect_contains_pointer(from) || ui.rect_contains_pointer(to);
                let stroke = Stroke::new(
                    if highlight { 2.0 } else { 1.35 },
                    if highlight {
                        color
                    } else {
                        color.gamma_multiply(0.76)
                    },
                );
                let start = port(from);
                let end = pos2(to.left() + 9.0, to.top() - 0.5);
                let elbow = if start.y < end.y {
                    (start.y + end.y) / 2.0
                } else {
                    start.y + 7.0
                };
                let mut path = vec![start, pos2(start.x, elbow)];
                if elbow > end.y {
                    let x = start.x.max(end.x) + 9.0;
                    path.extend([pos2(x, elbow), pos2(x, end.y - 7.0)]);
                }
                path.push(pos2(end.x, elbow.min(end.y - 7.0)));
                path.push(end);
                ui.painter().line(path, stroke);
                ui.painter().line(
                    vec![end - vec2(3.5, 4.5), end, end + vec2(3.5, -4.5)],
                    stroke,
                );
            }
        }
        let Some((source, released)) = self.drag else {
            return;
        };
        let Some(pointer) = ui.ctx().pointer_interact_pos() else {
            return;
        };
        let Some(&from) = self.bars.get(&source) else {
            return;
        };
        let target = self
            .bars
            .iter()
            .find(|(_, r)| r.contains(pointer) && ui.rect_contains_pointer(**r));
        let allowed = target.is_some_and(|(&id, _)| {
            id != source
                && !dependencies(records.db, id, field).contains(&source)
                && !creates_cycle(records.db, field, id, source)
        });
        let stroke = Stroke::new(
            2.0,
            if allowed || target.is_none() {
                theme::palette().accent
            } else {
                theme::palette().danger
            },
        );
        ui.painter().line_segment([port(from), pointer], stroke);
        if let Some((&id, &rect)) = target {
            ui.painter()
                .rect_stroke(rect, 5, stroke, StrokeKind::Inside);
            if allowed && released {
                self.edit = Some((id, source));
            }
        }
    }

    pub(super) fn apply(self, db: &mut Collection) {
        if let Some(field) = self.field
            && let Some((page, dependency)) = self.edit
        {
            toggle(db, field, page, dependency);
        }
    }
}

fn port(rect: Rect) -> egui::Pos2 {
    pos2(rect.right() - 11.0, rect.bottom())
}

#[test]
fn linking_records_refuses_cycles_and_unlinks_the_last_edge() {
    let mut db = Collection::new("Plan");
    let field = db.add_relation("Depends on", db.id);
    let mut pages = SharedMap::default();
    let [a, b, c] = ["A", "B", "C"].map(|s| db.add_record(&mut pages, s));
    toggle(&mut db, field, b, a);
    toggle(&mut db, field, c, b);
    toggle(&mut db, field, a, c);
    assert!(!db.records[&a].contains_key(&field));
    assert_eq!(dependencies(&db, c, field), [b]);
    toggle(&mut db, field, b, a);
    assert!(!db.records[&b].contains_key(&field));
    assert!(!creates_cycle(&db, field, a, c));
}
