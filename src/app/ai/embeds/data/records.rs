use super::*;
use egui::{Layout as Flow, Sense};

fn owner(w: &Workspace, id: Id) -> Option<&Collection> {
    w.collections
        .values()
        .find(|db| db.records.contains_key(&id) && !w.is_hidden(db.id))
}

// A clipped label uses the compact row. A wrapped field keeps its newlines,
// consumes the same width and lets egui grow the enclosing row vertically.
fn cell(ui: &mut Ui, p: &Property, value: &str, width: f32, tint: Color32) {
    if p.wrap_text {
        ui.add_sized(
            [width.max(12.), row_height(ui)],
            Label::new(RichText::new(value).size(13.).color(tint))
                .wrap()
                .halign(Align::Min),
        );
    } else {
        text(ui, value, width, tint);
    }
}

pub(super) fn record(ui: &mut Ui, w: &Workspace, spec: &Spec) -> Result<()> {
    let id = spec.page_ref(w)?.id;
    let db = owner(w, id).context("Record unavailable")?;
    let computed = ComputedValues::for_record(w, db.id, id, &w.hidden_pages());
    if spec.kind == "property" {
        let p = query::property(db, spec.property.as_deref().context("Choose a property")?)?;
        ui.label(
            RichText::new(&p.name)
                .size(12.5)
                .color(theme::palette().muted),
        );
        let value = display(w, db, &computed, id, p);
        let label = Label::new(RichText::new(&value).font(bold(16.)));
        if p.wrap_text {
            ui.add(label.wrap());
        } else {
            ui.add(label.truncate()).on_hover_text(short(&value, 1600));
        }
        return Ok(());
    }
    let props = if spec.columns.is_empty() {
        db.properties
            .iter()
            .filter(|p| !p.archived && !p.hidden_in_record)
            .collect::<Vec<_>>()
    } else {
        spec.columns
            .iter()
            .filter(|s| !s.eq_ignore_ascii_case("Name") && !s.eq_ignore_ascii_case("Title"))
            .map(|key| query::property(db, key))
            .collect::<Result<Vec<_>>>()?
    };
    if let Some(bytes) = &w.pages[&id].cover {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 70.), Sense::hover());
        database_ui::preview_cover(ui, &w.pages[&id], bytes, rect);
    }
    ui.label(
        RichText::new(&db.name)
            .size(12.5)
            .color(theme::palette().muted),
    );
    let width = ui.available_width();
    let key = (width * 0.36).min(160.);
    let n = spec.count(ui);
    for p in props.iter().take(n) {
        ui.horizontal_top(|ui| {
            text(ui, &p.name, key, theme::palette().muted);
            let val = display(w, db, &computed, id, p);
            cell(ui, p, &val, ui.available_width(), theme::palette().ink);
        });
    }
    if props.len() > n {
        ui.weak(format!("{} more properties", props.len() - n));
    }
    Ok(())
}

