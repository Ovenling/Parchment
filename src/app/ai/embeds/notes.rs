//! Lightweight projections of visible pages. Follow IDs into the live
//! workspace when opening, including blocks moved since a snapshot.
use super::*;
use crate::{
    database::{PropertyKind, Value as Cell},
    database_ui,
    storage::searchable_text,
};
use chrono::{Local, NaiveDate};
use egui::{Atom, Checkbox, Frame, Rect, Sense, Stroke};
use std::collections::BTreeMap;

pub(super) fn show(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    actions: &mut Vec<Action>,
    expanded: bool,
    frozen: bool,
) -> Result<()> {
    match spec.kind.as_str() {
        "page" => preview(ui, w, spec, expanded, actions),
        "block" => quote(ui, w, spec, expanded, actions),
        "tasks" => tasks(ui, w, spec, actions, frozen),
        "search" => search(ui, w, spec, actions),
        "tree" => tree(ui, w, spec, actions),
        "graph" => graph(ui, w, spec, actions, expanded),
        _ => bail!("Unsupported chat card"),
    }
}

fn open(r: egui::Response, id: Id, block: Option<Id>, actions: &mut Vec<Action>) {
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(dst) = menu::page_shortcut(&r) {
        actions.push(Action::Shortcut(block.unwrap_or(id), dst));
    } else if r.clicked() {
        actions.push(block.map_or(Action::Open(id), Action::Block));
    }
}

fn link(ui: &mut Ui, w: &Workspace, id: Id, block: Option<Id>, actions: &mut Vec<Action>) {
    let title = w.item_name(id);
    let (icon, fallback) = if let Some(db) = w.collections.get(&id) {
        (db.icon.as_deref(), Icon::Table)
    } else {
        (
            w.pages.get(&id).and_then(|p| p.icon.as_deref()),
            Icon::FileText,
        )
    };
    let image = page_icons::image(ui, icon, fallback, 15., theme::palette().muted);
    let r = ui.add_sized(
        [ui.available_width(), height(ui)],
        Button::new((
            image,
            RichText::new(title)
                .color(theme::palette().accent)
                .size(13.5),
            Atom::grow(),
        ))
        .frame_when_inactive(false)
        .gap(6.)
        .truncate(),
    );
    open(r.on_hover_text(title), id, block, actions);
}

fn height(ui: &Ui) -> f32 {
    if theme::touch(ui.ctx()) { 36. } else { 26. }
}

fn crumb(w: &Workspace, page: &Page) -> String {
    let mut path = w.ancestors(page.id);
    path.reverse();
    let ancestor = path.first().copied().unwrap_or(page.id);
    if let Some(db) = w
        .collections
        .values()
        .find(|db| db.records.contains_key(&ancestor))
    {
        path.insert(0, db.id);
    }
    path.into_iter()
        .map(|id| w.item_name(id))
        .collect::<Vec<_>>()
        .join("  ›  ")
}

fn content(w: &Workspace, b: &Block) -> String {
    if let BlockKind::PageEmbed { page: Some(id) } = b.kind
        && !b.embedded_blocks.is_empty()
        && let Some(source) = w.pages.get(&id).filter(|_| !w.is_hidden(id))
    {
        let mut text = source.display_title().to_owned();
        let selected = source.selected_blocks(&b.embedded_blocks);
        if selected.is_empty() {
            text.push_str(" · Selected blocks unavailable");
        }
        for item in selected {
            if text.len() >= 8192 {
                break;
            }
            // Resolve only the requested blocks. Nested links stay titles and
            // a panel does not implicitly include every child in that panel.
            let line = match item.widget.as_deref() {
                Some(widget) if !widget.panels().is_empty() => widget.kind().label().to_owned(),
                _ => line_content(w, item),
            };
            if !line.is_empty() {
                text.push('\n');
                text.extend(line.chars().take(8192 - text.len()));
            }
        }
        return text;
    }
    line_content(w, b)
}

