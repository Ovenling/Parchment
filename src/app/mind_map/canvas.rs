//! Shared interactive canvas for full pages and live map embeds.
//! Only the final drag result is saved. The camera belongs to this view.
mod cards;
mod colors;
pub(super) mod database;
mod layout;
mod text;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Key, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, Vec2, epaint::CubicBezierShape, pos2, vec2,
};

use self::colors::branch_color;
use self::layout::Node;
#[cfg(test)]
use self::layout::arrange;
use crate::{
    menu,
    model::{Id, MapNode, Page, Workspace},
    theme::{self, Icon},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Select(Id),
    Edit(Id),
    Child(Id),
    Sibling(Id),
    Embed(Id),
    EmbedBlocks(Id),
    Delete(Id),
    Reparent(Id, Id),
    Move(Id, i32, i32),
    Resize(Id, Option<[u16; 2]>),
    Reset,
    Open(Id),
    OpenView(Id, Id),
}

#[derive(Clone, Copy)]
struct Resize {
    node: Id,
    press: Pos2,
    original: Rect,
    original_pan: Vec2,
}

impl Resize {
    fn size(self, pointer: Pos2, zoom: f32) -> [u16; 2] {
        let size = (self.original.size() + (pointer - self.press)) / zoom;
        MapNode::clamp_size([size.x.round() as u16, size.y.round() as u16])
    }
}

#[derive(Clone, Copy)]
struct Pan {
    button: PointerButton,
    press: Pos2,
    original: Vec2,
}

#[derive(Clone, Default)]
struct View {
    zoom: f32,
    pan: Vec2,
    pan_drag: Option<Pan>,
    selection: Option<(Id, Pos2)>,
    drag: Option<(Id, Pos2)>,
    resize: Option<Resize>,
    size: Vec2,
    fitted: bool,
    node_count: usize,
}

impl View {
    fn fit(&mut self, area: Rect, bounds: Rect) {
        self.zoom = (area.size() / bounds.size()).min_elem().clamp(0.01, 1.);
        self.pan = -bounds.center().to_vec2() * self.zoom;
        self.fitted = true;
    }

    fn zoom_at(&mut self, zoom: f32, cursor: Vec2) {
        let next = zoom.clamp(0.01, 2.5);
        self.pan = cursor + (self.pan - cursor) * (next / self.zoom);
        self.zoom = next;
        self.fitted = false;
    }

    fn screen(&self, area: Rect, rect: Rect) -> Rect {
        Rect::from_center_size(
            area.center() + self.pan + rect.center().to_vec2() * self.zoom,
            rect.size() * self.zoom,
        )
    }

    fn reveal(&mut self, area: Rect, node: Rect) {
        let rect = self.screen(area, node);
        if !area.expand(0.5).contains_rect(rect) {
            self.pan += area.center() - rect.center();
            self.fitted = false;
        }
    }

    // A node, its resize grip, or a control may own the hit. Capture the
    // auxiliary button for this canvas only, leaving plain clicks to egui.
    fn pan_with_mouse(&mut self, ui: &Ui, canvas: &egui::Response) -> bool {
        let pressed = ui.input(|i| {
            [PointerButton::Middle, PointerButton::Secondary]
                .into_iter()
                .find(|&button| i.pointer.button_pressed(button))
                .zip(i.pointer.press_origin())
        });
        if let Some((button, press)) = pressed
            && ui.rect_contains_pointer(canvas.rect)
            && ui.clip_rect().contains(press)
        {
            ui.ctx().set_dragged_id(canvas.id);
            self.pan_drag = Some(Pan {
                button,
                press,
                original: self.pan,
            });
        }
        let Some(drag) = self.pan_drag else {
            return false;
        };
        let (down, pointer) = ui.input(|i| {
            let p = &i.pointer;
            let down = p.button_down(drag.button);
            let dragging = p.is_decidedly_dragging() && (down || p.button_released(drag.button));
            (down, p.interact_pos().filter(|_| dragging))
        });
        if !down {
            self.pan_drag = None;
        }
        if let Some(pos) = pointer {
            self.pan = drag.original + (pos - drag.press);
            self.fitted = false;
            return true;
        }
        false
    }

