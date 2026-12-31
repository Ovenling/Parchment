use super::*;
use egui::{Button, ScrollArea, TextEdit};
pub(super) use parchment_core::widgets::connected::Synced;
use parchment_core::widgets::connected::{Backlinks, Display, Filter, Footnotes, Index, Query};
use std::collections::{BTreeMap, BTreeSet};

const FILTERS: &[(Filter, &str)] = &[
    (Filter::Open, "Open tasks"),
    (Filter::Done, "Completed"),
    (Filter::Tasks, "All tasks"),
    (Filter::Headings, "Headings"),
    (Filter::Text, "All text"),
    (Filter::Code, "Code"),
    (Filter::Files, "Files"),
    (Filter::Workspace, "Workspace search"),
];

pub(super) fn source_label(w: &Workspace, filter: Filter) -> &str {
    match filter {
        Filter::Saved(id) => w
            .library
            .searches
            .get(&id)
            .map_or("Missing saved search", |item| item.name.as_str()),
        _ => FILTERS
            .iter()
            .find(|(f, _)| *f == filter)
            .map_or("Filter", |(_, label)| *label),
    }
}

fn editable(ui: &mut Ui, field: TextEdit<'_>) -> bool {
    let response = ui.add(field);
    crate::editor::block_field(&response);
    response.changed()
}

pub(super) trait SyncedUi {
    fn show(&mut self, ui: &mut Ui, w: &Workspace) -> Option<Event>;
}

impl SyncedUi for Synced {
    fn show(&mut self, ui: &mut Ui, w: &Workspace) -> Option<Event> {
        let mut options = BTreeMap::new();
        let mut count = 0;
        let hidden = w.hidden_pages();
        for p in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
            p.visit_blocks(&mut |b| {
                if let Some(Widget::Synced(s)) = b.widget.as_deref() {
                    if s.group == self.group {
                        count += 1;
                    }
                    let label = if s.name.is_empty() {
                        s.body.lines().next().unwrap_or("Untitled block")
                    } else {
                        &s.name
                    };
                    options.entry(s.group).or_insert_with(|| {
                        (
                            format!(
                                "{} · {}",
                                p.display_title(),
                                label.chars().take(45).collect::<String>()
                            ),
                            s.clone(),
                        )
                    });
                }
            });
        }
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 6.;
            let wide = ui.available_width() >= 290.;
            let count_label = if wide {
                format!("{count} linked")
            } else {
                count.to_string()
            };
            let label_width = ui
                .painter()
                .layout_no_wrap(
                    count_label.clone(),
                    egui::FontId::proportional(13.),
                    theme::palette().accent,
                )
                .size()
                .x;
            let width = (ui.available_width() - label_width - 60.).max(40.);
            changed = editable(
                ui,
                theme::search_field(&mut self.name, "Shared block name").desired_width(width),
            );
            let trigger = ui
                .add(
                    Button::new((
                        theme::icon(ui, Icon::Link, 14.).tint(theme::palette().accent),
                        RichText::new(count_label)
                            .size(13.)
                            .color(theme::palette().accent),
                        theme::icon(ui, Icon::ChevronDown, 13.).tint(theme::palette().muted),
                    ))
                    .gap(5.)
                    .min_size(vec2(0., 28.))
                    .frame_when_inactive(false),
                )
                .on_hover_text("Link an existing block or detach this copy");
            let mut selected = None;
            egui::Popup::menu(&trigger)
                .style(crate::menu::style)
                .show(|ui| {
                    ui.set_width(224.0);
                    crate::dialog::section(ui, "Link to another block");
                    if options.len() < 2 {
                        ui.weak("Add another synced block to link it here.");
                    }
                    ScrollArea::vertical().max_height(210.0).show(ui, |ui| {
                        for (&id, (title, _)) in &options {
                            if id != self.group
                                && ui
                                    .push_id(id, |ui| crate::menu::action(ui, Icon::Link, title))
                                    .inner
                                    .clicked()
                            {
                                selected = Some(id);
                                ui.close();
                            }
                        }
                    });
                    if count > 1
                        && crate::menu::action(ui, Icon::Copy, "Detach as independent copy")
                            .clicked()
                    {
                        self.group = new_id();
                        ui.close();
                    }
                });
            if let Some(id) = selected {
                *self = options[&id].1.clone();
            }
        });
        changed |= editable(
            ui,
            TextEdit::multiline(&mut self.body)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(8, 7))
                .desired_rows(2)
                .hint_text("Edits appear in every linked copy"),
        );
        changed.then(|| Event::Sync(self.clone()))
    }
}

