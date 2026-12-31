use super::tabs::{Arrangement, Tab};
use super::*;
use egui::{
    Color32, CursorIcon, PointerButton, Rect, Sense, Stroke, StrokeKind, UiBuilder, pos2, vec2,
};

const BAR: f32 = 39.0;
const GUTTER: f32 = 7.0;

#[derive(Clone, Copy)]
struct TabDrag(Id);

pub(super) struct PendingOpen {
    route: Route,
    destination: menu::PageOpen,
    block: Option<Id>,
}

#[derive(Clone, Copy)]
pub(super) enum Command {
    Select(Id),
    Close(Id),
    Duplicate(Id),
    Beside(Id),
    CloseOthers(Id),
    Focus(Id),
    Arrange(Arrangement),
    New,
    Cycle(bool),
    Move(Id, usize),
}

pub(super) fn label(route: Route, workspace: &Workspace) -> (String, Option<&str>, Icon) {
    match route {
        Route::Collection(id) if workspace.collections.contains_key(&id) => {
            let db = &workspace.collections[&id];
            (database_title(db), db.icon.as_deref(), Icon::Table)
        }
        Route::Record { page, .. } | Route::Page(page) if workspace.pages.contains_key(&page) => {
            let page = &workspace.pages[&page];
            (
                page.display_title().to_owned(),
                page.icon.as_deref(),
                if page.mind_map.is_some() {
                    mind_map::ICON
                } else {
                    Icon::FileText
                },
            )
        }
        Route::Trash => ("Trash".to_owned(), None, Icon::Trash2),
        Route::Chats => ("AI chat".to_owned(), None, Icon::Glyph("sparkles")),
        _ => ("New tab".to_owned(), None, Icon::AppWindow),
    }
}

pub(super) fn tab_label<'a>(
    tab: &Tab,
    workspace: &'a Workspace,
) -> (String, Option<&'a str>, Icon) {
    let (mut name, image, mut icon) = label(tab.route, workspace);
    if let Route::Collection(id) = tab.route
        && let Some(db) = workspace.collections.get(&id)
        && let Some(view) = tab
            .databases
            .selected_view(id)
            .and_then(|selected| db.views.iter().find(|v| v.id == selected))
            .or_else(|| db.views.first())
    {
        icon = view_icon(view.layout);
        if !view.name.trim().is_empty() {
            name.push_str(" · ");
            name.push_str(&view.name);
        }
    }
    (name, image, icon)
}

fn active_color(active: bool) -> Color32 {
    if active {
        theme::palette().accent
    } else {
        theme::palette().muted
    }
}

impl Notebook {
    // Finish drawing the source pane before changing its tab or the layout.
    pub(super) fn queue_page_open(
        &mut self,
        route: Route,
        destination: menu::PageOpen,
        block: Option<Id>,
    ) {
        self.pending_open = Some(PendingOpen {
            route,
            destination,
            block,
        });
    }

    pub(super) fn apply_page_open(&mut self) {
        if let Some(open) = self.pending_open.take()
            && self.visible_route(open.route)
        {
            self.open_destination(open.route, Some(open.destination));
            if let Some(block) = open.block {
                self.follow_block(block, None);
            }
        }
    }

    pub(super) fn open_destination(&mut self, route: Route, destination: Option<menu::PageOpen>) {
        match destination {
            Some(menu::PageOpen::Beside) => self.open_beside(route),
            Some(menu::PageOpen::NewTab) => {
                self.tabs.open(route);
            }
            None => self.navigate(route),
        }
    }

    pub(super) fn open_beside(&mut self, route: Route) {
        let original = self.tabs.active;
        let id = self.tabs.open(route);
        self.tabs.activate(original);
        if self.tabs.layout == Arrangement::Single {
            self.tabs.arrange(Arrangement::Columns);
        }
        let slot = (self.tabs.active_slot() + 1) % self.tabs.panes.len();
        self.tabs.assign(id, slot);
    }