    fn navigate(&mut self, ui: &Ui, canvas: &egui::Response, area: Rect, embedded: bool) {
        if !ui.rect_contains_pointer(canvas.rect) {
            return;
        }
        if let Some(touch) = ui.input(|i| i.multi_touch()) {
            if canvas.rect.contains(touch.center_pos) {
                // The reported center already includes this frame's movement.
                self.pan += touch.translation_delta;
                self.zoom_at(
                    self.zoom * touch.zoom_delta,
                    touch.center_pos - area.center(),
                );
            }
            return;
        }
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
            let opts = ui.ctx().options(|o| o.input_options);
            let factor = ui.input_mut(|input| {
                // Ordinary scrolling still belongs to the document around an
                // embedded map. In a full canvas consume egui's smoothed tail
                // without moving the camera again after the wheel has stopped.
                if !embedded {
                    input.smooth_scroll_delta.y = 0.;
                }
                zoom_factor(
                    &input.events,
                    opts,
                    input.viewport_rect().height(),
                    embedded,
                )
            });
            if factor != 1. {
                self.zoom_at(self.zoom * factor, pos - area.center());
            }
        }
        if canvas.dragged_by(PointerButton::Primary) {
            self.pan += canvas.drag_delta();
            self.fitted = false;
        }
    }
}

/// Wheel ticks should reach the requested scale in the input frame. Using
/// smooth_scroll_delta would spread a detent over many separate layouts.
fn zoom_factor(
    events: &[egui::Event],
    options: egui::InputOptions,
    height: f32,
    embedded: bool,
) -> f32 {
    let mut factor = 1.;
    for event in events {
        match *event {
            egui::Event::Zoom(ratio) => factor *= ratio,
            egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                phase: egui::TouchPhase::Move,
                ..
            } => {
                let points = match unit {
                    egui::MouseWheelUnit::Point => 1.,
                    egui::MouseWheelUnit::Line => options.line_scroll_speed,
                    egui::MouseWheelUnit::Page => height,
                };
                let change = if modifiers.matches_any(options.zoom_modifier) {
                    (delta.x + delta.y) * options.scroll_zoom_speed
                } else if embedded || modifiers.matches_any(options.horizontal_scroll_modifier) {
                    continue;
                } else {
                    delta.y * 0.003
                };
                factor *= (points * change).exp();
            }
            _ => {}
        }
    }
    factor
}

