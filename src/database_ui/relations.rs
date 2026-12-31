use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, Atom, Button, RichText, ScrollArea, Ui};

use crate::{
    database::{Property, PropertyKind, Value},
    menu,
    model::{Id, Page, Workspace},
    theme::{self, Icon},
};

pub(super) struct RelationTargets {
    records: BTreeMap<Id, Vec<Id>>,
    hidden: BTreeSet<Id>,
}

impl RelationTargets {
    pub(super) fn records(&self, id: Id) -> &[Id] {
        self.records.get(&id).map_or(&[], Vec::as_slice)
    }

    pub(super) fn from_workspace(workspace: &Workspace, source: Id) -> Self {
        let mut records = BTreeMap::new();
        if let Some(collection) = workspace.collections.get(&source) {
            for target in collection.properties.iter().filter_map(relation_target) {
                if let Some(target_collection) = workspace.collections.get(&target)
                    && !workspace.is_hidden(target)
                {
                    records
                        .entry(target)
                        .or_insert_with(|| target_collection.records.keys().copied().collect());
                }
            }
        }
        Self {
            records,
            hidden: workspace.hidden_pages(),
        }
    }

    pub(super) fn is_hidden(&self, page: Id) -> bool {
        self.hidden.contains(&page)
    }

    pub(super) fn hidden_pages(&self) -> &BTreeSet<Id> {
        &self.hidden
    }

    pub(super) fn names(&self, ids: &[Id], pages: &BTreeMap<Id, Page>) -> String {
        ids.iter()
            .map(|&id| self.record_label(id, pages, None))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn record_label(&self, id: Id, pages: &BTreeMap<Id, Page>, current: Option<Id>) -> String {
        match pages.get(&id) {
            Some(page) if self.is_hidden(id) => format!("{} (in Trash)", page.display_title()),
            Some(page) if current == Some(id) => format!("{} (this record)", page.display_title()),
            Some(page) => page.display_title().to_owned(),
            None => "Missing record".to_owned(),
        }
    }
}

fn relation_target(property: &Property) -> Option<Id> {
    if property.kind == PropertyKind::Relation && !property.archived {
        property.relation_target
    } else {
        None
    }
}

pub(super) fn settings(ui: &mut Ui, w: &mut Workspace, source: Id, property: Id) {
    use super::settings::field;
    let Some(p) = w.collections[&source].property(property) else {
        return;
    };
    let Some(target) = p.relation_target else {
        return;
    };
    let current = p.inverse;
    let available = !w.is_hidden(target);
    field(ui, "Related to", |ui| {
        let name = if available {
            w.item_name(target)
        } else {
            "Database in Trash"
        };
        ui.add(egui::Label::new(name).truncate())
            .on_hover_text(name);
    });
    let mut pair = None;
    let mut off = false;
    field(ui, "Two-way", |ui| {
        menu::combo("inverse")
            .selected_text(if current.is_some() { "On" } else { "Off" })
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                if current.is_some() {
                    if menu::action(ui, Icon::X, "Disconnect properties")
                        .on_hover_text("Keep both columns and their values independently")
                        .clicked()
                    {
                        off = true;
                        ui.close();
                    }
                    return;
                }
                if menu::enabled_action(ui, available, Icon::Plus, "New reverse property")
                    .on_hover_text("Create a column in the related database with existing links")
                    .clicked()
                {
                    pair = Some(None);
                    ui.close();
                }
                if !available {
                    return;
                }
                let mut candidates = w.collections[&target]
                    .properties
                    .iter()
                    .filter(|other| {
                        other.id != property
                            && relation_target(other) == Some(source)
                            && other.inverse.is_none()
                    })
                    .peekable();
                if candidates.peek().is_some() {
                    ui.separator();
                    crate::dialog::section(ui, "Merge existing links");
                }
                for other in candidates {
                    if menu::action(ui, Icon::Glyph("arrow-left-right"), &other.name)
                        .on_hover_text("Pair these two columns using all links from both")
                        .clicked()
                    {
                        pair = Some(Some(other.id));
                        ui.close();
                    }
                }
            })
            .response
            .accessible_name("Two-way relation");
    });
    if off {
        w.unpair_relation(source, property);
    } else if let Some(id) = pair {
        w.pair_relation(source, property, id);
    } else if let Some(id) = current
        && available
        && let Some(other) = w
            .collections
            .get_mut(&target)
            .and_then(|db| db.properties.iter_mut().find(|p| p.id == id))
    {
        field(ui, "Reverse", |ui| {
            let name = ui
                .add(theme::search_field(&mut other.name, "Property name"))
                .accessible_name("Reverse property name")
                .on_hover_text("Rename the property in the related database");
            crate::editor::block_field(&name);
        });
    }
}

