//! The graph is a read-only snapshot for the lifetime of one modal. A drag
//! adjusts only its layout. Search includes every match and its direct neighbors.
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use eframe::egui::{
    self, Color32, CursorIcon, FontId, Key, Modifiers, Rect, RichText, Sense, Stroke, Ui, Vec2,
    text::LayoutJob, vec2,
};

use crate::{
    database::{PropertyKind, Value},
    dialog,
    model::{Id, Workspace},
    page_icons,
    theme::{self, Icon},
};

const MIN_ZOOM: f32 = 0.35;
const BASE_MAX_ZOOM: f32 = 6.0;

#[derive(Clone, Default)]
struct Graph {
    links: BTreeMap<Id, BTreeSet<Id>>,
    titles: BTreeMap<Id, String>,
    query: String,
    matches: usize,
    nodes: Vec<Id>,
    edges: Vec<(usize, usize)>,
    positions: Vec<Vec2>,
    pan: Vec2,
    zoom: f32,
}

impl Graph {
    fn new(workspace: &Workspace, current: Option<Id>) -> Self {
        let hidden = workspace.hidden_pages();
        let mut graph = Self::default();
        for (&id, page) in &workspace.pages {
            if !hidden.contains(&id) {
                graph.links.insert(id, BTreeSet::new());
                graph.titles.insert(id, page.display_title().to_lowercase());
            }
        }
        for (from, _, to) in workspace.page_links() {
            graph.connect(from, to);
        }
        for db in workspace.collections.values() {
            for field in db
                .properties
                .iter()
                .filter(|p| !p.archived && p.kind == PropertyKind::Relation)
            {
                for (&from, values) in &db.records {
                    if let Some(Value::Relation(ids)) = values.get(&field.id) {
                        for &to in ids {
                            graph.connect(from, to);
                        }
                    }
                }
            }
        }
        graph.layout(current);
        graph
    }

    fn connect(&mut self, a: Id, b: Id) {
        if a != b && self.links.contains_key(&a) && self.links.contains_key(&b) {
            self.links.get_mut(&a).unwrap().insert(b);
            self.links.get_mut(&b).unwrap().insert(a);
        }
    }

    fn layout(&mut self, current: Option<Id>) {
        let query = self.query.trim().to_lowercase();
        let mut matches: Vec<_> = self
            .titles
            .iter()
            .filter(|(_, title)| title.contains(&query))
            .map(|(&id, title)| {
                let rank = if query.is_empty() {
                    if Some(id) == current {
                        0
                    } else if current.is_some_and(|page| self.links[&id].contains(&page)) {
                        1
                    } else {
                        2
                    }
                } else if title == &query {
                    0
                } else if title.starts_with(&query) {
                    1
                } else {
                    2
                };
                (rank, std::cmp::Reverse(self.links[&id].len()), title, id)
            })
            .collect();
        matches.sort_unstable();
        self.nodes = matches.into_iter().map(|m| m.3).collect();
        self.matches = self.nodes.len();
        let mut indices: HashMap<_, _> = self
            .nodes
            .iter()
            .copied()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        // Only expand the original matches, not neighbors of neighbors. Keep
        // the best title first so that Enter still opens the expected page.
        if !query.is_empty() {
            for i in 0..self.matches {
                for &other in &self.links[&self.nodes[i]] {
                    indices.entry(other).or_insert_with(|| {
                        self.nodes.push(other);
                        self.nodes.len() - 1
                    });
                }
            }
        }
        self.edges.clear();
        for (i, a) in self.nodes.iter().enumerate() {
            for neighbor in &self.links[a] {
                if let Some(&j) = indices.get(neighbor)
                    && j < i
                {
                    self.edges.push((i, j));
                }
            }
        }
        self.positions = arrange(self.nodes.len(), &self.edges);
        self.reset();
    }

    fn reset(&mut self) {
        self.pan = Vec2::ZERO;
        self.zoom = 1.;
    }

    fn max_zoom(&self) -> f32 {
        BASE_MAX_ZOOM.max((self.nodes.len() as f32).sqrt())
    }

    fn zoom_at(&mut self, factor: f32, cursor: Vec2) {
        let zoom = (self.zoom * factor).clamp(MIN_ZOOM, self.max_zoom());
        self.pan = cursor + (self.pan - cursor) * (zoom / self.zoom);
        self.zoom = zoom;
    }