pub(super) fn show(
    ui: &mut Ui,
    page: &Page,
    workspace: &Workspace,
    databases: &mut crate::database_ui::DatabaseUi,
    selected: Option<Id>,
    embedded: bool,
    height: f32,
) -> Option<Action> {
    let map = page.mind_map.as_ref()?;
    let editable = !embedded && !page.locked;
    let touch = theme::touch(ui.ctx());
    // Scroll the containing document normally on touch. Pinch remains available.
    let sense = if embedded && touch {
        Sense::click()
    } else {
        Sense::click_and_drag()
    };
    let (rect, canvas) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let id = canvas.id.with(("mind-map", page.id, embedded));
    let ui = &mut ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
    ui.shrink_clip_rect(rect);
    let mut view = ui
        .data_mut(|d| d.remove_temp::<View>(id))
        .unwrap_or_default();
    let mut action = None;
    let size = if touch { 38. } else { 30. };
    let area = rect.shrink(16.).with_max_y(rect.bottom() - size - 20.);
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let interrupted = !ui.is_enabled()
        || ui.input(|i| i.multi_touch().is_some() || i.key_pressed(Key::Escape) || !i.focused);
    let cancel = !editable || interrupted;
    if cancel {
        view.drag = None;
    }
    if let Some(resize) = view.resize
        && (cancel || pointer.is_none() || !map.nodes.iter().any(|n| n.id == resize.node))
    {
        view.pan = resize.original_pan;
        view.resize = None;
    }
    let resizing = view
        .resize
        .zip(pointer)
        .map(|(r, pos)| (r.node, r.size(pos, view.zoom)));
    let drag = view
        .drag
        .zip(pointer)
        .map(|((node, start), pos)| (node, (pos - start) / view.zoom));
    let mut nodes = layout::arrange_with_previews(page, map, workspace, drag, resizing, |node| {
        ui.data(|d| d.get_temp::<Id>(id.with(node).with("expanded-source")))
    });
    let bounds = nodes.iter().fold(Rect::NOTHING, |r, n| r.union(n.rect));
    let first = view.zoom == 0.;
    let resized = view.size != rect.size();
    let changed = view.node_count != nodes.len();
    view.node_count = nodes.len();
    if first || (view.fitted && resizing.is_none() && (resized || changed || embedded)) {
        view.fit(area, bounds);
        // Keep nearby branches visible as the map grows. A large map needs
        // a readable initial scale, with Fit still available for an overview.
        if changed && !embedded && view.zoom < 0.64 {
            view.zoom = 0.64;
            view.pan = Vec2::ZERO;
            view.fitted = false;
        }
    }
    if let Some(resize) = view.resize
        && let Some((node, size)) = resizing
        && let Some(n) = nodes.iter().find(|n| n.data.id == node)
    {
        // Automatic layout centers whole branches. Keep the grabbed card's
        // upper left fixed on screen while the rest of the tree reflows.
        view.pan = resize.original.min - area.center() - n.rect.min.to_vec2() * view.zoom;
        ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
        if !ui.input(|i| i.pointer.primary_down()) {
            if ui.input(|i| i.pointer.primary_released())
                && size != resize.size(resize.press, view.zoom)
            {
                view.selection = Some((node, n.rect.center()));
                view.fitted = false;
                action = Some(Action::Resize(node, Some(size)));
            } else {
                view.pan = resize.original_pan;
            }
            view.resize = None;
            ui.ctx().request_repaint();
        }
    }
    // Keep the active node reachable after adding or reparenting it, but
    // leave deliberate pans alone until the selection or layout changes.
    if !embedded
        && resizing.is_none()
        && view.drag.is_none()
        && let Some(node) = nodes
            .iter()
            .find(|n| n.data.id == selected.unwrap_or(map.root))
    {
        let selection = (node.data.id, node.rect.center());
        if resized || (changed && view.fitted) || view.selection != Some(selection) {
            view.reveal(area, node.rect);
            view.selection = Some(selection);
        }
    }
    view.size = rect.size();
    let editing = view.drag.is_some() || resizing.is_some();
    let panning = if interrupted || editing || ui.input(|i| i.pointer.primary_down()) {
        view.pan_drag = None;
        false
    } else {
        view.pan_with_mouse(ui, &canvas)
    };
    if !panning && !editing {
        let reading = ui.input(|i| i.pointer.hover_pos()).is_some_and(|pos| {
            nodes
                .iter()
                .any(|n| n.card.is_expanded() && view.screen(area, n.rect).contains(pos))
        });
        view.navigate(ui, &canvas, area, embedded || reading);
    }
    if embedded && canvas.double_clicked() {
        action = Some(Action::Open(page.id));
    }
    let grabbing = panning || canvas.dragged_by(PointerButton::Primary);
    canvas.on_hover_cursor(CursorIcon::Grab);

    background(ui, rect, area.center() + view.pan, view.zoom);
    for node in &mut nodes {
        node.rect = view.screen(area, node.rect);
    }
    let mut drop = None;
    if let Some((source, delta)) = drag {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        if let Some(pos) = pointer.filter(|p| rect.contains(*p))
            && let Some(node) = nodes.iter().find(|n| n.data.id == source)
        {
            drop = nodes
                .iter()
                .rev()
                .find(|n| !n.moving && n.rect.contains(pos))
                .map(|n| n.data.id);
            if ui.input(|i| i.pointer.primary_released()) {
                action = match drop {
                    Some(target) if node.data.parent != Some(target) => {
                        Some(Action::Reparent(source, target))
                    }
                    Some(_) => None,
                    None => Some(Action::Move(
                        source,
                        node.data.x.saturating_add(delta.x.round() as i32),
                        node.data.y.saturating_add(delta.y.round() as i32),
                    )),
                };
            }
        }
    }
    if view.drag.is_some() && !ui.input(|i| i.pointer.primary_down()) {
        view.drag = None;
        ui.ctx().request_repaint();
    }
    for child in &nodes {
        if let Some(parent) = child.parent {
            edge(
                ui,
                nodes[parent].rect,
                child,
                selected == Some(child.data.id),
            );
        }
    }
    for moving in [false, true] {
        for node in nodes.iter().filter(|n| n.moving == moving) {
            if !ui.is_rect_visible(node.rect.expand(24.)) {
                continue;
            }
            let ident = node.data.id;
            let widget = id.with(ident);
            let response = ui
                .interact(node.rect.intersect(rect), widget, sense)
                .accessible_name(node.card.title());
            let active = !embedded && selected == Some(ident);
            let sizing = resizing.is_some_and(|(source, _)| source == ident);
            let hovered = response.hovered() || sizing;
            let target = drop == Some(ident);
            let color = if target {
                egui::Tooltip::for_widget(&response).show(|ui| {
                    let same_parent = drag.is_some_and(|(source, _)| {
                        nodes
                            .iter()
                            .any(|n| n.data.id == source && n.data.parent == Some(ident))
                    });
                    if same_parent {
                        ui.label("Already a child of this node");
                    } else {
                        ui.label(format!("Move under “{}”", node.card.title()));
                    }
                });
                theme::palette().success
            } else {
                branch_color(node.branch)
            };
            let link = paint_card(
                ui,
                widget,
                node,
                CardStyle {
                    selected: active || response.has_focus() || target || sizing,
                    hovered,
                    color,
                    zoom: view.zoom,
                },
                databases,
            );
            if response.clicked() {
                action = Some(if embedded {
                    Action::Open(page.id)
                } else if response.double_clicked() || !response.clicked_by(PointerButton::Primary)
                {
                    Action::Edit(ident)
                } else {
                    Action::Select(ident)
                });
            }
            if response.dragged_by(PointerButton::Primary)
                && ui.input(|i| i.multi_touch().is_none())
            {
                if !editable {
                    view.pan += response.drag_delta();
                    view.fitted = false;
                } else if response.drag_started_by(PointerButton::Primary) {
                    view.drag = ui.input(|i| i.pointer.press_origin()).map(|p| (ident, p));
                }
            }
            if editable && view.drag.is_none() && (resizing.is_none() || sizing) {
                let grip = resize_grip(ui, widget, node.rect, active || hovered, color, touch);
                if grip.drag_started_by(PointerButton::Primary)
                    && !cancel
                    && let Some(press) = ui.input(|i| i.pointer.press_origin())
                {
                    view.resize = Some(Resize {
                        node: ident,
                        press,
                        original: node.rect,
                        original_pan: view.pan,
                    });
                    ui.ctx().request_repaint();
                }
                if grip.double_clicked() {
                    action = Some(Action::Resize(ident, None));
                }
            }
            if editable && resizing.is_none() {
                if !panning
                    && let Some(popup) = menu::context(&response).show(|ui| node_menu(ui, node))
                {
                    action = popup.inner.or(action);
                }
                if active
                    && view.drag.is_none()
                    && let Some(plus) = add_button_rect(node, &nodes, rect, touch)
                    && icon_button(
                        ui,
                        widget.with("child"),
                        plus,
                        Icon::Plus,
                        "Add child",
                        true,
                    )
                {
                    action = Some(Action::Child(ident));
                }
            }
            if let Some(target) = link.filter(|_| !moving && resizing.is_none()) {
                action = Some(target);
            }
            response.on_hover_cursor(CursorIcon::PointingHand);
        }
    }
    let camera = (view.pan, view.zoom);
    if controls(ui, rect, size, &mut view, area, bounds, embedded) {
        action = Some(Action::Open(page.id));
    }
    if grabbing {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    if action == Some(Action::Reset) {
        view = View::default();
    }
    if camera != (view.pan, view.zoom) {
        // The floating controls are drawn after the canvas.
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, view));
    action
}

