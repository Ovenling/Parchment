//! Hit-test against the rendered slice of the tree
//! and defer the workspace mutation until the drag is released.
use super::*;
use crate::{
    model::DropPosition,
    theme::reorder::{Guide, progress},
};
use egui::{
    CursorIcon, DragAndDrop, PointerButton, Pos2, Rect, Response, Stroke, StrokeKind, pos2, vec2,
};

#[derive(Clone)]
pub(super) struct Drag {
    pub(super) source: Id,
    title: String,
    origin: Rect,
}

pub(super) struct Row {
    id: Id,
    page: bool,
    depth: usize,
    rect: Rect,
}

impl Row {
    pub(super) fn register(button: &Response, item: &NavigationItem, depth: usize) -> Self {
        if button.drag_started_by(PointerButton::Primary) {
            button.dnd_set_drag_payload(Drag {
                source: item.id,
                title: item.title.clone(),
                origin: button.rect,
            });
        }
        Self {
            id: item.id,
            page: matches!(item.route, Route::Page(_)),
            depth,
            rect: button.rect,
        }
    }
}

fn destination(rows: &[Row], pointer: Pos2) -> (DropPosition, Rect) {
    let Some(index) = rows
        .iter()
        .position(|row| pointer.y <= row.rect.bottom() + 1.0)
    else {
        return (DropPosition::Root, Rect::NOTHING);
    };
    let row = &rows[index];
    let relative = (pointer.y - row.rect.top()) / row.rect.height();
    if row.page && (0.25..=0.75).contains(&relative) {
        return (DropPosition::Inside(row.id), row.rect);
    }
    if relative < 0.5 {
        (DropPosition::Before(row.id), row.rect)
    } else {
        // Inserting after an expanded folder also comes after its descendants.
        let last = rows[index + 1..]
            .iter()
            .take_while(|r| r.depth > row.depth)
            .last()
            .unwrap_or(row);
        let mut rect = row.rect;
        rect.set_bottom(last.rect.bottom());
        (DropPosition::After(row.id), rect)
    }
}

// Keep geometry in list coordinates: scrolling during an animation moves the
// whole tree, without restarting the transition or changing the drop zone.
#[derive(Default)]
pub(super) struct Motion {
    origin: Pos2,
    guide: Option<Guide>,
    landing: Option<Landing>,
}

struct Landing {
    source: Id,
    before: std::collections::BTreeMap<Id, Rect>,
    started: f64,
    progress: f32,
}

impl Motion {
    pub(super) fn begin(&mut self, ui: &Ui, content: Rect, entries: &[sidebar::Entry]) {
        self.origin = content.min;
        let dragging = DragAndDrop::payload::<Drag>(ui.ctx()).is_some();
        if dragging {
            if self.landing.take().is_some() {
                self.guide = None;
            }
        } else if let Some(landing) = &mut self.landing {
            // Appending to a collapsed folder can reveal enough children to
            // push the new slot outside the virtualized slice. Reveal it once.
            if landing.progress == 0.
                && let Some(index) = entries.iter().position(|e| e.item.id == landing.source)
            {
                let row = sidebar::row_height(ui);
                let start = content.top() + index as f32 * (row + ui.spacing().item_spacing.y);
                if start < ui.clip_rect().top() || start + row > ui.clip_rect().bottom() {
                    ui.scroll_to_rect(
                        Rect::from_x_y_ranges(content.x_range(), start..=start + row),
                        None,
                    );
                }
            }
            let duration = theme::reorder::duration(ui).min(0.18);
            landing.progress = progress(ui.input(|i| i.time), landing.started, duration);
            if landing.progress < 1. {
                ui.ctx().request_repaint();
            } else {
                self.landing = None;
                self.guide = None;
            }
        } else {
            self.guide = None;
        }
    }

    pub(super) fn button(&self, ui: &mut Ui, id: Id, button: Button<'static>) -> Response {
        let Some(landing) = &self.landing else {
            return ui.add(button);
        };
        let Some(old) = landing.before.get(&id) else {
            return ui.add(button);
        };
        // Reserve the final position immediately so neighbors and the scroll
        // extent are independent of the animation. Draw the moving page above
        // the rows it crosses, with the original tree clip.
        let size = vec2(ui.available_width(), sidebar::row_height(ui));
        let (_, slot) = ui.allocate_space(size);
        let rect = old
            .translate(self.origin.to_vec2())
            .lerp_towards(&slot, landing.progress);
        let mut builder = egui::UiBuilder::new().max_rect(rect);
        if id == landing.source {
            let parent = ui.layer_id();
            let layer = egui::LayerId::new(parent.order, ui.make_persistent_id("moving-page"));
            ui.ctx().set_sublayer(parent, layer);
            builder = builder.layer_id(layer);
        }
        let mut row = ui.new_child(builder);
        if id == landing.source {
            row.painter().rect_filled(rect, 7, theme::palette().sidebar);
            row.painter().rect_filled(
                rect,
                7,
                theme::palette()
                    .accent
                    .linear_multiply(0.16 * (1. - landing.progress)),
            );
        }
        row.add(button.min_size(rect.size()))
    }