fn line_content(w: &Workspace, b: &Block) -> String {
    match b.kind {
        BlockKind::PageLink { page: Some(id) }
        | BlockKind::PageEmbed { page: Some(id) }
        | BlockKind::ChildPage { page: id }
            if !w.is_hidden(id) =>
        {
            w.item_name(id).into()
        }
        BlockKind::Checklist { checked } => {
            format!("{} {}", if checked { "☑" } else { "☐" }, b.text.plain())
        }
        BlockKind::DatabaseView { view } => w
            .collections
            .values()
            .find(|db| db.views.iter().any(|v| v.id == view) && !w.is_hidden(db.id))
            .map(|db| db.name.clone())
            .unwrap_or_default(),
        _ => searchable_text(b),
    }
}

fn preview(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    expanded: bool,
    actions: &mut Vec<Action>,
) -> Result<()> {
    let p = spec.page_ref(w)?;
    if let Some(bytes) = &p.cover {
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), if expanded { 148. } else { 64. }),
            Sense::click(),
        );
        database_ui::preview_cover(ui, p, bytes, rect);
        open(response, p.id, None, actions);
    }
    let path = crumb(w, p);
    if !path.is_empty() {
        ui.add(Label::new(RichText::new(&path).size(12.).color(theme::palette().muted)).truncate())
            .on_hover_text(path);
    }
    let mut text = String::new();
    let count = if expanded { 8192 } else { 148 };
    p.visit_blocks(&mut |b| {
        if text.len() >= count * 4
            || b.widget
                .as_ref()
                .is_some_and(|widget| !widget.panels().is_empty())
        {
            return;
        }
        let line = content(w, b);
        if line.trim().is_empty() {
            return;
        }
        if !text.is_empty() {
            text.push(if expanded { '\n' } else { ' ' })
        }
        text.extend(line.trim().chars().take(count));
    });
    if text.is_empty() {
        ui.weak("Empty page");
    } else {
        let text = if expanded {
            text.chars().take(count).collect()
        } else {
            short(&text, count)
        };
        let r = ui.add(
            Label::new(RichText::new(text).size(13.5))
                .wrap()
                .sense(Sense::click())
                .selectable(false),
        );
        open(r, p.id, None, actions);
    }
    Ok(())
}

fn quote(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    expanded: bool,
    actions: &mut Vec<Action>,
) -> Result<()> {
    let (p, b) = spec.source(w)?;
    let raw = content(w, b);
    let text = if raw.is_empty() {
        "Empty block".into()
    } else if expanded {
        raw.chars().take(8192).collect()
    } else {
        short(&raw, 320)
    };
    let frame = Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.add(
                Label::new(RichText::new(text).size(14.))
                    .wrap()
                    .selectable(true),
            );
        });
    let rect = frame.response.rect;
    ui.painter().vline(
        rect.left() + 1.,
        rect.y_range(),
        Stroke::new(2., theme::palette().accent),
    );
    link(ui, w, p.id, Some(b.id), actions);
    Ok(())
}

struct Task {
    page: Id,
    block: Id,
    title: String,
    checked: bool,
    date: Option<NaiveDate>,
}
fn task_rows(w: &Workspace, spec: &Spec, today: NaiveDate) -> Result<Vec<Task>> {
    if spec.id.is_some() {
        spec.page_ref(w)?;
    }
    let op = spec.operation.as_deref().unwrap_or("open");
    ensure!(
        matches!(op, "open" | "all" | "completed" | "today" | "overdue"),
        "Choose open, all, completed, today or overdue tasks"
    );
    let query = spec
        .query
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let words = query.split_whitespace().collect::<Vec<_>>();
    let compact = words.concat();
    let len = compact.chars().count();
    let hidden = w.hidden_pages();
    let mut rows = vec![];
    for p in w
        .pages
        .values()
        .filter(|p| spec.id.is_none_or(|id| p.id == id) && !hidden.contains(&p.id))
    {
        p.visit_blocks(&mut |b| {
            let BlockKind::Checklist { checked } = b.kind else {
                return;
            };
            let date = b.reminder.map(|s| s.latest(today).unwrap_or(s.start));
            let include = match op {
                "all" => true,
                "completed" => checked,
                "today" => !checked && date == Some(today),
                "overdue" => !checked && date.is_some_and(|d| d < today),
                _ => !checked,
            };
            if !include {
                return;
            }
            let mut title = b.text.plain();
            if title.trim().is_empty() {
                if b.reminder.is_none() {
                    return;
                }
                title = "Untitled task".into();
            }
            if !query.is_empty() {
                let full = format!("{} {}", title, p.display_title()).to_lowercase();
                if crate::fuzzy::rank(
                    &full,
                    &query,
                    &compact,
                    len,
                    words.iter().all(|s| full.contains(s)),
                )
                .is_none()
                {
                    return;
                }
            }
            rows.push(Task {
                page: p.id,
                block: b.id,
                checked,
                title,
                date,
            });
        });
    }
    rows.sort_by_key(|t| (t.checked, t.date.is_none(), t.date));
    Ok(rows)
}