pub(super) trait PageListUi {
    fn show(&mut self, ui: &mut Ui, w: &Workspace, owner: Id) -> Option<Event>;
}

impl PageListUi for Index {
    fn show(&mut self, ui: &mut Ui, w: &Workspace, owner: Id) -> Option<Event> {
        let width = ui.available_width().min(296.);
        ui.allocate_ui(vec2(width, 32.), |ui| {
            ui.set_width(width);
            crate::dialog::segmented(
                ui,
                &mut self.mode,
                &[
                    (Display::List, "List", Some(Icon::List)),
                    (Display::Cards, "Cards", Some(Icon::LayoutGrid)),
                    (Display::Tree, "Tree", Some(Icon::Glyph("list-tree"))),
                ],
            );
        });
        let hidden = w.hidden_pages();
        let mut children: BTreeMap<Id, Vec<&Page>> = BTreeMap::new();
        for page in w.pages.values() {
            if let Some(id) = page.parent
                && !hidden.contains(&page.id)
            {
                children.entry(id).or_default().push(page);
            }
        }
        for pages in children.values_mut() {
            pages.sort_by_cached_key(|p| (p.position, p.display_title().to_lowercase()));
        }
        let Some(roots) = children.get(&owner) else {
            ui.weak("Subpages will appear here.");
            return None;
        };
        ui.spacing_mut().item_spacing.y = if self.mode == Display::Cards { 6. } else { 2. };
        let mut pending: Vec<_> = roots.iter().rev().map(|&p| (p, 0usize)).collect();
        let mut action = None;
        let mut seen = BTreeSet::new();
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            while let Some((page, depth)) = pending.pop() {
                if !seen.insert(page.id) {
                    continue;
                }
                ui.push_id(page.id, |ui| {
                    ui.horizontal(|ui| {
                        let indent =
                            (depth as f32 * 14.).min((ui.available_width() - 110.).clamp(0., 112.));
                        ui.add_space(indent);
                        let card = self.mode == Display::Cards;
                        let snippet = if card {
                            page.blocks
                                .iter()
                                .find(|b| !b.text.is_empty())
                                .map(|b| b.text.plain())
                        } else {
                            None
                        };
                        let row = navigation_row(
                            ui,
                            Some(page),
                            page.display_title(),
                            snippet.as_deref(),
                            card,
                        )
                        .on_hover_text(page.display_title());
                        if let Some(event) = page_event(&row, page.id, None) {
                            action = Some(event);
                        }
                    });
                });
                if self.mode == Display::Tree
                    && let Some(more) = children.get(&page.id)
                {
                    pending.extend(more.iter().rev().map(|&p| (p, depth + 1)));
                }
            }
        });
        action
    }
}

impl PageListUi for Backlinks {
    fn show(&mut self, ui: &mut Ui, w: &Workspace, owner: Id) -> Option<Event> {
        let incoming: BTreeSet<_> = w
            .page_links()
            .into_iter()
            .filter_map(|(_, block, target)| (target == owner).then_some(block))
            .collect();
        results(
            ui,
            w,
            owner,
            w.pages.get(&owner).is_some_and(|p| p.locked),
            |b| incoming.contains(&b.id),
            "No other pages link here yet.",
        )
    }
}