    fn tools(&mut self, ui: &mut Ui, current: Option<Id>, opening: bool) -> Option<Id> {
        let mut chosen = None;
        ui.horizontal(|ui| {
            let search_id = ui.make_persistent_id("query");
            if opening {
                ui.memory_mut(|m| m.request_focus(search_id));
            }
            let field = ui
                .add(
                    theme::search_field(&mut self.query, "Find a page…")
                        .id(search_id)
                        .desired_width((ui.available_width() - 121.).max(48.)),
                )
                .accessible_name("Find a page in the graph");
            if opening && !field.has_focus() {
                field.request_focus();
            }
            if field.changed() {
                self.layout(current);
            }
            if field.lost_focus()
                && ui.input(|i| i.key_pressed(Key::Enter))
                && !self.query.trim().is_empty()
            {
                chosen = self.nodes.first().copied();
            }
            if dialog::icon_button(ui, Icon::Minus, "Zoom out", self.zoom > MIN_ZOOM).clicked() {
                self.zoom_at(0.8, Vec2::ZERO);
            }
            if dialog::icon_button(ui, Icon::Plus, "Zoom in", self.zoom < self.max_zoom()).clicked()
            {
                self.zoom_at(1.25, Vec2::ZERO);
            }
            if dialog::icon_button(ui, Icon::Glyph("scan"), "Reset layout and zoom", true).clicked()
            {
                self.positions = arrange(self.nodes.len(), &self.edges);
                self.reset();
            }
        });
        chosen
    }

