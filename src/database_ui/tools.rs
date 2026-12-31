use std::collections::BTreeMap;

use eframe::egui::{self, Button, Label, RichText, Ui};

use crate::{
    database::{Collection, computed::ComputedValues},
    model::{Id, Page},
    theme::{self, Icon},
};

pub(super) fn search_open(ui: &Ui, id: egui::Id) -> bool {
    ui.data(|data| data.get_temp::<String>(id).is_some())
}

pub(super) fn toggle_search(ui: &Ui, id: egui::Id) {
    if search_open(ui, id) {
        ui.data_mut(|data| data.remove::<String>(id));
        ui.memory_mut(|memory| memory.surrender_focus(id.with("input")));
    } else {
        ui.data_mut(|data| {
            data.insert_temp(id, String::new());
            data.insert_temp(id.with("focus"), true);
        });
    }
}

pub(super) fn search_query(ui: &mut Ui, id: egui::Id) -> Option<String> {
    let mut query = ui.data(|data| data.get_temp::<String>(id))?;
    let input = id.with("input");
    if ui.memory(|memory| memory.has_focus(input))
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        toggle_search(ui, id);
        return None;
    }
    let close = ui
        .horizontal(|ui| {
            let close = if theme::touch(ui.ctx()) {
                super::TOUCH_TARGET
            } else {
                30.0
            };
            let width =
                (ui.available_width() - close - ui.spacing().item_spacing.x - 2.0).max(60.0);
            let response = ui
                .add(
                    theme::search_field(&mut query, "Search records")
                        .id(input)
                        .event_filter(egui::EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            escape: true,
                            tab: false,
                        })
                        .desired_width(width),
                )
                .accessible_name("Search records in this view")
                .on_hover_text("Search titles and property values in this view");
            let opening = ui
                .data_mut(|data| data.remove_temp::<bool>(id.with("focus")))
                .is_some();
            if opening
                || (response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
            {
                response.request_focus();
            }
            super::remember_local_undo(ui, &response);
            ui.add(super::quiet_icon(ui, Icon::X))
                .accessible_name("Close record search")
                .on_hover_text("Close record search")
                .clicked()
        })
        .inner;
    if close {
        toggle_search(ui, id);
        return None;
    }
    let needle = query.trim().to_lowercase();
    ui.data_mut(|data| data.insert_temp(id, query));
    (!needle.is_empty()).then_some(needle)
}

pub(super) fn search(
    needle: &str,
    db: &Collection,
    pages: &BTreeMap<Id, Page>,
    rows: &mut Vec<Id>,
    computed: &ComputedValues,
) {
    let properties: Vec<_> = db.properties.iter().filter(|p| !p.archived).collect();
    let matches = |text: &str| text.to_lowercase().contains(needle);
    rows.retain(|id| {
        let Some(page) = pages.get(id) else {
            return false;
        };
        matches(page.display_title())
            || db.records.get(id).is_some_and(|cells| {
                properties.iter().any(|property| {
                    computed
                        .value(cells, *id, property.id)
                        .is_some_and(|value| matches(&super::display_value(property, value, pages)))
                })
            })
    });
}

pub(super) const NEW_RECORD: &str = "New record";

pub(super) fn count_label(count: usize) -> String {
    if count == 1 {
        "1 record".into()
    } else {
        format!("{count} records")
    }
}

pub(super) fn footer(ui: &mut Ui, count: usize, actions: impl FnOnce(&mut Ui)) -> bool {
    ui.horizontal(|ui| {
        if theme::touch(ui.ctx()) {
            ui.spacing_mut().interact_size.y = super::TOUCH_TARGET;
        }
        ui.set_min_height(32.0);
        let response = ui.add(
            Button::new((
                theme::icon(ui, Icon::Plus, 15.0).tint(theme::palette().accent),
                RichText::new(NEW_RECORD)
                    .size(14.5)
                    .color(theme::palette().accent),
            ))
            .frame_when_inactive(false)
            .truncate(),
        );
        actions(ui);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = count_label(count);
            ui.add(
                Label::new(
                    RichText::new(label)
                        .size(13.5)
                        .color(theme::palette().muted),
                )
                .truncate(),
            );
        });
        response.clicked()
    })
    .inner
}