#[derive(Clone, Default)]
struct Search {
    query: String,
    cursor: Option<usize>,
}

struct Candidate {
    id: Id,
    label: String,
}

struct Choices {
    rows: Vec<Candidate>,
    linked: usize,
}

impl Choices {
    fn new(
        ids: &[Id],
        property: &Property,
        current: Id,
        pages: &BTreeMap<Id, Page>,
        targets: &RelationTargets,
        query: &str,
    ) -> Self {
        let needle = query.trim().to_lowercase();
        let matching = |&id: &Id| {
            let label = targets.record_label(id, pages, Some(current));
            (needle.is_empty() || label.to_lowercase().contains(&needle))
                .then_some(Candidate { id, label })
        };
        // Existing links remain removable in Trash. Never offer an unavailable,
        // already linked or self target as a new link.
        let mut rows: Vec<_> = ids.iter().filter_map(matching).collect();
        let linked = rows.len();
        let selected: BTreeSet<Id> = ids.iter().copied().collect();
        rows.extend(
            relation_target(property)
                .and_then(|target| targets.records.get(&target))
                .into_iter()
                .flatten()
                .filter(|&&id| {
                    id != current
                        && !selected.contains(&id)
                        && !targets.is_hidden(id)
                        && pages.contains_key(&id)
                })
                .filter_map(matching),
        );
        rows[linked..].sort_by_cached_key(|item| (item.label.to_lowercase(), item.id));
        Self { rows, linked }
    }

    fn first_match(&self) -> Option<usize> {
        if self.linked < self.rows.len() {
            Some(self.linked)
        } else if self.linked > 0 {
            Some(0)
        } else {
            None
        }
    }
}

const ROW: f32 = 31.0;

fn cell_button(
    ui: &mut Ui,
    ids: &[Id],
    label: &str,
    width: f32,
    pages: &BTreeMap<Id, Page>,
    targets: &RelationTargets,
) -> egui::Response {
    let (icon, title, color) = if let Some(&first) = ids.first() {
        let icon = crate::page_icons::image(
            ui,
            pages.get(&first).and_then(|page| page.icon.as_deref()),
            Icon::FileText,
            15.0,
            theme::palette().muted,
        );
        (
            icon,
            targets.record_label(first, pages, None),
            theme::palette().ink,
        )
    } else {
        (
            theme::icon(ui, Icon::Plus, 14.0).tint(theme::palette().muted),
            "Link".into(),
            theme::palette().muted,
        )
    };
    let mut button = Button::new((
        icon,
        RichText::new(title).size(14.0).color(color),
        Atom::grow(),
    ))
    .frame_when_inactive(false)
    .gap(6.0)
    .truncate();
    if ids.len() > 1 {
        button = button.right_text(
            RichText::new(format!("+{}", ids.len() - 1))
                .size(12.0)
                .color(theme::palette().muted),
        );
    }
    let description = if ids.is_empty() {
        "Link a record".to_owned()
    } else {
        targets.names(ids, pages)
    };
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding.x = 4.0;
            ui.add_sized([width, 27.0], button)
        })
        .inner
        .accessible_name(format!("{label}: {description}"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response)) {
        response
    } else {
        response.on_hover_text(description)
    }
}