pub(super) fn query(
    ui: &mut Ui,
    query: &mut Query,
    w: &Workspace,
    id: Id,
    locked: bool,
    search: Option<crate::app::InlineSearch<'_>>,
) -> Option<Event> {
    let wide = ui.available_width() >= 310. && !matches!(query.filter, Filter::Saved(_));
    let layout = if wide {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::top_down(egui::Align::Min)
    };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.), layout, |ui| {
        let title = source_label(w, query.filter);
        if locked {
            ui.add(egui::Label::new(title).truncate());
        } else {
            crate::menu::combo("query-filter")
                .width(if wide { 158. } else { ui.available_width() })
                .truncate()
                .selected_text(title)
                .show_ui(ui, |ui| {
                    crate::menu::prepare_combo(ui);
                    for &(kind, text) in FILTERS {
                        crate::menu::choose(ui, &mut query.filter, kind, text);
                    }
                    if !w.library.searches.is_empty() {
                        ui.separator();
                        crate::dialog::section(ui, "Saved searches");
                        let mut saved = w.library.searches.iter().collect::<Vec<_>>();
                        saved.sort_by_cached_key(|(_, item)| item.name.to_lowercase());
                        for (&id, item) in saved {
                            crate::menu::choose(
                                ui,
                                &mut query.filter,
                                Filter::Saved(id),
                                &item.name,
                            );
                        }
                    }
                })
                .response
                .accessible_name("Query source");
        }
        if let Filter::Saved(id) = query.filter {
            if let Some(item) = w.library.searches.get(&id) {
                ui.add(
                    egui::Label::new(
                        RichText::new(&item.query)
                            .size(13.)
                            .color(theme::palette().muted),
                    )
                    .truncate(),
                )
                .on_hover_text(&item.query);
            }
        } else if !locked {
            let hint = if query.filter == Filter::Workspace {
                "Search as in Ctrl+K"
            } else {
                "Filter blocks…"
            };
            editable(
                ui,
                theme::search_field(&mut query.search, hint)
                    .desired_width(ui.available_width().max(1.)),
            );
        } else if !query.search.is_empty() {
            ui.add(egui::Label::new(&query.search).truncate());
        }
    });
    if let Some(expression) = query.expression(w) {
        return match (expression, search) {
            (Ok(raw), Some(mut host)) => host.show(ui, w, id, raw, locked),
            (Err(message), _) => {
                ui.weak(message);
                None
            }
            _ => None,
        };
    }
    let filter = query.filter;
    let query = query.search.to_lowercase();
    results(
        ui,
        w,
        Id::nil(),
        locked,
        |b| {
            let matches = match filter {
                Filter::Open => matches!(b.kind, BlockKind::Checklist { checked: false }),
                Filter::Done => matches!(b.kind, BlockKind::Checklist { checked: true }),
                Filter::Tasks => matches!(b.kind, BlockKind::Checklist { .. }),
                Filter::Headings => b.kind.heading_level().is_some(),
                Filter::Code => matches!(b.kind, BlockKind::Code { .. }),
                Filter::Files => b.attachment.is_some(),
                Filter::Text => !b.text.is_empty(),
                Filter::Workspace | Filter::Saved(_) => false,
            };
            matches
                && (query.trim().is_empty()
                    || super::block_text(b).to_lowercase().contains(query.trim()))
        },
        "No matching blocks.",
    )
}

fn page_event(row: &egui::Response, page: Id, block: Option<Id>) -> Option<Event> {
    if let Some(destination) = crate::menu::page_shortcut(row) {
        return Some(Event::PageShortcut {
            page,
            destination,
            block,
        });
    }
    row.clicked()
        .then(|| block.map_or(Event::Page(page), |target| Event::Jump(page, target)))
}

const RESULT_HEIGHT: f32 = 46.;
const TITLE_RISE: f32 = 9.;