    pub(super) fn run_tab_command(&mut self, ctx: &egui::Context, cmd: Command) {
        let tabs = &mut self.tabs;
        let previous = tabs.active;
        match cmd {
            Command::New => {
                tabs.open(Route::Empty);
            }
            Command::Select(id) => tabs.activate(id),
            Command::Close(id) => tabs.close(id),
            Command::CloseOthers(id) => {
                tabs.activate(id);
                tabs.arrange(Arrangement::Single);
                tabs.items.retain(|t| t.id == id);
            }
            Command::Focus(id) => {
                tabs.activate(id);
                tabs.arrange(Arrangement::Single);
            }
            Command::Duplicate(id) | Command::Beside(id) => {
                let Some(tab) = tabs.items.iter().find(|t| t.id == id) else {
                    return;
                };
                let route = tab.route;
                let view = route
                    .collection()
                    .and_then(|db| tab.databases.selected_view(db).map(|v| (db, v)));
                if matches!(cmd, Command::Beside(_)) {
                    self.open_beside(route);
                } else {
                    tabs.open(route);
                }
                if let Some((db, view)) = view {
                    self.tabs.current_mut().databases.select_view(db, view);
                }
            }
            Command::Arrange(layout) => tabs.arrange(layout),
            Command::Cycle(reverse) => tabs.cycle(reverse),
            Command::Move(id, index) => tabs.reorder(id, index),
        }
        let tab = self.tabs.current_mut();
        if tab.route == Route::Empty {
            tab.focus_query = true;
        }
        self.last_typing = None;
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
            m.move_focus(egui::FocusDirection::None);
            if previous != tab.id
                && let Some(id) = tab.keyboard_focus.take()
            {
                m.request_focus(id);
            }
        });
        egui::Popup::close_all(ctx);
        ctx.request_repaint();
    }

    pub(super) fn tab_bar(&mut self, ui: &mut Ui) {
        let touch = cfg!(target_os = "android") || theme::touch(ui.ctx());
        let mut palette = false;
        let mut settings = None;
        let mut cmd = None;
        let mut dragged = None;
        let mut tab_rects = Vec::new();
        let mut strip = Rect::NOTHING;
        let sidebar_shown = self.sidebar_shown(ui.ctx());
        let tools =
            (touch && !sidebar_shown).then(|| self.workspace_tools(ui.available_width() - 380.));
        let tabs = &self.tabs;
        let reveal = tabs.reveal;
        egui::Panel::top("notebook-tabs")
            .resizable(false)
            .exact_size(if touch { 52. } else { BAR })
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::palette().sidebar)
                    .inner_margin(egui::Margin::symmetric(6, 4)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                // Give the toggle and the scrollable strip the same vertical
                // bounds before either lays out its first child.
                ui.horizontal_centered(|ui| {
                    if !sidebar_shown && icon_button(ui, Icon::PanelLeft, "Show sidebar").clicked()
                    {
                        self.sidebar_visible = Some(true);
                    }
                    let controls = if touch { 194. } else { 139. };
                    let available = (ui.available_width()
                        - controls
                        - tools.map_or(0., mobile::WorkspaceTools::width))
                    .max(88.);
                    let tab_width = ((available + 2.0) / tabs.items.len() as f32 - 2.0)
                        .floor()
                        .clamp(110.0, 194.0);
                    let total_width =
                        ((tab_width + 2.0) * tabs.items.len() as f32 - 2.0).min(available);
                    let output = egui::ScrollArea::horizontal()
                        .id_salt("open-tabs")
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .max_width(total_width)
                        .min_scrolled_width(0.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for tab in &tabs.items {
                                    let id = tab.id;
                                    let active = tabs.active == id;
                                    let visible = tabs.panes.contains(&id);
                                    let (name, image, fallback) = tab_label(tab, &self.workspace);
                                    let icon = page_icons::image(
                                        ui,
                                        image,
                                        fallback,
                                        16.0,
                                        active_color(active),
                                    );
                                    let (rect, _) = ui.allocate_exact_size(
                                        vec2(tab_width, if touch { 44. } else { 31. }),
                                        Sense::hover(),
                                    );
                                    tab_rects.push(rect);
                                    if reveal && active {
                                        ui.scroll_to_rect(rect, None);
                                    }
                                    let close = Rect::from_center_size(
                                        rect.right_center()
                                            - vec2(if touch { 20. } else { 15. }, 0.0),
                                        egui::Vec2::splat(if touch { 40. } else { 22. }),
                                    );
                                    let mut body = rect;
                                    body.set_right(close.left());
                                    let key = ui.make_persistent_id(("open-tab", id));
                                    let response = ui
                                        .interact(
                                            body,
                                            key,
                                            if touch {
                                                Sense::click()
                                            } else {
                                                Sense::click_and_drag()
                                            },
                                        )
                                        .accessible_name(&name)
                                        .on_hover_cursor(CursorIcon::PointingHand);
                                    let remove = ui
                                        .interact(close, key.with("close"), Sense::click())
                                        .accessible_name(format!("Close {name}"))
                                        .on_hover_cursor(CursorIcon::PointingHand);
                                    if response.clicked() {
                                        cmd = Some(Command::Select(id));
                                    }
                                    if remove.clicked()
                                        || response.middle_clicked()
                                        || remove.middle_clicked()
                                    {
                                        cmd = Some(Command::Close(id));
                                    }
                                    if response.double_clicked() {
                                        cmd = Some(Command::Focus(id));
                                    }
                                    if response.drag_started_by(PointerButton::Primary) {
                                        response.dnd_set_drag_payload(TabDrag(id));
                                    }
                                    if response.dragged() || response.drag_stopped() {
                                        dragged = Some(id);
                                    }
                                    if ui.is_rect_visible(rect) {
                                        let hover = response.hovered() || remove.hovered();
                                        let fill = if active {
                                            theme::palette().nav_selection
                                        } else if hover {
                                            theme::palette().hover
                                        } else if visible {
                                            theme::palette().surface
                                        } else {
                                            Color32::TRANSPARENT
                                        };
                                        let p = ui.painter();
                                        p.rect_filled(rect, 6, fill);
                                        let tint = if active || visible || hover {
                                            theme::palette().ink
                                        } else {
                                            theme::palette().muted
                                        };
                                        icon.paint_at(
                                            ui,
                                            Rect::from_center_size(
                                                rect.left_center() + vec2(16.0, 0.0),
                                                vec2(16.0, 16.0),
                                            ),
                                        );
                                        let mut job = egui::text::LayoutJob::simple_singleline(
                                            name.clone(),
                                            egui::FontId::proportional(14.0),
                                            tint,
                                        );
                                        job.wrap = egui::text::TextWrapping::truncate_at_width(
                                            tab_width - if touch { 71. } else { 58. },
                                        );
                                        let text = ui.fonts_mut(|f| f.layout_job(job));
                                        p.galley(
                                            pos2(
                                                rect.left() + 31.0,
                                                rect.center().y - text.size().y * 0.5,
                                            ),
                                            text,
                                            tint,
                                        );
                                        if touch || hover || active || remove.has_focus() {
                                            if remove.hovered() {
                                                p.rect_filled(
                                                    close,
                                                    4,
                                                    theme::palette()
                                                        .control_outline
                                                        .gamma_multiply(0.6),
                                                );
                                            }
                                            theme::icon(ui, Icon::X, 14.0).tint(tint).paint_at(
                                                ui,
                                                Rect::from_center_size(
                                                    close.center(),
                                                    vec2(14., 14.),
                                                ),
                                            );
                                        }
                                        if response.has_focus() {
                                            p.rect_stroke(
                                                rect.shrink(1.0),
                                                5,
                                                Stroke::new(1.0, theme::palette().accent),
                                                StrokeKind::Inside,
                                            );
                                        }
                                    }
                                    if let Route::Page(page) | Route::Record { page, .. } =
                                        tab.route
                                    {
                                        crate::editor::block_drag::page_target(
                                            ui,
                                            &response,
                                            &self.workspace,
                                            page,
                                        );
                                    }
                                    menu::context(&response).show(|ui| {
                                        for (icon, title, action) in [
                                            (Icon::Columns2, "Open beside", Command::Beside(id)),
                                            (
                                                Icon::CopyPlus,
                                                "Duplicate tab",
                                                Command::Duplicate(id),
                                            ),
                                            (
                                                Icon::Maximize2,
                                                "Show only this tab",
                                                Command::Focus(id),
                                            ),
                                        ] {
                                            if menu::action(ui, icon, title).clicked() {
                                                cmd = Some(action);
                                                ui.close();
                                            }
                                        }
                                        ui.separator();
                                        if menu::action(ui, Icon::X, "Close tab").clicked() {
                                            cmd = Some(Command::Close(id));
                                            ui.close();
                                        }
                                        if menu::enabled_action(
                                            ui,
                                            tabs.items.len() > 1,
                                            Icon::Layers,
                                            "Close other tabs",
                                        )
                                        .clicked()
                                        {
                                            cmd = Some(Command::CloseOthers(id));
                                            ui.close();
                                        }
                                    });
                                    if !response.dragged() {
                                        response.on_hover_text(name);
                                    }
                                    remove.on_hover_text("Close tab");
                                }
                            });
                        });
                    strip = output.inner_rect;
                    if icon_button(
                        ui,
                        Icon::Plus,
                        &shortcuts::hint(ui.ctx(), Action::NewTab, "New tab"),
                    )
                    .clicked()
                    {
                        cmd = Some(Command::New);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(tools) = tools {
                            settings = tools.show(ui);
                        }
                        palette = icon_button(
                            ui,
                            Icon::Glyph("terminal"),
                            &shortcuts::hint(ui.ctx(), Action::Palette, "Command palette"),
                        )
                        .clicked();
                        let layout = chrome_button(ui, Icon::LayoutGrid)
                            .selected(tabs.layout != Arrangement::Single);
                        menu::trigger(layout)
                            .ui(ui, |ui| {
                                ui.set_width(230.0);
                                ui.spacing_mut().item_spacing.y = 3.0;
                                for layout in Arrangement::ALL {
                                    let glyph = layout_diagram(layout, tabs.layout == layout);
                                    let title = layout.name();
                                    if menu::option(
                                        ui,
                                        tabs.layout == layout,
                                        (glyph, RichText::new(title).size(14.0)),
                                        title,
                                    )
                                    .clicked()
                                    {
                                        cmd = Some(Command::Arrange(layout));
                                        ui.close();
                                    }
                                }
                            })
                            .0
                            .accessible_name("Tab layout")
                            .on_hover_text("Tab layout");
                        menu::trigger(chrome_button(ui, Icon::ChevronDown))
                            .ui(ui, |ui| {
                                ui.set_width(260.0);
                                egui::ScrollArea::vertical()
                                    .max_height(400.0)
                                    .show(ui, |ui| {
                                        for tab in &tabs.items {
                                            let (name, key, fallback) =
                                                tab_label(tab, &self.workspace);
                                            let icon = page_icons::image(
                                                ui,
                                                key,
                                                fallback,
                                                16.0,
                                                theme::palette().muted,
                                            );
                                            if menu::option(
                                                ui,
                                                tab.id == tabs.active,
                                                (icon, name.as_str()),
                                                &name,
                                            )
                                            .on_hover_text(&name)
                                            .clicked()
                                            {
                                                cmd = Some(Command::Select(tab.id));
                                                ui.close();
                                            }
                                        }
                                    });
                            })
                            .0
                            .accessible_name("All tabs")
                            .on_hover_text("All tabs");
                    });
                });
            });
        self.tabs.reveal = false;
        if let Some(id) = dragged
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
            && strip.contains(pointer)
            && !tab_rects.is_empty()
        {
            let insertion = tab_rects.partition_point(|r| r.center().x < pointer.x);
            let x = tab_rects
                .get(insertion)
                .map_or(tab_rects.last().unwrap().right(), Rect::left);
            ui.painter().vline(
                x,
                strip.y_range(),
                Stroke::new(2.0, theme::palette().accent),
            );
            if ui.input(|i| i.pointer.primary_released()) {
                cmd = Some(Command::Move(id, insertion));
            }
        }
        if let Some(tab) = settings {
            self.open_mobile_settings(ui.ctx(), tab);
        }
        if palette {
            self.open_palette(ui.ctx());
        }
        if let Some(cmd) = cmd {
            self.run_tab_command(ui.ctx(), cmd);
        }
    }

    pub(super) fn panes(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        // A narrow window temporarily presents the active pane. Resizing
        // must never rearrange, close or replace tabs in the saved session.
        let single = theme::phone(ui.ctx())
            || match self.tabs.layout {
                Arrangement::Single => true,
                Arrangement::Rows => area.height() < 400.,
                Arrangement::Columns => area.width() < 620.,
                _ => area.width() < 620. || area.height() < 400.,
            };
        let (rects, dividers) = if single {
            (vec![area], vec![])
        } else {
            geometry(self.tabs.layout, area, self.tabs.split, GUTTER)
        };
        let mut scene = area;
        // A single panorama spans every row and column. The record
        // inspector has its own artwork.
        if single
            && matches!(self.route(), Route::Record { .. })
            && let Some(width) = Self::inspector_width(ui)
        {
            let measured = ui.data(|data| data.get_temp::<f32>(egui::Id::unique("record-width")));
            scene.max.x -= measured
                .unwrap_or(width)
                .clamp(320., (area.width() - 320.).min(900.));
        }
        if single && self.route() == Route::Chats {
            self.draw_panes(ui, rects, dividers);
        } else {
            theme::background(ui, scene, theme::Region::Editor, |ui| {
                self.draw_panes(ui, rects, dividers);
            });
        }
    }

    fn draw_panes(&mut self, ui: &mut Ui, rects: Vec<Rect>, dividers: Vec<(usize, Rect)>) {
        let area = ui.available_rect_before_wrap();
        let single = rects.len() == 1;
        let pointer = ui.ctx().pointer_interact_pos();
        // Activate on press, before routing any keyboard input to a pane.
        if !single
            && ui.input(|i| {
                [
                    PointerButton::Primary,
                    PointerButton::Secondary,
                    PointerButton::Middle,
                ]
                .iter()
                .any(|&button| i.pointer.button_pressed(button))
            })
            && let Some(pos) = pointer
            && ui.rect_contains_pointer(area)
            && let Some(slot) = rects.iter().position(|r| r.contains(pos))
        {
            let id = self.tabs.panes[slot];
            if id != self.tabs.active {
                if ui.input(|i| i.pointer.primary_pressed()) {
                    self.tabs.active_on_press = Some(self.tabs.active);
                }
                self.tabs.activate(id);
                self.last_typing = None;
                ui.memory_mut(|m| {
                    if let Some(previous) = m.focused() {
                        m.surrender_focus(previous)
                    }
                });
            }
        }
        let mut assignment = None;
        let drag = egui::DragAndDrop::payload::<TabDrag>(ui.ctx());
        for (slot, &rect) in rects.iter().enumerate() {
            let id = if single {
                self.tabs.active
            } else {
                self.tabs.panes[slot]
            };
            let active = id == self.tabs.active;
            self.tabs.displaying = Some(id);
            let mut child = ui.new_child(
                UiBuilder::new()
                    .scope_id(egui::Id::unique(("document-tab", id)))
                    .layout(Layout::top_down(Align::Min))
                    .max_rect(rect),
            );
            child.shrink_clip_rect(rect);
            if self.route() == Route::Chats {
                theme::ai_surface(&mut child, |ui| {
                    theme::background(ui, rect, theme::Region::Ai, |ui| {
                        self.topbar(ui);
                        self.content(ui);
                    });
                });
            } else {
                self.topbar(&mut child);
                self.content(&mut child);
            }
            if let Some((page, destination)) = self.tabs.current_mut().databases.take_page_open() {
                self.queue_page_open(Route::Page(page), destination, None);
            }
            if rects.len() > 1 && active {
                ui.painter().hline(
                    rect.x_range(),
                    rect.top() + 1.0,
                    Stroke::new(2.0, theme::palette().accent),
                );
            }
            if !single
                && let Some(source) = &drag
                && pointer.is_some_and(|pos| rect.contains(pos))
            {
                let p = ui.painter();
                p.rect_filled(
                    rect.shrink(3.0),
                    6,
                    theme::palette().accent.linear_multiply(0.11),
                );
                p.rect_stroke(
                    rect.shrink(3.0),
                    6,
                    Stroke::new(2.0, theme::palette().accent),
                    StrokeKind::Inside,
                );
                if ui.input(|i| i.pointer.primary_released()) {
                    assignment = Some((source.0, slot));
                }
            }
        }
        self.tabs.displaying = None;
        if !ui.input(|i| i.pointer.primary_down()) {
            self.tabs.active_on_press = None;
        }
        if let Some((id, slot)) = assignment {
            self.tabs.assign(id, slot);
            ui.ctx().request_repaint();
        }
        for (axis, divider) in dividers {
            let horizontal = axis == 0;
            let res = ui
                .interact(
                    divider,
                    ui.make_persistent_id(("resize-panes", axis)),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(if horizontal {
                    CursorIcon::ResizeHorizontal
                } else {
                    CursorIcon::ResizeVertical
                });
            let color = if res.hovered() || res.dragged() {
                theme::palette().accent
            } else {
                theme::palette().line
            };
            ui.painter()
                .rect_filled(divider, 0, theme::palette().sidebar);
            if horizontal {
                ui.painter().vline(
                    divider.center().x,
                    divider.y_range(),
                    Stroke::new(1.0, color),
                );
            } else {
                ui.painter().hline(
                    divider.x_range(),
                    divider.center().y,
                    Stroke::new(1.0, color),
                );
            }
            if res.double_clicked() {
                self.tabs.split[axis] = 0.5;
                ui.ctx().request_repaint();
            } else if res.dragged()
                && let Some(pos) = res.interact_pointer_pos()
            {
                self.tabs.split[axis] =
                    ((pos[axis] - area.min[axis]) / area.size()[axis]).clamp(0.08, 0.92);
                ui.ctx().request_repaint();
            }
        }
    }

    pub(super) fn new_tab_page(&mut self, ui: &mut Ui) {
        let active = self.tabs.current().id == self.tabs.active;
        let width = (ui.available_width() - 32.0).clamp(110.0, 476.0);
        let margin = ((ui.available_width() - width) * 0.5).max(0.0);
        let touch = theme::touch(ui.ctx());
        let top = if touch {
            12.
        } else {
            (ui.available_height() * 0.1).clamp(4.0, 72.0)
        };
        let hidden = self.workspace.hidden_pages();
        let mut entries: Vec<_> = self
            .workspace
            .pages
            .values()
            .filter(|p| !hidden.contains(&p.id))
            .map(|p| Route::Page(p.id))
            .chain(
                self.workspace
                    .collections
                    .keys()
                    .filter(|id| !self.workspace.library.trashed_databases.contains(id))
                    .copied()
                    .map(Route::Collection),
            )
            .collect();
        entries.sort_by_cached_key(|route| {
            let name = label(*route, &self.workspace).0;
            let recent = matches!(route, Route::Page(id) if self.recent_page==Some(*id));
            (!recent, name.to_lowercase())
        });
        let mut selected = None;
        let mut create = None;
        ui.add_space(top);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(margin);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().item_spacing.y = 5.0;
                let tab = self.tabs.current_mut();
                if touch {
                    ui.spacing_mut().interact_size.y = 44.;
                }
                let field = ui
                    .add(
                        theme::search_field(&mut tab.query, "Find a page or database")
                            .desired_width(width)
                            .margin(egui::Margin::symmetric(10, 7)),
                    )
                    .accessible_name("Find a page or database");
                if active && tab.focus_query {
                    field.request_focus();
                    tab.focus_query = false;
                }
                let enter = active && field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let query = tab.query.trim().to_lowercase();
                entries.retain(|&route| {
                    label(route, &self.workspace)
                        .0
                        .to_lowercase()
                        .contains(&query)
                });
                ui.spacing_mut().item_spacing.y = 1.0;
                let mut area = egui::ScrollArea::vertical()
                    .id_salt("new-tab-pages")
                    .max_height((ui.available_height() - 9.0).max(35.0));
                if field.changed() {
                    area = area.vertical_scroll_offset(0.0);
                }
                area.show(ui, |ui| {
                    for (icon, text, action) in [
                        (Icon::Plus, "New page", Action::NewPage),
                        (mind_map::ICON, "New mind map", Action::NewMindMap),
                    ] {
                        if ui
                            .add(
                                Button::new((
                                    theme::icon(ui, icon, 16.0).tint(theme::palette().accent),
                                    RichText::new(text).color(theme::palette().accent),
                                    egui::Atom::grow(),
                                ))
                                .min_size(vec2(width - 10.0, if touch { 44. } else { 31. }))
                                .frame_when_inactive(false),
                            )
                            .clicked()
                        {
                            create = Some(action);
                        }
                    }
                    if entries.is_empty() {
                        ui.weak("No matching pages");
                    }
                    for (i, &route) in entries.iter().enumerate() {
                        let (title, key, fallback) = label(route, &self.workspace);
                        let first = !query.is_empty() && i == 0;
                        let icon = page_icons::image(ui, key, fallback, 16.0, active_color(first));
                        let row = dialog::image_row(ui, icon, &title, first);
                        if let Some(destination) = menu::page_shortcut(&row) {
                            self.queue_page_open(route, destination, None);
                        } else if row.clicked() || (enter && i == 0) {
                            selected = Some(route);
                        }
                    }
                });
                theme::shade_rect(ui, ui.min_rect());
            });
        });
        if let Some(route) = selected {
            self.navigate(route);
        }
        if let Some(action) = create {
            if action == Action::NewMindMap {
                self.add_mind_map(None);
            } else {
                self.add_page(None);
            }
        }
    }
}