pub(super) fn cell(
    ui: &mut Ui,
    property: &Property,
    value: Option<&Value>,
    width: f32,
    current: Id,
    pages: &BTreeMap<Id, Page>,
    targets: &RelationTargets,
) -> Option<Option<Value>> {
    let ids = match value {
        Some(Value::Relation(ids)) => ids.as_slice(),
        _ => &[],
    };
    let trigger = cell_button(ui, ids, &property.name, width, pages, targets);
    let state_id = trigger.id.with("relation-picker");
    let field_id = state_id.with("query");
    let mut change = None;
    let screen = ui.ctx().content_rect().shrink(6.0);
    let popup_width = screen.width().clamp(180.0, 328.0);
    let room = (trigger.rect.top() - screen.top()).max(screen.bottom() - trigger.rect.bottom());
    let frame = egui::Frame::popup(ui.style())
        .corner_radius(9)
        .inner_margin(7)
        .fill(theme::palette().surface)
        .stroke(egui::Stroke::new(1.0, theme::palette().line));
    let popup = egui::Popup::menu(&trigger)
        .gap(5.0)
        .width(popup_width)
        .style(menu::style)
        .frame(frame)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(popup_width - frame.total_margin().sum().x);
            ui.spacing_mut().item_spacing.y = 3.0;
            let stored = ui.data_mut(|d| d.remove_temp::<Search>(state_id));
            let fresh = stored.is_none();
            let mut state = stored.unwrap_or_default();
            if fresh {
                ui.memory_mut(|memory| memory.request_focus(field_id));
            }
            let (up, down, enter) = if !fresh && ui.memory(|m| m.has_focus(field_id)) {
                ui.input_mut(|input| {
                    let mut take = |key| input.consume_key(egui::Modifiers::NONE, key);
                    (
                        take(egui::Key::ArrowUp),
                        take(egui::Key::ArrowDown),
                        take(egui::Key::Enter),
                    )
                })
            } else {
                (false, false, false)
            };
            let field = search_field(ui, field_id, &property.name, &mut state.query);
            // Egui temporarily disables widgets during the popup sizing pass.
            if fresh && !field.has_focus() {
                field.request_focus();
            }
            super::remember_local_undo(ui, &field);
            let choices = Choices::new(ids, property, current, pages, targets, &state.query);
            let count = choices.rows.len();
            if field.changed() {
                state.cursor = choices.first_match();
            }
            if count == 0 {
                state.cursor = None;
            } else if up {
                state.cursor = Some(state.cursor.map_or(count - 1, |i| i.saturating_sub(1)));
            } else if down {
                state.cursor = Some(state.cursor.map_or(0, |i| (i + 1).min(count - 1)));
            }
            state.cursor = state.cursor.filter(|&i| i < count);
            let mut picked = enter
                .then(|| state.cursor.or_else(|| choices.first_match()))
                .flatten();
            let mut clear = false;
            let selected_header = usize::from(choices.linked > 0);
            let available_header = usize::from(choices.linked < count);
            let total_rows = count + selected_header + available_header;
            if total_rows == 0 {
                ui.add_space(5.0);
                ui.weak(if state.query.trim().is_empty() {
                    "No records to link"
                } else {
                    "No matching records"
                });
                ui.add_space(5.0);
            } else {
                let stride = ROW + ui.spacing().item_spacing.y;
                let limit = ((room - 60.0) / stride).floor().clamp(2.0, 10.0);
                let mut scroll = ScrollArea::vertical()
                    .id_salt("relation-candidates")
                    .min_scrolled_height(ROW)
                    .max_height(limit * stride - ui.spacing().item_spacing.y)
                    .auto_shrink([false, true]);
                if fresh || field.changed() {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                if (up || down || field.changed())
                    && let Some(i) = state.cursor
                {
                    let row = i + selected_header + usize::from(i >= choices.linked);
                    scroll = scroll.vertical_scroll_offset(
                        row.saturating_sub(limit as usize / 2) as f32 * stride,
                    );
                }
                scroll.show_rows(ui, ROW, total_rows, |ui, range| {
                    for row in range {
                        if selected_header == 1 && row == 0 {
                            let count = if choices.linked == ids.len() {
                                ids.len().to_string()
                            } else {
                                format!("{} of {}", choices.linked, ids.len())
                            };
                            clear = group_header(
                                ui,
                                "Linked",
                                count,
                                ids.len() > 1 && state.query.trim().is_empty(),
                            );
                        } else if row == selected_header + choices.linked {
                            group_header(
                                ui,
                                "Available",
                                (count - choices.linked).to_string(),
                                false,
                            );
                        } else {
                            let linked = row < selected_header + choices.linked;
                            let i = row - selected_header - usize::from(!linked);
                            if candidate_button(
                                ui,
                                &choices.rows[i],
                                pages,
                                linked,
                                state.cursor == Some(i),
                            ) {
                                picked = Some(i);
                            }
                        }
                    }
                });
            }
            if clear {
                change = Some(None);
            } else if let Some(index) = picked {
                let id = choices.rows[index].id;
                let mut selected = ids.to_vec();
                if index < choices.linked {
                    selected.retain(|&candidate| candidate != id);
                } else {
                    selected.push(id);
                }
                change = Some((!selected.is_empty()).then_some(Value::Relation(selected)));
            }
            if change.is_some() {
                state.cursor = None;
                field.request_focus();
                ui.ctx().request_repaint();
            }
            ui.data_mut(|d| d.insert_temp(state_id, state));
        });
    if popup.is_none() {
        ui.data_mut(|d| d.remove::<Search>(state_id));
    }
    change
}