pub(super) fn comparison(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    actions: &mut Vec<Action>,
) -> Result<()> {
    ensure!(spec.ids.len() >= 2, "Choose at least two pages or records");
    let hidden = w.hidden_pages();
    let mut cols = Vec::new();
    let mut names = spec.columns.clone();
    let mut regular = false;
    for &id in &spec.ids {
        let page = w
            .pages
            .get(&id)
            .filter(|_| !hidden.contains(&id))
            .context("A page is unavailable")?;
        let row = owner(w, id).map(|db| {
            if spec.columns.is_empty() {
                for p in db
                    .properties
                    .iter()
                    .filter(|p| !p.archived && !p.hidden_in_record)
                {
                    if !names.contains(&p.name) && names.len() < 64 {
                        names.push(p.name.clone())
                    }
                }
            }
            (db, ComputedValues::for_record(w, db.id, id, &hidden))
        });
        regular |= row.is_none();
        cols.push((page, row));
    }
    if regular && spec.columns.is_empty() {
        names.splice(..0, ["Excerpt".into(), "Blocks".into(), "Parent".into()]);
    }
    let name_width = 92.;
    let width = ((ui.available_width() - name_width - 10.) / cols.len() as f32).clamp(105., 260.);
    ScrollArea::horizontal()
        .id_salt("comparison")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(4., 3.);
            ui.horizontal(|ui| {
                text(ui, "Page", name_width, theme::palette().muted);
                for (p, _) in &cols {
                    page_link(ui, w, p.id, width, actions)
                }
            });
            for name in &names {
                ui.horizontal_top(|ui| {
                    text(ui, name, name_width, theme::palette().muted);
                    for (p, record) in &cols {
                        if let Some((db, computed)) = record
                            && let Ok(field) = query::property(db, name)
                        {
                            cell(
                                ui,
                                field,
                                &display(w, db, computed, p.id, field),
                                width,
                                theme::palette().ink,
                            );
                            continue;
                        }
                        let val = match name.to_ascii_lowercase().as_str() {
                            "excerpt" | "content" => p
                                .blocks
                                .iter()
                                .map(|b| b.text.plain())
                                .find(|s| !s.trim().is_empty())
                                .unwrap_or_default(),
                            "blocks" => p.blocks.len().to_string(),
                            "parent" => p
                                .parent
                                .map_or_else(|| "—".into(), |id| w.item_name(id).to_owned()),
                            "name" | "title" => p.display_title().to_owned(),
                            _ => "—".into(),
                        };
                        text(ui, &val, width, theme::palette().ink);
                    }
                });
            }
        });
    Ok(())
}

fn section(ui: &mut Ui, data: &Data<'_>, idx: usize, width: f32) {
    let Some(p) = data
        .view
        .section_by
        .and_then(|id| data.db.property(id))
        .filter(|p| !p.archived)
    else {
        return;
    };
    let current = choice(data, data.ids[idx], p.id);
    if idx > 0 && current == choice(data, data.ids[idx - 1], p.id) {
        return;
    }
    let (fg, _) = database_ui::choice_colors(current);
    let name = current.map_or("No value", |c| &c.name);
    text(ui, name, width, fg);
}