    fn line(&mut self, ui: &Ui, target: Rect, alpha: f32) {
        theme::reorder::line(&mut self.guide, ui, self.origin, target, alpha);
    }

    fn land(&mut self, ui: &Ui, drag: &Drag, rows: &[Row]) {
        self.landing = Some(Landing {
            source: drag.source,
            before: std::iter::once((drag.source, drag.origin))
                .chain(rows.iter().map(|r| (r.id, r.rect)))
                .map(|(id, r)| (id, r.translate(-self.origin.to_vec2())))
                .collect(),
            started: ui.input(|i| i.time),
            progress: 0.,
        });
    }
}

fn marker(target: DropPosition, rect: Rect, rows: &[Row], content: Rect) -> Rect {
    let (left, y) = match target {
        DropPosition::Before(_) => (rect.left(), rect.top() - 1.),
        DropPosition::After(_) => (rect.left(), rect.bottom() + 1.),
        DropPosition::Root => (content.left(), content.bottom() + 1.),
        DropPosition::Inside(id) => {
            // Inside appends to the parent's children. Indent the insertion
            // line even when the parent is collapsed or has no children yet.
            let mut children = rows.iter().skip_while(|row| row.id != id);
            let parent = children.next().expect("visible parent");
            let last = children
                .take_while(|r| r.depth > parent.depth)
                .last()
                .unwrap_or(parent);
            let indent = sidebar::indent(parent.depth + 1, content.width());
            (content.left() + indent, last.rect.bottom() + 1.)
        }
    };
    Rect::from_min_max(pos2(left, y), pos2(content.right(), y)).translate(-content.min.to_vec2())
}

fn highlight(ui: &Ui, rect: Rect) {
    #[cfg(any(target_os = "linux", windows))]
    ovenling_ui::drop_target(ui, rect, 1, true);
    #[cfg(not(any(target_os = "linux", windows)))]
    ui.painter().rect(
        rect,
        6,
        theme::palette().accent.linear_multiply(0.13),
        Stroke::new(1.0, theme::palette().accent),
        StrokeKind::Inside,
    );
}

fn preview(ui: &Ui, pos: Pos2, title: &str) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        ui.scope_id().with("tree-preview"),
    ));
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        egui::FontId::proportional(14.0),
        theme::palette().ink,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(204.0);
    let text = painter.layout_job(job);
    let rect = Rect::from_min_size(pos + vec2(14.0, 16.0), text.size() + vec2(20.0, 12.0));
    painter.rect(
        rect,
        6,
        theme::palette().surface,
        Stroke::new(1.0, theme::palette().control_outline),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + vec2(10.0, 6.0), text, theme::palette().ink);
}