fn search_field(ui: &mut Ui, id: egui::Id, name: &str, query: &mut String) -> egui::Response {
    egui::Frame::new()
        .fill(theme::palette().control)
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 25.0;
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.add(theme::icon(ui, Icon::Search, 15.0).tint(theme::palette().muted));
                ui.add(
                    theme::search_field(query, "Search records")
                        .id(id)
                        .frame(egui::Frame::new())
                        .margin(egui::Margin::ZERO)
                        .event_filter(egui::EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            ..Default::default()
                        })
                        .desired_width(ui.available_width()),
                )
                .accessible_name(format!("Find a record to link in {name}"))
            })
            .inner
        })
        .inner
}

fn group_header(ui: &mut Ui, label: &str, count: String, clear: bool) -> bool {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ROW),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(7.0);
            ui.label(
                RichText::new(label)
                    .font(theme::bold(12.5))
                    .color(theme::palette().muted),
            );
            ui.label(
                RichText::new(count)
                    .size(12.5)
                    .color(theme::palette().muted),
            );
            clear
                && ui
                    .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(
                            Button::new(
                                RichText::new("Clear all")
                                    .size(12.5)
                                    .color(theme::palette().muted),
                            )
                            .frame_when_inactive(false),
                        )
                        .on_hover_text("Remove all links")
                        .clicked()
                    })
                    .inner
        },
    )
    .inner
}