fn table(ui: &mut Ui, data: &Data<'_>, ids: &[Id], actions: &mut Vec<Action>) {
    let mut fields = data.view.table_fields();
    fields.retain(|field| match field {
        Field::Title => true,
        Field::Property(id) => data.db.property(*id).is_some_and(|p| !p.archived),
    });
    // Keep the title in sight in narrow chat panels. A long wrapped cell
    // outside the viewport shouldn't look like an empty 300-point-tall row.
    let capacity = 1 + ((ui.available_width() - 110.).max(0.) / 96.) as usize;
    let capacity = capacity.max(2);
    let extra = fields.len().saturating_sub(capacity);
    let key = ui.make_persistent_id(("all-columns", data.db.id));
    let all = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    if extra > 0 && !all {
        let mut remaining = capacity - 1;
        fields.retain(|field| {
            if *field == Field::Title {
                return true;
            }
            if remaining == 0 {
                return false;
            }
            remaining -= 1;
            true
        });
    }
    let space = 4.;
    let available = ui.available_width() - space * (fields.len() - 1) as f32;
    let name = (available / fields.len() as f32).clamp(100., 240.);
    let width = ((available - name) / (fields.len() - 1).max(1) as f32).clamp(70., 220.);
    let size = |field: Field| match field {
        Field::Title => name,
        Field::Property(id) if all && data.db.property(id).is_some_and(|p| p.wrap_text) => {
            width.max(196.)
        }
        _ => width,
    };
    ScrollArea::horizontal()
        .id_salt("table")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(space, 1.);
            ui.horizontal(|ui| {
                for &f in &fields {
                    text(ui, data.name(f), size(f), theme::palette().muted)
                }
            });
            for (i, &page) in ids.iter().enumerate() {
                section(ui, data, i, available.clamp(40., 240.));
                ui.push_id(page, |ui| {
                    ui.horizontal_top(|ui| {
                        for &f in &fields {
                            match f {
                                Field::Title => page_link(ui, data.w, page, size(f), actions),
                                Field::Property(id) => {
                                    let p = data.db.property(id).unwrap();
                                    let tint = choice(data, page, id)
                                        .map(|c| database_ui::choice_colors(Some(c)).0)
                                        .unwrap_or(theme::palette().ink);
                                    cell(ui, p, &data.text(page, p), size(f), tint);
                                }
                            }
                        }
                    });
                });
            }
            if fields
                .iter()
                .any(|f| matches!(f,Field::Property(id) if data.view.calculations.contains_key(id)))
                || data.view.title_calculation.is_some()
            {
                ui.horizontal(|ui| {
                    for &f in &fields {
                        let amount = match f {
                            Field::Title => data.view.title_calculation.map(|op| {
                                let filled = op == Calculation::CountFilled;
                                data.ids
                                    .iter()
                                    .filter(|id| data.w.pages[id].title.trim().is_empty() != filled)
                                    .count()
                                    .to_string()
                            }),
                            Field::Property(id) => data.view.calculations.get(&id).map(|&op| {
                                let (_, val) = data.calculation(Some((id, op)));
                                let op = match op {
                                    Calculation::CountEmpty => "Empty",
                                    Calculation::CountFilled => "Filled",
                                    Calculation::Average => "Avg",
                                    Calculation::Min => "Min",
                                    Calculation::Max => "Max",
                                    Calculation::Sum => "Sum",
                                };
                                format!("{op} {val}")
                            }),
                        };
                        text(
                            ui,
                            &amount.unwrap_or_default(),
                            size(f),
                            theme::palette().muted,
                        );
                    }
                });
            }
        });
    if extra > 0 {
        let caption = if all {
            "Show fewer columns".into()
        } else {
            format!(
                "Show {extra} more {}",
                if extra == 1 { "column" } else { "columns" }
            )
        };
        if ui.link(caption).clicked() {
            ui.data_mut(|d| d.insert_temp(key, !all));
        }
    }
}

pub(super) fn choice<'a>(
    data: &'a Data<'_>,
    id: Id,
    field: Id,
) -> Option<&'a crate::database::Choice> {
    let Cell::Select(selected) = data.value(id, field)? else {
        return None;
    };
    data.db
        .property(field)?
        .options
        .iter()
        .find(|c| c.id == *selected)
}

fn compact(ui: &mut Ui, data: &Data<'_>, page: Id, actions: &mut Vec<Action>) {
    let fields = data.props();
    let width = ui.available_width();
    let name = if fields.is_empty() {
        width
    } else {
        (width * 0.45).min(220.)
    };
    ui.horizontal_top(|ui| {
        page_link(ui, data.w, page, name, actions);
        if !fields.is_empty() {
            ui.vertical(|ui| {
                let mut compact = Vec::new();
                for field in fields {
                    let value = data.text(page, field);
                    if value == "—" || value.trim().is_empty() {
                        continue;
                    }
                    if field.wrap_text {
                        if !compact.is_empty() {
                            text(
                                ui,
                                &compact.join("  ·  "),
                                ui.available_width(),
                                theme::palette().muted,
                            );
                            compact.clear();
                        }
                        cell(
                            ui,
                            field,
                            &value,
                            ui.available_width(),
                            theme::palette().muted,
                        );
                    } else {
                        compact.push(value);
                    }
                }
                if !compact.is_empty() {
                    text(
                        ui,
                        &compact.join("  ·  "),
                        ui.available_width(),
                        theme::palette().muted,
                    );
                }
            });
        }
    });
}