// Keep the title and supporting line independently readable in narrow columns.
fn navigation_row(
    ui: &mut Ui,
    page: Option<&Page>,
    title: &str,
    detail: Option<&str>,
    card: bool,
) -> egui::Response {
    let height = if card {
        56.
    } else if detail.is_some() {
        RESULT_HEIGHT
    } else {
        30.
    };
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width().max(1.), height),
        egui::Sense::click(),
    );
    let response = response
        .accessible_name(title)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() || response.has_focus() {
            theme::palette().hover
        } else if card {
            theme::palette().surface
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, 7, fill);
        let mut left = rect.left() + 8.;
        if let Some(page) = page {
            crate::page_icons::image(
                ui,
                page.icon.as_deref(),
                Icon::FileText,
                17.,
                theme::palette().nav_text,
            )
            .paint_at(
                ui,
                egui::Rect::from_center_size(
                    egui::pos2(left + 9., rect.center().y),
                    vec2(17., 17.),
                ),
            );
            left += 26.;
        }
        let line = |text: &str, offset: f32, font: egui::FontId, color: egui::Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.lines().next().unwrap_or_default().to_owned(),
                font,
                color,
            );
            job.wrap =
                egui::text::TextWrapping::truncate_at_width((rect.right() - left - 28.).max(1.));
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            ui.painter().galley(
                egui::pos2(left, rect.center().y + offset - galley.size().y / 2.),
                galley,
                color,
            );
        };
        let font = if card {
            theme::bold(14.)
        } else {
            egui::FontId::proportional(14.)
        };
        line(
            title,
            if detail.is_some() { -TITLE_RISE } else { 0. },
            font,
            theme::palette().ink,
        );
        if let Some(detail) = detail {
            line(
                detail,
                10.,
                egui::FontId::proportional(12.5),
                theme::palette().muted,
            );
        }
        theme::icon(ui, Icon::ChevronRight, 14.)
            .tint(theme::palette().muted)
            .paint_at(
                ui,
                egui::Rect::from_center_size(
                    egui::pos2(rect.right() - 14., rect.center().y),
                    vec2(14., 14.),
                ),
            );
    }
    response
}

fn results(
    ui: &mut Ui,
    w: &Workspace,
    skip: Id,
    locked: bool,
    mut matches: impl FnMut(&Block) -> bool,
    empty: &str,
) -> Option<Event> {
    let hidden = w.hidden_pages();
    let mut hits = Vec::new();
    for p in w
        .pages
        .values()
        .filter(|p| p.id != skip && !hidden.contains(&p.id))
    {
        p.visit_blocks(&mut |b| {
            if matches(b) {
                let mut preview = super::block_text(b);
                if preview.trim().is_empty() {
                    preview = match b.kind {
                        BlockKind::Checklist { .. } => "Untitled task",
                        BlockKind::Widget(kind) => kind.label(),
                        BlockKind::Code { .. } => "Code",
                        kind if kind.heading_level().is_some() => "Untitled heading",
                        _ => "Page link",
                    }
                    .into();
                }
                hits.push((p, b.id, b.kind, preview));
            }
        });
    }
    hits.sort_by_cached_key(|(p, _, _, _)| p.display_title().to_lowercase());
    if hits.is_empty() {
        ui.weak(empty);
        return None;
    }
    let mut result = None;
    ui.spacing_mut().item_spacing.y = 2.;
    ScrollArea::vertical()
        .max_height(280.0)
        .auto_shrink([false, true])
        .show_rows(ui, RESULT_HEIGHT, hits.len(), |ui, range| {
            for (p, id, kind, text) in &hits[range] {
                ui.push_id((p.id, id), |ui| {
                    ui.horizontal_top(|ui| {
                        let page = if let BlockKind::Checklist { mut checked } = *kind {
                            // Center the checkbox on the task title, above the source page.
                            let toggle = ui.allocate_ui_with_layout(
                                vec2(
                                    ui.spacing().interact_size.y,
                                    RESULT_HEIGHT - 2. * TITLE_RISE,
                                ),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    if locked || p.locked {
                                        ui.disable();
                                    }
                                    theme::checkbox(ui, &mut checked)
                                },
                            );
                            if toggle.inner.changed() {
                                result = Some(Event::Check(p.id, *id));
                            }
                            None
                        } else {
                            Some(*p)
                        };
                        let row = navigation_row(ui, page, text, Some(p.display_title()), false)
                            .on_hover_text(text);
                        if let Some(event) = page_event(&row, p.id, Some(*id)) {
                            result = Some(event);
                        }
                    });
                });
            }
        });
    result
}

pub(super) trait FootnotesUi {
    fn show(&mut self, ui: &mut Ui, owner: Id, anchors: &[(Id, Id)]) -> Option<Event>;
}