// At the edge of a fitted map, wrap the shortcut onto the top or bottom
// of the card. The toolbar remains available if there is no clear space.
fn add_button_rect(node: &Node<'_>, nodes: &[Node<'_>], canvas: Rect, touch: bool) -> Option<Rect> {
    let diameter = if touch { 34. } else { 24. };
    let offset = diameter / 2. - 2.;
    let side = node.rect.center() + vec2(node.direction() * (node.rect.width() / 2. + offset), 0.);
    [
        side,
        node.rect.center_bottom() + vec2(0., offset),
        node.rect.center_top() - vec2(0., offset),
    ]
    .into_iter()
    .map(|pos| Rect::from_center_size(pos, Vec2::splat(diameter)))
    .find(|button| {
        canvas.shrink(3.).contains_rect(*button)
            && nodes
                .iter()
                .all(|other| other.data.id == node.data.id || !button.intersects(other.rect))
    })
}

fn resize_grip(
    ui: &Ui,
    widget: egui::Id,
    rect: Rect,
    show: bool,
    color: Color32,
    touch: bool,
) -> egui::Response {
    let side = (rect.height().min(rect.width()) * 0.5).min(if touch { 32. } else { 20. });
    let corner = rect.right_bottom();
    let hit = Rect::from_min_max(corner - Vec2::splat(side), corner);
    let grip = ui
        .interact(hit, widget.with("resize"), Sense::click_and_drag())
        .accessible_name("Resize node")
        .on_hover_cursor(CursorIcon::ResizeNwSe)
        .on_hover_text("Drag to resize · Double-click for automatic size");
    if side >= 12. && (show || grip.hovered() || grip.dragged()) {
        let color = if grip.hovered() || grip.dragged() {
            color
        } else {
            theme::palette().muted
        };
        for line in [6., 10.] {
            let start = corner - Vec2::splat(5.);
            ui.painter().line_segment(
                [start - vec2(line, 0.), start - vec2(0., line)],
                Stroke::new(1.5, color),
            );
        }
    }
    grip
}