    fn canvas(
        &mut self,
        ui: &mut Ui,
        workspace: &Workspace,
        current: Option<Id>,
        height: f32,
    ) -> Option<Id> {
        let (rect, canvas) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8., theme::palette().sidebar);
        if self.nodes.is_empty() {
            let message = if self.links.is_empty() {
                "No pages in this workspace"
            } else {
                "No matching pages"
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                message,
                FontId::proportional(15.),
                theme::palette().muted,
            );
            ui.horizontal(|ui| {
                ui.weak(format!("0 of {} pages", self.links.len()));
            });
            return None;
        }
        if canvas.contains_pointer()
            && let Some(pointer) = ui.input(|i| i.pointer.hover_pos())
        {
            let factor = ui.input(|i| (i.smooth_scroll_delta().y * 0.003).exp() * i.zoom_delta());
            self.zoom_at(factor, pointer - rect.center());
        }
        if canvas.dragged() {
            self.pan += canvas.drag_delta();
        }
        let cursor = if canvas.dragged() {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        };
        canvas.on_hover_cursor(cursor);
        let half = rect.size() * 0.5 - vec2(72., 49.);
        let unit = (half.x / 1.45).min(half.y).max(36.);
        let scale = vec2(1.45 * unit, unit) * self.zoom;
        let center = rect.center() + self.pan;
        // Match hit areas to the spacing on screen. A dense overview uses
        // dots, so zooming reveals icons without changing the set of pages.
        let spacing = scale.y / rings(self.nodes.len()).max(1) as f32;
        let radius = (spacing * 0.33).clamp(1.0, 14.0);
        let hit_size = (spacing * 0.85).clamp(2.0, 35.0);
        let mut hovered = None;
        let mut chosen = None;
        let mut points: Vec<_> = self
            .positions
            .iter()
            .map(|pos| center + *pos * scale)
            .collect();
        let mut visible = Vec::new();
        let dragged = ui.ctx().dragged_id();
        for (i, point) in points.iter_mut().enumerate() {
            let id = self.nodes[i];
            let hit = Rect::from_center_size(*point, Vec2::splat(hit_size)).intersect(rect);
            if !hit.is_positive() && dragged.is_none() {
                continue;
            }
            let widget = ui.make_persistent_id(id);
            if !hit.is_positive() && dragged != Some(widget) {
                continue;
            }
            visible.push(i);
            let response = ui
                .interact(hit, widget, Sense::click_and_drag())
                .accessible_name(workspace.item_name(id));
            if response.dragged() {
                self.positions[i] += response.drag_delta() / scale;
                *point = center + self.positions[i] * scale;
            }
            if response.clicked() {
                chosen = Some(id);
            }
            if response.hovered() || response.dragged() {
                hovered = Some(id);
                ui.ctx().set_cursor_icon(if response.dragged() {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::PointingHand
                });
            }
        }
        let searching = !self.query.trim().is_empty();
        let focus = hovered.or_else(|| {
            if !searching {
                current
            } else {
                self.nodes.first().copied()
            }
        });
        for bright in [false, true] {
            for &(i, j) in &self.edges {
                let incident = focus == Some(self.nodes[i]) || focus == Some(self.nodes[j]);
                if incident == bright && rect.intersects(Rect::from_two_pos(points[i], points[j])) {
                    let stroke = if bright {
                        Stroke::new(
                            1.6,
                            theme::palette()
                                .accent
                                .gamma_multiply(if hovered.is_some() { 0.80 } else { 0.52 }),
                        )
                    } else {
                        Stroke::new(1., theme::palette().line)
                    };
                    painter.line_segment([points[i], points[j]], stroke);
                }
            }
        }
        let mut used = Vec::new();
        if let Some(i) = visible.iter().position(|&i| Some(self.nodes[i]) == focus) {
            visible.swap(0, i);
        }
        ui.scope(|ui| {
            ui.shrink_clip_rect(rect);
            for &i in visible.iter().rev() {
                let id = self.nodes[i];
                let Some(page) = workspace.pages.get(&id) else {
                    continue;
                };
                let p = points[i];
                let active = Some(id) == focus;
                let near = focus.is_some_and(|f| self.links[&id].contains(&f));
                let marked = Some(id) == current || (searching && i < self.matches);
                let color = if active || marked {
                    theme::palette().accent
                } else if near {
                    theme::palette().nav_text
                } else {
                    theme::palette().muted
                };
                let radius = if active { radius * 1.25 } else { radius };
                if active {
                    painter.circle_filled(p, radius * 1.3, theme::palette().tint);
                }
                if radius < 10. {
                    painter.circle_filled(p, radius, color);
                    continue;
                }
                let fill = if active || marked {
                    theme::palette().tint
                } else {
                    theme::palette().surface
                };
                let rim = if active || marked || near {
                    color
                } else {
                    theme::palette().control_outline
                };
                painter.circle(p, radius, fill, Stroke::new(1.2, rim));
                let size = (radius * 1.2).min(16.);
                page_icons::image(ui, page.icon.as_deref(), Icon::FileText, size, color)
                    .paint_at(ui, Rect::from_center_size(p, Vec2::splat(size)));
            }
        });
        // Only measure text for nodes in the viewport at a readable scale.
        // In the overview, hovering still identifies any dot in the footer.
        let mut focus_labeled = false;
        for &i in &visible {
            let id = self.nodes[i];
            let p = points[i];
            let active = Some(id) == focus;
            if radius < 10. && !active {
                continue;
            }
            let color = if active {
                theme::palette().accent
            } else {
                theme::palette().nav_text
            };
            let mut job = LayoutJob::simple(
                workspace.item_name(id).replace('\n', " "),
                FontId::proportional(13.),
                color,
                132.,
            );
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let galley = painter.layout_job(job);
            let Some(title) = [1., -1.]
                .into_iter()
                .map(|side| {
                    Rect::from_center_size(p + vec2(0., (radius + 18.) * side), galley.size())
                })
                .find(|&title| {
                    rect.contains_rect(title)
                        && !used.iter().any(|other: &Rect| other.intersects(title))
                        && !visible
                            .iter()
                            .any(|&j| j != i && title.expand(radius + 3.).contains(points[j]))
                })
            else {
                continue;
            };
            let label = ui
                .interact(
                    title.intersect(rect),
                    ui.make_persistent_id(("label", id)),
                    Sense::click(),
                )
                .accessible_name(workspace.item_name(id))
                .on_hover_cursor(CursorIcon::PointingHand);
            if label.clicked() {
                chosen = Some(id);
            }
            if label.hovered() {
                hovered = Some(id);
            }
            focus_labeled |= active;
            used.push(title.expand(3.));
            painter.rect_filled(title.expand(3.), 4., theme::palette().sidebar);
            painter.galley(title.min, galley, color);
        }
        let count = if self.nodes.len() == self.links.len() {
            format!("{} pages", self.nodes.len())
        } else {
            format!("{} of {} pages", self.nodes.len(), self.links.len())
        };
        let hint = if let Some(id) = hovered.or(focus.filter(|_| !focus_labeled)) {
            format!(
                "{}   ·   {} connected",
                workspace.item_name(id),
                self.links[&id].len()
            )
        } else if rect.width() < 500. {
            "Click a page to open".to_owned()
        } else {
            "Click to open   ·   Drag to move   ·   Scroll to zoom".to_owned()
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(count)
                    .color(theme::palette().accent)
                    .size(13.),
            );
            ui.add(
                egui::Label::new(RichText::new(hint).color(theme::palette().muted).size(13.))
                    .truncate(),
            );
        });
        chosen
    }
}