fn candidate_button(
    ui: &mut Ui,
    item: &Candidate,
    pages: &BTreeMap<Id, Page>,
    linked: bool,
    active: bool,
) -> bool {
    ui.push_id(item.id, |ui| {
        let icon = crate::page_icons::image(
            ui,
            pages.get(&item.id).and_then(|page| page.icon.as_deref()),
            Icon::FileText,
            16.0,
            if linked {
                theme::palette().accent
            } else {
                theme::palette().muted
            },
        );
        let (action, glyph) = if linked {
            ("Unlink", Icon::X)
        } else {
            ("Link", Icon::Plus)
        };
        let button = Button::new((icon, RichText::new(&item.label).size(14.0), Atom::grow()))
            .right_text(theme::icon(ui, glyph, 15.0).tint(theme::palette().muted))
            .gap(8.0)
            .selected(active)
            .frame_when_inactive(active)
            .truncate();
        // The keyboard cursor stays visible while focus is in the search box.
        let button = if active {
            button.fill(theme::palette().tint)
        } else {
            button
        };
        ui.add_sized([ui.available_width(), ROW], button)
            .accessible_name(format!("{action} {}", item.label))
            .on_hover_text(format!("{action} {}", item.label))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    })
    .inner
}

#[derive(Default)]
pub(super) struct LinkedRecords {
    outgoing: Vec<Id>,
    incoming: Vec<Id>,
}

impl LinkedRecords {
    pub(super) fn new(
        workspace: &Workspace,
        collection: Id,
        page: Id,
        hidden: &BTreeSet<Id>,
    ) -> Self {
        let collection = &workspace.collections[&collection];
        let mut outgoing = BTreeSet::new();
        let values = &collection.records[&page];
        for property in &collection.properties {
            if !property.hidden_in_record
                && relation_target(property).is_some()
                && let Some(Value::Relation(ids)) = values.get(&property.id)
            {
                outgoing.extend(ids.iter().copied());
            }
        }

        let mut incoming = BTreeSet::new();
        for source in workspace.collections.values() {
            let fields: Vec<_> = source
                .properties
                .iter()
                .filter(|property| relation_target(property) == Some(collection.id))
                .map(|property| property.id)
                .collect();
            if fields.is_empty() {
                continue;
            }
            for (&id, values) in &source.records {
                if fields.iter().any(|field| {
                    matches!(values.get(field), Some(Value::Relation(ids)) if ids.contains(&page))
                }) {
                    incoming.insert(id);
                }
            }
        }

        if hidden.contains(&page) {
            return Self::default();
        }
        let live =
            |id: &Id| *id != page && !hidden.contains(id) && workspace.pages.contains_key(id);
        outgoing.retain(live);
        incoming.retain(|id| live(id) && !outgoing.contains(id));

        let sorted = |set: BTreeSet<Id>| {
            let mut ids = Vec::from_iter(set);
            ids.sort_by_cached_key(|&id| (workspace.pages[&id].display_title().to_lowercase(), id));
            ids
        };
        Self {
            outgoing: sorted(outgoing),
            incoming: sorted(incoming),
        }
    }

    pub(super) fn show(
        &self,
        ui: &mut Ui,
        pages: &BTreeMap<Id, Page>,
        page: Id,
        record: &mut super::RecordSelection,
    ) {
        if self.outgoing.is_empty() && self.incoming.is_empty() {
            return;
        }
        ui.push_id(("record-links", page), |ui| {
            record_links_section(ui, "Linked records", &self.outgoing, pages, record);
            record_links_section(ui, "Backlinks", &self.incoming, pages, record);
        });
    }
}