fn node_menu(ui: &mut Ui, node: &Node<'_>) -> Option<Action> {
    menu::prepare(ui);
    let id = node.data.id;
    let mut choice = None;
    if let Some(link) = node.card.link() {
        if menu::action(ui, Icon::ExternalLink, "Open linked page").clicked() {
            choice = Some(Action::Open(link.id));
        }
        ui.separator();
    }
    for (icon, label, action) in [
        (Icon::Pencil, "Edit node", Action::Edit(id)),
        (Icon::Plus, "Add child", Action::Child(id)),
        (
            Icon::Glyph("corner-down-right"),
            "Add sibling",
            Action::Sibling(id),
        ),
        (Icon::FileSymlink, "Embed page as child…", Action::Embed(id)),
        (
            Icon::Glyph("blocks"),
            "Embed blocks as child…",
            Action::EmbedBlocks(id),
        ),
    ] {
        if action == Action::Sibling(id) && node.parent.is_none() {
            continue;
        }
        if menu::action(ui, icon, label).clicked() {
            choice = Some(action);
        }
    }
    ui.separator();
    if node.data.size.is_some() && menu::action(ui, Icon::Maximize2, "Reset node size").clicked() {
        choice = Some(Action::Resize(id, None));
    }
    if menu::action(ui, Icon::Reset, "Reset map layout").clicked() {
        choice = Some(Action::Reset);
    }
    if node.parent.is_some() && menu::danger(ui, Icon::Trash2, "Delete node…").clicked() {
        choice = Some(Action::Delete(id));
    }
    if choice.is_some() {
        ui.close();
    }
    choice
}