// Allocate about six more places on each successive ring. This also gives
// the renderer an estimate of the distance between pages at fit-to-window.
fn rings(n: usize) -> usize {
    ((n.saturating_sub(1) as f32 / 3. + 0.25).sqrt() - 0.5).ceil() as usize
}

// Walk each connected component in breadth-first order, starting with the
// current page or best match. Large layouts cost one pass over nodes and links.
fn radial_layout(n: usize, edges: &[(usize, usize)]) -> Vec<Vec2> {
    let mut adjacent = vec![Vec::new(); n];
    for &(i, j) in edges {
        adjacent[i].push(j);
        adjacent[j].push(i);
    }
    let mut seen = vec![false; n];
    let mut queue = VecDeque::new();
    let mut order = Vec::with_capacity(n);
    for root in 0..n {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        queue.push_back(root);
        while let Some(i) = queue.pop_front() {
            order.push(i);
            for &j in &adjacent[i] {
                if !seen[j] {
                    seen[j] = true;
                    queue.push_back(j);
                }
            }
        }
    }
    let mut points = vec![Vec2::ZERO; n];
    let count = rings(n);
    let mut start = 1;
    for ring in 1..=count {
        let end = 1 + (n - 1) * ring * (ring + 1) / (count * (count + 1));
        let step = std::f32::consts::TAU / (end - start) as f32;
        let offset = (ring as f32 * 0.382).fract();
        for (i, &node) in order[start..end].iter().enumerate() {
            points[node] = Vec2::angled((i as f32 + offset) * step) * (ring as f32 / count as f32);
        }
        start = end;
    }
    points
}

// Retain the spring layout on small graphs, where pairwise repulsion is cheap.
fn arrange(n: usize, edges: &[(usize, usize)]) -> Vec<Vec2> {
    if n > 48 {
        return radial_layout(n, edges);
    }
    let mut points: Vec<_> = (0..n)
        .map(|i| Vec2::angled(i as f32 * 2.39996) * (i as f32).sqrt())
        .collect();
    let mut force = vec![Vec2::ZERO; n];
    for step in 0..48 {
        for i in 0..n {
            force[i] = -points[i] * 0.18;
            for j in 0..i {
                let d = points[i] - points[j];
                let push = d / d.length_sq().max(0.01);
                force[i] += push;
                force[j] -= push;
            }
        }
        for &(i, j) in edges {
            let delta = (points[i] - points[j]) * 0.8;
            force[i] -= delta;
            force[j] += delta;
        }
        for i in 1..n {
            let delta = force[i] * 0.18;
            points[i] += delta.normalized() * delta.length().min((48 - step) as f32 * 0.01);
        }
    }
    let size = points
        .iter()
        .map(|v| v.abs().max_elem())
        .fold(0.1, f32::max);
    for p in &mut points {
        *p /= size;
    }
    points
}

pub(super) fn show(
    ctx: &egui::Context,
    workspace: &Workspace,
    current: Option<Id>,
) -> (bool, Option<Id>) {
    let id = egui::Id::unique("page-graph");
    let stored = ctx.data_mut(|d| d.remove_temp::<Graph>(id));
    let opening = stored.is_none();
    let mut state = stored.unwrap_or_else(|| Graph::new(workspace, current));
    let mut open = true;
    let mut chosen = None;
    let available = dialog::available(ctx);
    let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let modal = egui::Modal::new(id)
        .frame(dialog::frame())
        .backdrop_color(Color32::from_black_alpha(150))
        .show(ctx, |ui| {
            ui.set_width(available.x.clamp(190., 1024.));
            dialog::form_style(ui);
            dialog::heading(
                ui,
                "Page graph",
                theme::icon(ui, Icon::Glyph("waypoints"), 18.).tint(theme::palette().accent),
                &mut open,
            );
            // On Android the graph is a navigation surface. Let a tap on
            // Search open the keyboard so it never covers the initial view.
            let autofocus = opening && ctx.os() != egui::os::OperatingSystem::Android;
            let enter = state.tools(ui, current, autofocus);
            chosen = state
                .canvas(
                    ui,
                    workspace,
                    current,
                    (available.y - 138.).clamp(110., 700.),
                )
                .or(enter);
        });
    let close = !open || escape || modal.should_close() || chosen.is_some();
    if !close {
        ctx.data_mut(|d| d.insert_temp(id, state));
    }
    (close, chosen)
}