fn tasks(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    actions: &mut Vec<Action>,
    frozen: bool,
) -> Result<()> {
    let today = Local::now().date_naive();
    let rows = task_rows(w, spec, today)?;
    if rows.is_empty() {
        ui.weak("No matching tasks");
        return Ok(());
    }
    let n = spec.count(ui);
    for task in rows.iter().take(n) {
        ui.push_id(task.block, |ui| {
            let p = &w.pages[&task.page];
            ui.horizontal(|ui| {
                let mut checked = task.checked;
                let enabled = !frozen && !p.locked && w.library.ai_prompt != Some(p.id);
                let r = ui
                    .add_enabled(enabled, Checkbox::without_text(&mut checked))
                    .accessible_name(&task.title)
                    .on_disabled_hover_text(if frozen {
                        "Switch to Live to update the task"
                    } else {
                        "This page is locked"
                    });
                if r.changed() && enabled {
                    actions.push(Action::Task(task.block, checked));
                }
                let label = RichText::new(&task.title).size(13.5);
                let title = if checked {
                    label.strikethrough().color(theme::palette().muted)
                } else {
                    label
                };
                let r = ui
                    .add(
                        Label::new(title)
                            .truncate()
                            .sense(Sense::click())
                            .selectable(false),
                    )
                    .on_hover_text(&task.title);
                open(r, task.page, Some(task.block), actions);
            });
            let mut label = p.display_title().to_owned();
            let mut color = theme::palette().muted;
            if let Some(date) = task.date {
                let when = if date == today {
                    "Today".into()
                } else {
                    date.format("%b %-d, %Y").to_string()
                };
                if date < today && !task.checked {
                    color = theme::palette().danger
                }
                label = format!("{when}  ·  {label}");
            }
            ui.horizontal(|ui| {
                ui.add_space(20.);
                let r = ui.add(
                    Label::new(RichText::new(label).size(12.).color(color))
                        .truncate()
                        .sense(Sense::click())
                        .selectable(false),
                );
                open(r, task.page, Some(task.block), actions);
            });
        });
    }
    if rows.len() > n {
        ui.weak(format!("Showing {n} of {} tasks", rows.len()));
    }
    Ok(())
}

fn search(ui: &mut Ui, w: &Workspace, spec: &Spec, actions: &mut Vec<Action>) -> Result<()> {
    let q = spec
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .context("Enter a search query")?;
    ui.add(
        Label::new(
            RichText::new(format!("“{q}”"))
                .size(13.)
                .color(theme::palette().muted),
        )
        .wrap(),
    );
    let hits = tools::search(w, q, spec.count(ui));
    let hits = hits.as_array().context("No results")?;
    if hits.is_empty() {
        ui.weak("No matching items");
    }
    for hit in hits {
        let Some(page) = hit["id"].as_str().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let block = hit["block_id"].as_str().and_then(|s| s.parse().ok());
        link(ui, w, page, block, actions);
        if let Some(text) = hit["excerpt"].as_str().filter(|s| *s != w.item_name(page)) {
            let text = if let Some(name) = hit["property"].as_str() {
                format!("{name} · {text}")
            } else {
                text.into()
            };
            let r = ui.add(
                Label::new(
                    RichText::new(short(&text, 112))
                        .color(theme::palette().muted)
                        .size(12.5),
                )
                .wrap()
                .sense(Sense::click())
                .selectable(false),
            );
            open(r, page, block, actions);
        }
    }
    if ui.small_button("Open in search").clicked() {
        actions.push(Action::Search(q.to_owned()));
    }
    Ok(())
}