fn background(ui: &Ui, rect: Rect, origin: Pos2, zoom: f32) {
    let p = ui.painter();
    let colors = theme::palette();
    p.rect(
        rect,
        9.,
        colors.sidebar,
        Stroke::new(1., colors.line),
        StrokeKind::Inside,
    );
    let spacing = 26. * zoom.clamp(0.8, 1.6);
    let clip = ui.clip_rect().intersect(rect.shrink(4.));
    if !clip.is_positive() {
        return;
    }
    // Draw one repeating tile instead of rebuilding a quad for every dot.
    // Tint it here so changing themes can reuse the same texture.
    let key = egui::Id::unique("mind-map-dot-tile");
    let tile = ui
        .data(|d| d.get_temp::<egui::TextureHandle>(key))
        .unwrap_or_else(|| {
            let mut pixels = vec![Color32::TRANSPARENT; 32 * 32];
            for y in 15..=16 {
                for x in 15..=16 {
                    pixels[y * 32 + x] = Color32::WHITE;
                }
            }
            let image = egui::ColorImage::new([32, 32], pixels);
            let handle =
                ui.ctx()
                    .load_texture("mind-map-grid", image, egui::TextureOptions::LINEAR_REPEAT);
            ui.data_mut(|d| d.insert_temp(key, handle.clone()));
            handle
        });
    let offset = (clip.min - origin) / spacing;
    let start = pos2(offset.x.rem_euclid(1.) + 0.5, offset.y.rem_euclid(1.) + 0.5);
    p.image(
        tile.id(),
        clip,
        Rect::from_min_size(start, clip.size() / spacing),
        colors.control_outline.gamma_multiply(0.38),
    );
}

fn edge(ui: &Ui, parent: Rect, child: &Node<'_>, selected: bool) {
    let end = child.rect;
    if !ui.is_rect_visible(parent.union(end)) {
        return;
    }
    let a = parent.center();
    let b = end.center();
    let (start, finish, handle) = if (b.x - a.x).abs() > (parent.width() + end.width()) * 0.5 {
        let dir = (b.x - a.x).signum();
        let start = a + vec2(dir * parent.width() / 2., 0.);
        let finish = b - vec2(dir * end.width() / 2., 0.);
        (start, finish, vec2((finish.x - start.x) * 0.5, 0.))
    } else {
        let dy = (b.y - a.y).signum();
        let start = a + vec2(0., dy * parent.height() / 2.);
        let finish = b - vec2(0., dy * end.height() / 2.);
        (start, finish, vec2(0., (finish.y - start.y) / 2.))
    };
    let color = branch_color(child.branch);
    let stroke = if selected || child.moving {
        Stroke::new(2.6, color)
    } else {
        Stroke::new(1.8, color.gamma_multiply(0.76))
    };
    ui.painter().add(CubicBezierShape::from_points_stroke(
        [start, start + handle, finish - handle, finish],
        false,
        Color32::TRANSPARENT,
        stroke,
    ));
}

struct CardStyle {
    selected: bool,
    hovered: bool,
    color: Color32,
    zoom: f32,
}