// The same partition math powers the layout picker and the actual panes.
fn geometry(
    layout: Arrangement,
    area: Rect,
    split: [f32; 2],
    gutter: f32,
) -> (Vec<Rect>, Vec<(usize, Rect)>) {
    use Arrangement::*;
    let x_min = (area.width() * 0.5).min(if gutter > 3.0 { 246.0 } else { 0.0 });
    let y_min = (area.height() * 0.5).min(if gutter > 3.0 { 162.0 } else { 0.0 });
    let x = area.left() + (area.width() * split[0]).clamp(x_min, area.width() - x_min);
    let y = area.top() + (area.height() * split[1]).clamp(y_min, area.height() - y_min);
    let gap = gutter / 2.0;
    let (l, t, r, b) = (area.left(), area.top(), area.right(), area.bottom());
    let rect = |x0, y0, x1, y1| Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
    let left = rect(l, t, x - gap, b);
    let right = rect(x + gap, t, r, b);
    let tl = rect(l, t, x - gap, y - gap);
    let tr = rect(x + gap, t, r, y - gap);
    let bl = rect(l, y + gap, x - gap, b);
    let br = rect(x + gap, y + gap, r, b);
    let vertical = (0, rect(x - gap, t, x + gap, b));
    let horizontal = (1, rect(l, y - gap, r, y + gap));
    match layout {
        Single => (vec![area], vec![]),
        Columns => (vec![left, right], vec![vertical]),
        Rows => (
            vec![rect(l, t, r, y - gap), rect(l, y + gap, r, b)],
            vec![horizontal],
        ),
        Left => (
            vec![left, tr, br],
            vec![vertical, (1, rect(x + gap, y - gap, r, y + gap))],
        ),
        Right => (
            vec![tl, right, bl],
            vec![vertical, (1, rect(l, y - gap, x - gap, y + gap))],
        ),
        Grid => (vec![tl, tr, bl, br], vec![horizontal, vertical]),
    }
}