fn children(w: &Workspace) -> BTreeMap<Option<Id>, Vec<Id>> {
    let mut items = BTreeMap::<Option<Id>, Vec<Id>>::new();
    let hidden = w.hidden_pages();
    let mut owners = BTreeMap::new();
    for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
        items.entry(db.parent).or_default().push(db.id);
        owners.extend(db.records.keys().map(|id| (*id, db.id)));
    }
    for p in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
        items
            .entry(p.parent.or_else(|| owners.get(&p.id).copied()))
            .or_default()
            .push(p.id);
    }
    for ids in items.values_mut() {
        ids.sort_by_cached_key(|id| {
            (
                w.pages
                    .get(id)
                    .map(|p| p.position)
                    .or_else(|| w.collections.get(id).map(|d| d.position)),
                w.item_name(*id).to_lowercase(),
            )
        });
    }
    items
}

fn tree(ui: &mut Ui, w: &Workspace, spec: &Spec, actions: &mut Vec<Action>) -> Result<()> {
    let items = children(w);
    let mut pending = Vec::new();
    if let Some(id) = spec.id {
        ensure!(!w.is_hidden(id), "Page unavailable");
        pending.push((id, 0usize));
    } else if let Some(ids) = items.get(&None) {
        pending.extend(ids.iter().rev().map(|&id| (id, 0)));
    }
    let limit = spec.count(ui);
    let mut visited = BTreeSet::new();
    let row_height = height(ui);
    while let Some((id, depth)) = pending.pop() {
        if visited.len() >= limit {
            ui.weak("Expand or increase the limit to see more");
            break;
        }
        if !visited.insert(id) {
            continue;
        }
        let next = items.get(&Some(id));
        let key = ui.make_persistent_id(("tree", id));
        let mut collapsed = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
        ui.horizontal(|ui| {
            let gap = (depth as f32 * 14.).min((ui.available_width() * 0.42).max(0.));
            if gap > 0. {
                ui.add_space(gap);
            }
            if next.is_some() {
                let (icon, tip) = if collapsed {
                    (Icon::ChevronRight, "Expand")
                } else {
                    (Icon::ChevronDown, "Collapse")
                };
                if dialog::icon_button(ui, icon, tip, true).clicked() {
                    collapsed = !collapsed;
                    ui.data_mut(|d| d.insert_temp(key, collapsed));
                }
            } else {
                ui.allocate_space(vec2(24., row_height));
            }
            link(ui, w, id, None, actions);
        });
        if let Some(ids) = next
            && !collapsed
        {
            pending.extend(ids.iter().rev().map(|&id| (id, depth + 1)));
        }
    }
    if visited.is_empty() {
        ui.weak("No visible pages");
    }
    Ok(())
}

type Links = BTreeMap<Id, BTreeSet<Id>>;

fn links(w: &Workspace) -> Links {
    let hidden = w.hidden_pages();
    let mut links = Links::new();
    let mut connect = |a, b| {
        if a != b
            && !hidden.contains(&a)
            && !hidden.contains(&b)
            && w.pages.contains_key(&a)
            && w.pages.contains_key(&b)
        {
            links.entry(a).or_default().insert(b);
            links.entry(b).or_default().insert(a);
        }
    };
    for (from, _, to) in w.page_links() {
        connect(from, to)
    }
    for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
        for p in db
            .properties
            .iter()
            .filter(|p| !p.archived && p.kind == PropertyKind::Relation)
        {
            for (&from, fields) in &db.records {
                if let Some(Cell::Relation(targets)) = fields.get(&p.id) {
                    for &to in targets {
                        connect(from, to)
                    }
                }
            }
        }
    }
    links
}