impl FootnotesUi for Footnotes {
    fn show(&mut self, ui: &mut Ui, owner: Id, anchors: &[(Id, Id)]) -> Option<Event> {
        let mut action = None;
        let mut remove = None;
        for (i, (id, target)) in anchors.iter().enumerate() {
            if !self.notes.contains_key(id) {
                continue;
            }
            ui.push_id(*id, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    if ui
                        .add(
                            Button::new(
                                RichText::new((i + 1).to_string())
                                    .size(13.)
                                    .color(theme::palette().accent),
                            )
                            .min_size(vec2(28., 28.))
                            .fill(theme::palette().tint),
                        )
                        .on_hover_text("Go to reference")
                        .clicked()
                    {
                        action = Some(Event::Jump(owner, *target));
                    }
                    editable(
                        ui,
                        TextEdit::multiline(self.notes.get_mut(id).unwrap())
                            .desired_rows(1)
                            .margin(egui::Margin::symmetric(7, 5))
                            .desired_width((ui.available_width() - 32.0).max(40.0))
                            .hint_text("Footnote"),
                    );
                    if super::tool(ui, Icon::Trash2, "Remove footnote", false, true).clicked() {
                        remove = Some(*id);
                    }
                });
            });
        }
        if let Some(id) = remove {
            self.notes.remove(&id);
            action = Some(Event::RemoveNote(id));
        }
        if ui
            .add(
                Button::new((
                    theme::icon(ui, Icon::Plus, 15.).tint(theme::palette().accent),
                    RichText::new("Add footnote")
                        .size(14.)
                        .color(theme::palette().accent),
                ))
                .frame_when_inactive(false)
                .min_size(vec2(0., 28.)),
            )
            .on_hover_text("Add a reference at the text cursor or after the selected text")
            .clicked()
        {
            action = Some(Event::AddNote);
        }
        action
    }
}

#[test]
fn task_result_checkboxes_align_with_the_title_at_every_line_spacing() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut workspace = Workspace::default();
    let owner = workspace.add_page("Source page", None);
    let mut task = Block::of(BlockKind::Checklist { checked: false });
    task.text = crate::model::RichText::from_plain("Task title");
    workspace.pages.get_mut(&owner).unwrap().blocks.push(task);
    for leading in ["Tight", "Normal", "Relaxed"] {
        let appearance: theme::Appearance =
            serde_json::from_value(serde_json::json!({"leading": leading})).unwrap();
        appearance.apply(&ctx);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.set_width(300.);
            assert!(query(ui, &mut Query::default(), &workspace, owner, false, None).is_none());
        });
        let mut checkbox = None;
        let mut title = None;
        for shape in &output.shapes {
            match &shape.shape {
                egui::Shape::Rect(r) if r.stroke.color == theme::palette().control_outline => {
                    checkbox = Some(r.rect.center().y);
                }
                egui::Shape::Text(t) if t.galley.text() == "Task title" => {
                    title = Some(t.pos.y + t.galley.rows[0].rect().center().y);
                }
                _ => {}
            }
        }
        assert!(
            (checkbox.unwrap() - title.unwrap()).abs() <= 1.,
            "{leading}"
        );
        output.drop_without_applying_deltas();
    }
}

#[test]
fn page_rows_keep_the_linked_block_when_opening_a_tab() {
    use egui::{Modifiers, PointerButton, RawInput};

    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let page = new_id();
    let target = new_id();
    let click = |button, modifiers, block| {
        let mut event = None;
        let mut pos = egui::Pos2::ZERO;
        for pressed in [None, Some(true), Some(false)] {
            let mut input = RawInput {
                events: vec![egui::Event::ModifiersChanged(modifiers)],
                ..Default::default()
            };
            if let Some(pressed) = pressed {
                input.events.push(egui::Event::PointerMoved(pos));
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                });
            }
            ctx.run_ui(input, |ui| {
                ui.set_width(300.);
                let row = navigation_row(ui, None, "Reference", Some("Page"), false);
                pos = row.rect.center();
                if let Some(action) = page_event(&row, page, block) {
                    event = Some(action);
                }
            })
            .drop_without_applying_deltas();
        }
        event
    };
    assert!(matches!(
        click(PointerButton::Primary, Modifiers::SHIFT, Some(target)),
        Some(Event::Jump(p, b)) if (p, b) == (page, target)
    ));
    for (button, modifiers, block) in [
        (PointerButton::Primary, Modifiers::COMMAND, Some(target)),
        (PointerButton::Middle, Modifiers::NONE, None),
    ] {
        assert!(matches!(
            click(button, modifiers, block),
            Some(Event::PageShortcut {
                page: p, destination: crate::menu::PageOpen::NewTab, block: b,
            }) if (p, b) == (page, block)
        ));
    }
}