fn record_links_section(
    ui: &mut Ui,
    label: &str,
    ids: &[Id],
    pages: &BTreeMap<Id, Page>,
    record: &mut super::RecordSelection,
) {
    if ids.is_empty() {
        return;
    }
    ui.label(RichText::new(label).font(theme::bold(14.0)));
    let height = 26.0;
    ScrollArea::vertical()
        .id_salt(label)
        .max_height(4.0 * height + 3.0 * ui.spacing().item_spacing.y)
        .auto_shrink([false, true])
        .show_rows(ui, height, ids.len(), |ui, visible| {
            for id in &ids[visible] {
                let Some(page) = pages.get(id) else { continue };
                ui.push_id(page.id, |ui| {
                    let title = page.display_title();
                    let button = Button::new((
                        crate::page_icons::image(
                            ui,
                            page.icon.as_deref(),
                            Icon::FileText,
                            15.0,
                            theme::palette().muted,
                        ),
                        RichText::new(title).size(14.0),
                        Atom::grow(),
                    ))
                    .gap(6.0)
                    .truncate()
                    .frame_when_inactive(false);
                    let response = ui
                        .add_sized([ui.available_width(), height], button)
                        .accessible_name(format!("Open {title}"))
                        .on_hover_text(title);
                    record.activate(&response, page.id);
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Collection;
    use egui::{Event, Key, Modifiers, PointerButton, RawInput};

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn keyboard_cursor_is_visible_without_resizing_the_option() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let item = Candidate {
            id: crate::model::new_id(),
            label: "Florist".into(),
        };
        let draw = |active| {
            let mut size = egui::Vec2::ZERO;
            let output = ctx.run_ui(RawInput::default(), |ui| {
                menu::style(ui.style_mut());
                ui.set_width(312.0);
                candidate_button(ui, &item, &BTreeMap::new(), false, active);
                size = ui.min_size();
            });
            let tinted = output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Rect(rect) if rect.fill == theme::palette().tint));
            output.drop_without_applying_deltas();
            (size, tinted)
        };
        let (idle, highlighted) = draw(false);
        assert!(!highlighted);
        assert_eq!(draw(true), (idle, true));
    }

    #[test]
    fn search_links_records_and_removes_trashed_links_from_the_originating_pane() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Suppliers");
        let source = db.id;
        let field = db.add_relation("Related", source);
        let current = db.add_record(&mut workspace.pages, "Current");
        let first = db.add_record(&mut workspace.pages, "Alpha");
        let last = db.add_record(&mut workspace.pages, "Zebra");
        let removed = db.add_record(&mut workspace.pages, "Former");
        workspace.pages.get_mut(&removed).unwrap().trashed = true;
        workspace.collections.insert(source, db);
        let targets = RelationTargets::from_workspace(&workspace, source);
        let property = workspace.collections[&source].property(field).unwrap();
        let original = Value::Relation(vec![removed]);
        let choices = Choices::new(
            &[removed],
            property,
            current,
            &workspace.pages,
            &targets,
            "",
        );
        assert_eq!(choices.linked, 1);
        assert_eq!(
            choices.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
            [removed, first, last]
        );
        assert!(choices.rows[0].label.contains("Trash"));

        let mut value = Some(original);
        let mut frame = |events| {
            let mut updates = Vec::new();
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| {
                        for tab in 0..2 {
                            ui.push_id(tab, |ui| {
                                if let Some(new_value) = cell(
                                    ui,
                                    property,
                                    value.as_ref(),
                                    192.0,
                                    current,
                                    &workspace.pages,
                                    &targets,
                                ) {
                                    updates.push(tab);
                                    value = new_value;
                                }
                            });
                        }
                    });
                },
            )
            .drop_without_applying_deltas();
            (value.clone(), updates)
        };
        let pos = egui::pos2(73.0, 13.0);
        let click = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![]);
        frame(vec![Event::PointerMoved(pos), click(true)]);
        frame(vec![click(false)]);
        assert!(egui::Popup::is_any_open(&ctx));
        frame(vec![Event::Text("z".into())]);
        assert_eq!(
            frame(vec![key(Key::Enter)]),
            (Some(Value::Relation(vec![removed, last])), vec![0])
        );
        frame(vec![key(Key::Backspace)]);
        frame(vec![key(Key::ArrowUp)]);
        frame(vec![key(Key::ArrowUp)]);
        assert_eq!(
            frame(vec![key(Key::Enter)]),
            (Some(Value::Relation(vec![last])), vec![0])
        );
        frame(vec![key(Key::Escape)]);
        assert!(!egui::Popup::is_any_open(&ctx));
    }
}