#[cfg(test)]
mod coverage;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::Collection,
        model::{Block, BlockKind},
    };

    #[test]
    fn graph_merges_duplicate_edges_and_retains_every_visible_page() {
        let mut w = Workspace::default();
        let mut db = Collection::new("People");
        let ann = db.add_record(&mut w.pages, "Ann");
        let pat = db.add_record(&mut w.pages, "Pat");
        let hidden = db.add_record(&mut w.pages, "Removed");
        w.pages.get_mut(&hidden).unwrap().trashed = true;
        let relation = db.add_relation("Knows", db.id);
        db.records
            .get_mut(&ann)
            .unwrap()
            .insert(relation, Value::Relation(vec![ann, pat, hidden]));
        w.collections.insert(db.id, db);
        let other = w.add_page("Notes", None);
        for target in [ann, ann, other] {
            w.pages
                .get_mut(&pat)
                .unwrap()
                .blocks
                .push(Block::of(BlockKind::PageLink { page: Some(target) }));
        }
        for i in 0..100 {
            w.add_page(format!("Page {i}"), None);
        }
        let last = w.add_page("Zürich", None);
        let mut g = Graph::new(&w, Some(ann));
        assert_eq!(g.links[&ann], BTreeSet::from([pat]));
        assert_eq!(g.edges.len(), 2);
        assert_eq!(g.nodes.len(), w.pages.len() - 1);
        assert!(g.nodes.contains(&last));
        assert!(!g.links.contains_key(&hidden));
        g.query = "ZÜR".into();
        g.layout(Some(ann));
        assert_eq!(g.nodes, [last]);
        g.query = "ANN".into();
        g.layout(Some(ann));
        assert_eq!(g.nodes, [ann, pat]);
        assert_eq!(g.edges.len(), 1);
    }

    #[test]
    fn zoom_keeps_point_under_pointer_fixed() {
        let mut g = Graph {
            zoom: 1.,
            pan: vec2(-19., 13.),
            ..Default::default()
        };
        let cursor = vec2(5., -9.);
        let fixed = (cursor - g.pan) / g.zoom;
        for factor in [1.25, 0.8, 100., 0.005] {
            g.zoom_at(factor, cursor);
            assert!((MIN_ZOOM..=g.max_zoom()).contains(&g.zoom));
            assert!((fixed * g.zoom + g.pan - cursor).length() < 0.001);
        }
    }

    #[test]
    fn android_graph_opens_quietly_and_keeps_search_visible_when_resized() {
        use crate::app::mobile::keyboard::{Keyboard, Request};
        let mut workspace = Workspace::default();
        let current = workspace.add_page("Current", None);
        let ctx = egui::Context::default();
        ctx.set_os(egui::os::OperatingSystem::Android);
        ctx.enable_accesskit();
        theme::configure(&ctx);
        let mut keyboard = Keyboard::default();
        let mut requests = Vec::new();
        let mut frame = |bottom, events, requests: &mut Vec<Request>| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(420., 840.))),
                    safe_area_insets: Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
                        top: 24.,
                        bottom,
                        ..Default::default()
                    })),
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert_eq!(show(ui.ctx(), &workspace, Some(current)), (false, None));
                    let ime = ui.ctx().output_mut(|out| out.ime.take());
                    if let Some(request) = keyboard.update(ui.ctx(), ime.as_ref()) {
                        requests.push(request);
                    }
                },
            );
            let search = output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Find a page in the graph"))
                .and_then(|(_, node)| node.bounds())
                .map(|b| egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5));
            output.drop_without_applying_deltas();
            search
        };
        frame(48., vec![], &mut requests);
        let pos = frame(48., vec![], &mut requests).unwrap();
        assert!(requests.is_empty());
        for pressed in [true, false] {
            frame(
                48.,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                &mut requests,
            );
        }
        // A centered dialog may still be using its old height on the first
        // pass after the system keyboard changes the bottom inset.
        for bottom in [348., 348., 348., 48., 48.] {
            frame(bottom, vec![], &mut requests);
        }
        requests.retain(|r| *r != Request::Reopen);
        assert_eq!(requests, [Request::Set("text")]);
    }

    #[test]
    fn modal_search_opens_best_match_with_enter() {
        let mut workspace = Workspace::default();
        let current = workspace.add_page("Current", None);
        let found = workspace.add_page("Notebook", None);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |events| {
            let mut result = (false, None);
            ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(540., 430.))),
                    ..Default::default()
                },
                |ui| result = show(ui.ctx(), &workspace, Some(current)),
            )
            .drop_without_applying_deltas();
            result
        };
        frame(vec![]);
        frame(vec![]);
        frame(vec![egui::Event::Text("Note".into())]);
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(frame(vec![enter]), (true, Some(found)));
    }
}