fn paint_card(
    ui: &mut Ui,
    id: egui::Id,
    node: &Node<'_>,
    style: CardStyle,
    databases: &mut crate::database_ui::DatabaseUi,
) -> Option<Action> {
    let CardStyle {
        selected,
        hovered,
        color,
        zoom,
    } = style;
    let p = ui.painter().clone();
    let rect = node.rect;
    let colors = theme::palette();
    let focused = selected || node.moving;
    let fill = if node.parent.is_none() {
        colors.tint
    } else if hovered {
        colors.hover
    } else {
        colors.surface
    };
    let stroke = if focused {
        Stroke::new(2., color)
    } else if hovered {
        Stroke::new(1., color)
    } else {
        Stroke::new(1., colors.line)
    };
    let radius = (rect.height() * 0.25).min(10.) as u8;
    if focused {
        p.rect_filled(rect.expand(4.), radius + 4, color.gamma_multiply(0.16));
    }
    p.rect_filled(rect, radius, fill);
    let opened = node.card.paint(ui, id, rect, color, zoom, databases);
    p.rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    if rect.width() > 66. {
        let size = zoom.min(1.4);
        let mark = Rect::from_center_size(
            rect.left_center() + vec2(6. * size, 0.),
            vec2(3. * size, 22. * size),
        );
        p.rect_filled(mark, 2., color);
    }
    opened
}

fn icon_button(ui: &Ui, id: egui::Id, rect: Rect, icon: Icon, label: &str, primary: bool) -> bool {
    let response = ui
        .interact(rect, id, Sense::click())
        .accessible_name(label)
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label);
    let colors = theme::palette();
    let active = response.hovered() || response.has_focus();
    let color = if primary {
        ui.painter().circle_filled(
            rect.center(),
            rect.width() / 2.,
            if active {
                colors.accent
            } else {
                colors.primary
            },
        );
        colors.on_primary
    } else {
        if active {
            ui.painter().rect_filled(rect, 6., colors.hover);
        }
        colors.ink
    };
    theme::icon(ui, icon, 16.)
        .tint(color)
        .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(16.)));
    response.clicked()
}

fn controls(
    ui: &Ui,
    rect: Rect,
    size: f32,
    view: &mut View,
    area: Rect,
    bounds: Rect,
    embedded: bool,
) -> bool {
    let id = ui.make_persistent_id("map-camera");
    let colors = theme::palette();
    let percent = if rect.width() > 280. { 54. } else { 0. };
    let start = rect.left_bottom() + vec2(12., -12. - size);
    let panel = Rect::from_min_size(start, vec2(3. * size + percent, size));
    let frame = |r: Rect| {
        ui.painter().rect(
            r.expand(3.),
            9.,
            colors.surface,
            Stroke::new(1., colors.line),
            StrokeKind::Inside,
        );
    };
    frame(panel);
    let button = |x: f32| Rect::from_min_size(start + vec2(x, 0.), Vec2::splat(size));
    if icon_button(ui, id.with("-"), button(0.), Icon::Minus, "Zoom out", false) {
        view.zoom_at(view.zoom / 1.25, Vec2::ZERO);
    }
    if percent > 0. {
        let r = Rect::from_min_size(start + vec2(size, 0.), vec2(percent, size));
        let reset = ui
            .interact(r, id.with("100%"), Sense::click())
            .accessible_name("Actual size")
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Actual size");
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            format!("{:.0}%", view.zoom * 100.),
            FontId::proportional(12.),
            if reset.hovered() {
                colors.accent
            } else {
                colors.nav_text
            },
        );
        if reset.clicked() {
            view.zoom_at(1., Vec2::ZERO);
        }
    }
    if icon_button(
        ui,
        id.with("+"),
        button(size + percent),
        Icon::Plus,
        "Zoom in",
        false,
    ) {
        view.zoom_at(view.zoom * 1.25, Vec2::ZERO);
    }
    if icon_button(
        ui,
        id.with("fit"),
        button(2. * size + percent),
        Icon::Glyph("scan"),
        "Fit map",
        false,
    ) {
        view.fit(area, bounds);
    }
    if embedded {
        let r = Rect::from_min_size(pos2(rect.right() - size - 12., start.y), Vec2::splat(size));
        frame(r);
        return icon_button(
            ui,
            id.with("open"),
            r,
            Icon::Maximize2,
            "Open mind map",
            false,
        );
    }
    false
}

#[cfg(test)]
mod tests;