fn tile(
    ui: &mut Ui,
    data: &Data<'_>,
    page: Id,
    width: f32,
    photo: bool,
    actions: &mut Vec<Action>,
) {
    Frame::new()
        .fill(theme::palette().paper)
        .inner_margin(7)
        .corner_radius(7)
        .show(ui, |ui| {
            let width = (width - 14.).max(38.);
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 1.;
            if photo && let Some(bytes) = &data.w.pages[&page].cover {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 52.), Sense::hover());
                database_ui::preview_cover(ui, &data.w.pages[&page], bytes, rect);
            }
            page_link(ui, data.w, page, width, actions);
            for prop in data
                .props()
                .into_iter()
                .filter(|p| photo || Some(p.id) != data.view.group_by)
                .take(3)
            {
                let val = data.text(page, prop);
                if val == "—" || val.is_empty() {
                    continue;
                }
                let tint = choice(data, page, prop.id).map_or(theme::palette().muted, |c| {
                    database_ui::choice_colors(Some(c)).0
                });
                let label = Label::new(RichText::new(&val).size(12.5).color(tint));
                ui.add(if prop.wrap_text {
                    label.wrap()
                } else {
                    label.truncate()
                })
                .on_hover_text(format!("{} · {}", prop.name, short(&val, 1600)));
            }
        });
}

fn board(ui: &mut Ui, data: &Data<'_>, n: usize, actions: &mut Vec<Action>) {
    let Some(p) = data.view.group_by.and_then(|id| data.db.property(id)) else {
        ui.weak("A board needs a select property.");
        return;
    };
    let mut lanes = BTreeMap::new();
    for &page in &data.ids {
        let lane = choice(data, page, p.id).map(|c| c.id);
        lanes.entry(lane).or_insert_with(Vec::new).push(page);
    }
    let width = ((ui.available_width() + 6.) / (lanes.len().max(1) as f32) - 6.).clamp(128., 216.);
    ScrollArea::horizontal()
        .id_salt("board")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.horizontal_top(|ui| {
                for lane in data.view.board_groups(&p.options) {
                    let Some(pages) = lanes.get(&lane) else {
                        continue;
                    };
                    let choice = lane.and_then(|id| p.options.iter().find(|c| c.id == id));
                    let (fg, bg) = database_ui::choice_colors(choice);
                    ui.allocate_ui_with_layout(vec2(width, 0.), Flow::top_down(Align::Min), |ui| {
                        Frame::new()
                            .fill(bg)
                            .inner_margin(5)
                            .corner_radius(8)
                            .show(ui, |ui| {
                                ui.set_width(width - 10.);
                                let label = format!(
                                    "{}  {}",
                                    choice.map_or("No value", |c| &c.name),
                                    pages.len()
                                );
                                text(ui, &label, width - 10., fg);
                                for &page in pages.iter().take(n) {
                                    tile(ui, data, page, width - 10., false, actions);
                                }
                                if pages.len() > n {
                                    ui.weak(format!("{} more", pages.len() - n));
                                }
                            });
                    });
                }
            });
        });
}

pub(super) fn show(ui: &mut Ui, data: &Data<'_>, n: usize, actions: &mut Vec<Action>) {
    let ids = &data.ids[..n];
    match data.view.layout {
        Layout::Board => board(ui, data, n, actions),
        Layout::List => {
            for (i, &page) in ids.iter().enumerate() {
                section(ui, data, i, ui.available_width());
                compact(ui, data, page, actions)
            }
        }
        Layout::Gallery => {
            let available = ui.available_width();
            let columns = (((available + 6.) / 146.) as usize)
                .clamp(1, 4)
                .min(ids.len());
            let width = (available + 6.) / columns as f32 - 6.;
            ui.spacing_mut().item_spacing.x = 6.;
            for row in ids.chunks(columns) {
                ui.horizontal_top(|ui| {
                    for &page in row {
                        ui.allocate_ui_with_layout(
                            vec2(width, 0.),
                            Flow::top_down(Align::Min),
                            |ui| {
                                tile(ui, data, page, width, true, actions);
                            },
                        );
                    }
                });
            }
        }
        _ => table(ui, data, ids, actions),
    }
}