fn graph(
    ui: &mut Ui,
    w: &Workspace,
    spec: &Spec,
    actions: &mut Vec<Action>,
    expanded: bool,
) -> Result<()> {
    let edges = links(w);
    let initial = match spec.id {
        Some(_) => spec.page_ref(w)?.id,
        None => edges
            .iter()
            .max_by_key(|(_, targets)| targets.len())
            .map(|(&id, _)| id)
            .context("No linked pages")?,
    };
    let key = ui.make_persistent_id(("graph", initial));
    let focus = ui
        .data(|d| d.get_temp::<Id>(key))
        .filter(|id| edges.contains_key(id))
        .unwrap_or(initial);
    let Some(adjacent) = edges.get(&focus) else {
        ui.weak("No links or relations for this page");
        return Ok(());
    };
    let mut neighbors = adjacent.iter().copied().collect::<Vec<_>>();
    neighbors.sort_by_cached_key(|&id| w.item_name(id).to_lowercase());
    neighbors.truncate(
        spec.limit
            .unwrap_or(if expanded { 20 } else { 5 })
            .clamp(1, 100),
    );
    let h = height(ui) + 6.;
    let size = vec2(ui.available_width(), h * neighbors.len() as f32);
    let (bounds, _) = ui.allocate_exact_size(size, Sense::hover());
    let root = Rect::from_center_size(
        bounds.left_center() + vec2(size.x * 0.19, 0.),
        vec2(size.x * 0.38, h - 5.),
    );
    let start = root.right_center();
    let glyph = 24.;
    let dest = bounds.left() + size.x * 0.49;
    let button = |id| Button::new(RichText::new(w.item_name(id)).size(13.)).truncate();
    let r = ui
        .place(root, button(focus).fill(theme::palette().tint))
        .on_hover_text(w.item_name(focus));
    open(r, focus, None, actions);
    for (idx, id) in neighbors.iter().copied().enumerate() {
        let y = bounds.top() + (idx as f32 + 0.5) * h;
        let end = egui::pos2(dest, y);
        let rect = Rect::from_min_size(
            end - vec2(0., (h - 5.) / 2.),
            vec2((bounds.right() - dest - glyph - 4.).max(30.), h - 5.),
        );
        let r = ui.place(rect, button(id)).on_hover_text(w.item_name(id));
        let tint = if r.hovered() || r.has_focus() {
            theme::palette().accent
        } else {
            theme::palette().control_outline
        };
        ui.painter()
            .line_segment([start, end], Stroke::new(1.35, tint));
        ui.painter().circle_filled(end, 2.5, tint);
        open(r, id, None, actions);
        let center = Rect::from_center_size(
            egui::pos2(bounds.right() - glyph / 2., y),
            vec2(glyph, glyph),
        );
        let icon = theme::icon(ui, Icon::Glyph("share-2"), 14.).tint(theme::palette().muted);
        if ui
            .place(center, Button::image(icon).frame_when_inactive(false))
            .accessible_name(format!("Explore {}", w.item_name(id)))
            .on_hover_text("Explore connections")
            .clicked()
        {
            ui.data_mut(|d| d.insert_temp(key, id));
            ui.ctx().request_repaint();
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.weak(format!(
            "{} of {} connections",
            neighbors.len(),
            adjacent.len()
        ));
        if focus != initial && ui.small_button("Reset").clicked() {
            ui.data_mut(|d| d.remove::<Id>(key));
            ui.ctx().request_repaint();
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Schedule;
    use crate::model::RichText as Text;
    fn task(title: &str, checked: bool, day: NaiveDate) -> Block {
        let mut b = Block::of(BlockKind::Checklist { checked });
        b.text = Text::from_plain(title);
        b.reminder = Some(Schedule::new(day));
        b
    }

    #[test]
    fn selected_embed_previews_follow_edits_but_not_unselected_siblings_or_cycles() {
        let mut w = Workspace::default();
        let source = w.add_page("Plan", None);
        let mut task = Block::of(BlockKind::Checklist { checked: false });
        task.text = Text::from_plain("Set date");
        let mut embed = Block::of(BlockKind::PageEmbed { page: Some(source) });
        embed.embedded_blocks = vec![task.id, embed.id];
        let page = w.pages.get_mut(&source).unwrap();
        page.blocks[0].text = Text::from_plain("Unrelated notes");
        page.blocks.extend([task, embed.clone()]);
        assert_eq!(content(&w, &embed), "Plan\n☐ Set date\nPlan");
        w.pages.get_mut(&source).unwrap().blocks[1].text = Text::from_plain("Send invites");
        assert_eq!(content(&w, &embed), "Plan\n☐ Send invites\nPlan");
        w.pages.get_mut(&source).unwrap().trashed = true;
        assert!(content(&w, &embed).is_empty());
    }

    #[test]
    fn nested_task_filters_keep_exact_targets_and_exclude_deleted_pages() -> Result<()> {
        let today = Local::now().date_naive();
        let mut w = Workspace::default();
        let id = w.add_page("Garden", None);
        let today_task = task("Plant tomatoes", false, today);
        let block = today_task.id;
        w.pages.get_mut(&id).unwrap().blocks = vec![Block::in_layout(vec![
            today_task,
            task("Harvest", false, today.pred_opt().unwrap()),
            task("Compost", true, today),
        ])];
        let mut s = Spec {
            kind: "tasks".into(),
            ..Default::default()
        };
        assert_eq!(task_rows(&w, &s, today)?.len(), 2);
        s.operation = Some("today".into());
        assert_eq!(task_rows(&w, &s, today)?[0].block, block);
        s.operation = Some("overdue".into());
        assert_eq!(task_rows(&w, &s, today)?[0].title, "Harvest");
        s.operation = Some("completed".into());
        assert_eq!(task_rows(&w, &s, today)?[0].title, "Compost");
        s.operation = Some("all".into());
        s.query = Some("plnt tom".into());
        assert_eq!(task_rows(&w, &s, today)?[0].block, block);
        w.pages.get_mut(&id).unwrap().trashed = true;
        assert!(task_rows(&w, &s, today)?.is_empty());
        Ok(())
    }

    #[test]
    fn graph_and_tree_follow_distinct_links_and_ownership_and_skip_trash() {
        let mut w = Workspace::default();
        let root = w.add_page("Home", None);
        let child = w.add_page("Notes", Some(root));
        let mut db = Collection::new("Records");
        db.parent = Some(root);
        let relation = db.add_relation("Peers", db.id);
        let a = db.add_record(&mut w.pages, "A");
        let b = db.add_record(&mut w.pages, "B");
        db.records
            .get_mut(&a)
            .unwrap()
            .insert(relation, Cell::Relation(vec![b]));
        let database = db.id;
        w.collections.insert(database, db);
        w.pages.get_mut(&child).unwrap().blocks =
            vec![Block::of(BlockKind::PageLink { page: Some(a) })];
        let paths = children(&w);
        assert_eq!(paths[&Some(database)].len(), 2);
        assert_eq!(paths[&Some(root)].len(), 2);
        assert_eq!(links(&w)[&a], BTreeSet::from([child, b]));
        w.pages.get_mut(&child).unwrap().trashed = true;
        assert_eq!(links(&w)[&a], BTreeSet::from([b]));
        assert_eq!(children(&w)[&Some(root)], vec![database]);
    }

    #[test]
    fn all_note_cards_stay_within_the_sidebar() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut w = Workspace::default();
        let root = w.add_page("Garden", None);
        let kid = w.add_page("Tomatoes".repeat(28), Some(root));
        let today = Local::now().date_naive();
        let note = task("Plant tomatoes", false, today);
        let block = note.id;
        w.pages.get_mut(&root).unwrap().blocks =
            vec![note, Block::of(BlockKind::PageLink { page: Some(kid) })];
        for kind in ["tree", "graph", "page", "block", "search", "tasks"] {
            let s = Spec {
                kind: kind.into(),
                id: Some(if kind == "block" { block } else { root }),
                query: Some("tomatoes".into()),
                ..Default::default()
            };
            for width in [202., 336., 628.] {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 600.))),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    ui.set_width(width);
                    let mut actions = vec![];
                    show(ui, &w, &s, &mut actions, width > 500., false).unwrap();
                    assert!(actions.is_empty());
                    assert!(
                        ui.min_rect().width() <= width + 1.,
                        "{kind} overflows at {width}: {:?}",
                        ui.min_rect()
                    );
                })
                .drop_without_applying_deltas();
            }
        }
    }
}
