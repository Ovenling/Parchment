//! A record's parent is another row in its own database, independent of the
//! sidebar page tree. Both sides remain accessible in a filtered view.
use super::*;
use std::collections::BTreeSet;

fn parents(
    db: &Collection,
    row: Id,
    targets: &RelationTargets,
    pages: &BTreeMap<Id, Page>,
    query: &str,
) -> Vec<Id> {
    let mut children = BTreeMap::<Id, Vec<Id>>::new();
    for (&child, &parent) in &db.tracking.parents {
        children.entry(parent).or_default().push(child);
    }
    let mut skip = BTreeSet::new();
    let mut pending = vec![row];
    while let Some(id) = pending.pop() {
        if skip.insert(id)
            && let Some(below) = children.get(&id)
        {
            pending.extend(below);
        }
    }
    let mut matches = db
        .records
        .keys()
        .copied()
        .filter(|id| {
            !targets.is_hidden(*id)
                && !skip.contains(id)
                && pages[id].display_title().to_lowercase().contains(query)
        })
        .collect::<Vec<_>>();
    matches.sort_by_cached_key(|id| pages[id].display_title().to_lowercase());
    matches
}

pub(super) fn show(
    ui: &mut Ui,
    db: &mut Collection,
    pages: &mut BTreeMap<Id, Page>,
    row: Id,
    targets: &RelationTargets,
    selection: &mut RecordSelection,
) {
    let parent = db.tracking.parents.get(&row).copied();
    let mut children = db
        .tracking
        .parents
        .iter()
        .filter_map(|(&child, &p)| (p == row && !targets.is_hidden(child)).then_some(child))
        .collect::<Vec<_>>();
    children.sort_by_cached_key(|id| pages[id].display_title().to_lowercase());
    let expanded_id = ui.make_persistent_id(("show-sub-items", row));
    let mut expanded = ui.data(|d| d.get_temp::<bool>(expanded_id)).unwrap_or(true);
    let mut add = false;
    ui.push_id(("hierarchy", row), |ui| {
        if let Some(p) = parent.filter(|p| !targets.is_hidden(*p)) {
            let button = Button::new((
                theme::icon(ui, Icon::Glyph("arrow-up-left"), 15.).tint(theme::palette().muted),
                RichText::new(pages[&p].display_title()).color(theme::palette().accent),
            ))
            .frame_when_inactive(false)
            .truncate();
            selection.activate(&ui.add(button).on_hover_text("Open parent record"), p);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            if !children.is_empty() {
                let arrow = if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                if ui
                    .add(
                        Button::new((
                            theme::icon(ui, arrow, 13.).tint(theme::palette().muted),
                            RichText::new(format!(
                                "{} sub-item{}",
                                children.len(),
                                if children.len() == 1 { "" } else { "s" }
                            ))
                            .size(13.),
                        ))
                        .frame_when_inactive(false),
                    )
                    .clicked()
                {
                    expanded = !expanded;
                }
            }
            let label = if parent.is_some() {
                "Change parent"
            } else {
                "Set parent"
            };
            let trigger = ui.add(
                Button::new((
                    theme::icon(ui, Icon::Glyph("list-tree"), 14.).tint(theme::palette().muted),
                    RichText::new(label).size(13.).color(theme::palette().muted),
                ))
                .frame_when_inactive(false),
            );
            let choice = crate::editor::searchable(
                &trigger,
                "Find a parent",
                |query| {
                    let mut options: Vec<_> = parents(db, row, targets, pages, query)
                        .into_iter()
                        .map(Some)
                        .collect();
                    if parent.is_some() && query.is_empty() {
                        options.insert(0, None);
                    }
                    options
                },
                |ui, id| {
                    let label = id.map_or("No parent", |p| pages[&p].display_title());
                    menu::choice(ui, id == parent, label)
                },
            );
            if let Some(next) = choice {
                db.set_parent_record(row, next);
            }
            add = ui
                .add(
                    Button::new((
                        theme::icon(ui, Icon::Plus, 14.).tint(theme::palette().accent),
                        RichText::new("Add sub-item")
                            .size(13.)
                            .color(theme::palette().accent),
                    ))
                    .frame_when_inactive(false),
                )
                .clicked();
        });
        if expanded && !children.is_empty() {
            ScrollArea::vertical()
                .id_salt("sub-items")
                .auto_shrink([false, true])
                .max_height(178.)
                .show(ui, |ui| {
                    for child in children {
                        let page = &pages[&child];
                        let icon = crate::page_icons::image(
                            ui,
                            page.icon.as_deref(),
                            Icon::FileText,
                            15.,
                            theme::palette().muted,
                        );
                        let button = Button::new((
                            icon,
                            RichText::new(page.display_title()).size(14.),
                            Atom::grow(),
                        ))
                        .min_size(egui::vec2(ui.available_width(), 28.))
                        .frame_when_inactive(false)
                        .truncate();
                        selection.activate(
                            &ui.add(button)
                                .on_hover_cursor(egui::CursorIcon::PointingHand),
                            child,
                        );
                    }
                });
        }
    });
    if add {
        let child = db.add_record(pages, "");
        db.set_parent_record(child, Some(row));
        expanded = true;
        selection.open = Some(child);
    }
    ui.data_mut(|d| d.insert_temp(expanded_id, expanded));
}