impl Notebook {
    pub(super) fn tree_drop(&mut self, ui: &mut Ui, rows: &[Row], heading: Rect, content: Rect) {
        let Some(drag) = DragAndDrop::payload::<Drag>(ui.ctx()) else {
            if let Some(landing) = &self.sidebar_motion.landing
                && let Some(guide) = &self.sidebar_motion.guide
            {
                let fade = (1. - landing.progress).sqrt();
                self.sidebar_motion.line(ui, guide.to, fade);
            }
            return;
        };
        let Some(pos) = ui.ctx().pointer_interact_pos() else {
            return;
        };
        let released = ui.input(|i| i.pointer.primary_released());
        if !released {
            preview(ui, pos, &drag.title);
        }
        let viewport = ui.clip_rect().intersect(Rect::from_x_y_ranges(
            content.x_range(),
            content.top()..=ui.clip_rect().bottom(),
        ));
        let on_heading = heading.intersect(ui.clip_rect()).contains(pos);
        if !on_heading && !viewport.contains(pos) {
            ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
            return;
        }
        if !on_heading && !released {
            let speed = ui.input(|i| i.stable_dt.min(0.05)) * 360.0;
            let dy = if pos.y < viewport.top() + 25.0
                && heading.top().min(content.top()) < ui.clip_rect().top()
            {
                speed
            } else if pos.y > viewport.bottom() - 25.0 && content.bottom() > viewport.bottom() {
                -speed
            } else {
                0.0
            };
            if dy != 0.0 {
                ui.scroll_with_delta(vec2(0.0, dy));
                ui.ctx().request_repaint();
            }
        }
        let (target, rect) = if on_heading {
            (DropPosition::Root, heading)
        } else {
            destination(rows, pos)
        };
        if released {
            DragAndDrop::clear_payload(ui.ctx());
            if self.workspace.move_item(drag.source, target) {
                self.sidebar_tree = None;
                if let DropPosition::Inside(id) = target {
                    self.collapsed.remove(&id);
                }
                if theme::reorder::duration(ui) > 0. {
                    self.sidebar_motion
                        .line(ui, marker(target, rect, rows, content), 1.);
                    self.sidebar_motion.land(ui, &drag, rows);
                }
                ui.ctx().request_repaint();
            }
            return;
        }
        if !self.workspace.can_move_item(drag.source, target) {
            #[cfg(any(target_os = "linux", windows))]
            ovenling_ui::drop_target(ui, rect, 1, false);
            ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
            return;
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        match target {
            DropPosition::Inside(_) => highlight(ui, rect),
            DropPosition::Root if on_heading => {
                #[cfg(any(target_os = "linux", windows))]
                ovenling_ui::drop_target(ui, heading, 1, true);
                #[cfg(not(any(target_os = "linux", windows)))]
                ui.painter().rect_stroke(
                    heading,
                    6,
                    Stroke::new(1.0, theme::palette().accent),
                    StrokeKind::Inside,
                );
            }
            _ => {}
        }
        self.sidebar_motion
            .line(ui, marker(target, rect, rows, content), 1.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_drop_zones_handle_nested_rows_and_end_of_list() {
        let row = |y, page, depth| Row {
            id: crate::model::new_id(),
            page,
            depth,
            rect: Rect::from_min_size(pos2(20.0 * depth as f32, y), vec2(260.0, 31.0)),
        };
        let rows = [row(0., true, 0), row(33., false, 1), row(66., true, 0)];
        let target = |y| destination(&rows, pos2(60., y));
        assert_eq!(target(3.).0, DropPosition::Before(rows[0].id));
        assert_eq!(target(16.).0, DropPosition::Inside(rows[0].id));
        let (after, line) = target(29.);
        assert_eq!(after, DropPosition::After(rows[0].id));
        assert_eq!(line.bottom(), rows[1].rect.bottom());
        let content = Rect::from_min_size(Pos2::ZERO, vec2(260., 100.));
        let (nested, folder) = target(16.);
        let inside = marker(nested, folder, &rows, content);
        let outside = marker(after, line, &rows, content);
        assert_eq!(inside.top(), outside.top());
        assert_eq!(inside.width() + sidebar::indent(1, 260.), outside.width());
        assert_eq!(target(43.).0, DropPosition::Before(rows[1].id));
        assert_eq!(target(55.).0, DropPosition::After(rows[1].id));
        assert_eq!(target(102.).0, DropPosition::Root);
    }

    #[test]
    fn moving_between_parents_interpolates_length_and_position_without_snapping() {
        let point = |x, y| Rect::from_min_max(pos2(x, y), pos2(260., y));
        let first = point(0., 1.);
        let second = point(42., 110.);
        let third = point(21., 38.);
        let mut guide = Guide {
            from: first,
            to: first,
            started: 0.,
        };
        assert_eq!(guide.sample(second, 1., 0.1), first);
        let middle = guide.sample(second, 1.04, 0.1);
        assert!(first.top() < middle.top() && middle.top() < second.top());
        assert!(second.width() < middle.width() && middle.width() < first.width());
        assert_eq!(guide.sample(third, 1.04, 0.1), middle);
        assert_eq!(guide.sample(third, 1.15, 0.1), third);
        assert_eq!(guide.sample(first, 1.16, 0.), first);
    }

    #[test]
    fn dropping_into_a_closed_folder_moves_the_row_and_fades_the_guide() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("tree.sqlite3"), None, false)?;
        let source = app.workspace.add_page("Alpha", None);
        let folder = app.workspace.add_page("Target", None);
        app.workspace.add_page("Child", Some(folder));
        app.collapsed.insert(folder);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, time, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1120., 810.))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(280.);
                    ui.spacing_mut().item_spacing.y = 2.;
                    app.show_tree(ui, Rect::NOTHING, true);
                },
            );
            let position = |title| {
                output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.job.text.as_str() == title => {
                            Some(t.pos + t.galley.size() / 2.)
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            let alpha = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Circle(c) if c.radius == 3. => Some(c.fill.a()),
                    _ => None,
                })
                .unwrap_or(0);
            let result = (position("Alpha"), position("Target"), alpha);
            output.drop_without_applying_deltas();
            result
        };
        frame(&mut app, 0., vec![]);
        let (start, dest, _) = frame(&mut app, 0.01, vec![]);
        let pointer = |pos, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]
        };
        frame(&mut app, 0.02, pointer(start, true));
        frame(&mut app, 0.04, vec![egui::Event::PointerMoved(dest)]);
        let (_, _, drag_alpha) = frame(&mut app, 0.09, vec![]);
        assert_eq!(drag_alpha, theme::palette().accent.a());
        frame(&mut app, 0.1, pointer(dest, false));
        assert_eq!(app.workspace.pages[&source].parent, Some(folder));
        assert!(!app.collapsed.contains(&folder));
        let (mid, _, fade) = frame(&mut app, 0.15, vec![]);
        let (end, _, gone) = frame(&mut app, 0.4, vec![]);
        assert!(0 < fade && fade < drag_alpha);
        assert_eq!(gone, 0);
        assert!(
            start.x < mid.x && mid.x < end.x,
            "{start:?} {mid:?} {end:?}"
        );
        assert!(
            start.y < mid.y && mid.y < end.y,
            "{start:?} {mid:?} {end:?}"
        );
        assert!(app.sidebar_motion.landing.is_none());
        Ok(())
    }
}