fn layout_diagram(layout: Arrangement, active: bool) -> egui::Atom<'static> {
    egui::Atom::paint(vec2(27.0, 19.0), move |ui, args| {
        for rect in geometry(layout, args.rect, [0.5; 2], 2.0).0 {
            ui.painter()
                .rect_filled(rect, 1.5, active_color(active).linear_multiply(0.25));
            ui.painter().rect_stroke(
                rect,
                1.5,
                Stroke::new(1.0, active_color(active)),
                StrokeKind::Inside,
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, RawInput};

    #[test]
    fn collapsed_sidebar_button_and_tab_share_the_bar_center() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("bar.sqlite3"), None, false)?;
        app.sidebar_visible = Some(false);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let center = BAR / 2.0;
        let render = |app: &mut Notebook, pointer| {
            let output = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(880., 600.))),
                    events: vec![Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ui| app.tab_bar(ui),
            );
            let rect = |fill| {
                output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(r) if r.fill == fill => Some(r.rect),
                    _ => None,
                })
            };
            let bounds = (
                rect(theme::palette().nav_selection).unwrap(),
                rect(theme::palette().hover),
            );
            output.drop_without_applying_deltas();
            bounds
        };
        let (idle, _) = render(&mut app, pos2(400., 200.));
        let (active, hover) = render(&mut app, pos2(20., center));
        let toggle = hover.unwrap();
        assert_eq!(idle, active);
        assert!((active.center().y - center).abs() <= 0.5);
        assert!((toggle.center().y - active.center().y).abs() <= 0.5);
        Ok(())
    }

    #[test]
    fn linked_page_opens_in_next_pane_and_reveals_its_block() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("split.sqlite3"), None, false)?;
        let first = app.tabs.active;
        let linked = app.workspace.add_page("Linked", None);
        let block = app.workspace.pages[&linked].blocks[0].id;
        app.follow_block(block, Some(menu::PageOpen::Beside));
        assert_eq!(app.tabs.active, first);
        app.apply_page_open();
        assert_eq!(app.tabs.layout, Arrangement::Columns);
        assert_eq!(app.tabs.panes, [first, app.tabs.active]);
        assert_ne!(first, app.tabs.active);
        assert_eq!(app.route(), Route::Page(linked));
        assert_eq!(
            app.tabs.current().editor.selection().unwrap().focus.block,
            block
        );
        let second = app.tabs.active;
        let third = app.workspace.add_page("Third", None);
        app.queue_page_open(Route::Page(third), menu::PageOpen::Beside, None);
        app.apply_page_open();
        assert_eq!(app.tabs.panes, [app.tabs.active, second]);
        assert_eq!(app.route(), Route::Page(third));
        assert_eq!(app.tabs.items.len(), 3);
        Ok(())
    }

    #[test]
    fn cycling_between_two_editors_of_one_page_restores_the_caret_and_types_once() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("keyboard.sqlite3"), None, false)?;
        let page = app.recent_page.unwrap();
        let block = app.workspace.pages[&page].blocks[0].id;
        app.open_beside(Route::Page(page));
        let first = app.tabs.active;
        app.tabs.current_mut().editor.focus_block(block);

        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let frame = |app: &mut Notebook, events| {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100., 620.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if let Some(action) = app.take_shortcut(ui.ctx(), false) {
                        app.execute(ui.ctx(), action, None);
                    }
                    app.tab_bar(ui);
                    app.panes(ui);
                },
            )
            .drop_without_applying_deltas();
        };
        let cycle = |reverse| Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers {
                ctrl: true,
                command: true,
                shift: reverse,
                ..Default::default()
            },
        };
        frame(&mut app, vec![]);
        frame(&mut app, vec![Event::Text("abc".into())]);
        frame(&mut app, vec![cycle(false)]);
        assert_ne!(app.tabs.active, first);
        frame(&mut app, vec![cycle(true)]);
        assert_eq!(app.tabs.active, first);
        frame(&mut app, vec![Event::Text("d".into())]);
        assert_eq!(app.workspace.pages[&page].blocks[0].text.plain(), "abcd");
        Ok(())
    }
}
