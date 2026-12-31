//! Compact navigation is presentation state. The underlying tab, history,
//! split arrangement, and desktop sidebar preference all survive rotation.
#[cfg(any(target_os = "android", test))]
pub(super) mod keyboard;
#[cfg(test)]
mod tests;

use super::*;
use egui::{Align2, Color32, Frame, Modal, Rect, Sense, Vec2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Sheet {
    Pages,
    New,
    Tabs,
}

/// Keep global controls out of the individual tab panes. A phone has one pane
/// and no tab strip, so it places them in the page header instead.
#[derive(Clone, Copy)]
pub(super) struct WorkspaceTools {
    status: Option<(&'static str, Color32, Option<usize>)>,
    compact: bool,
}

impl WorkspaceTools {
    const WIDE: f32 = 124.;
    const TARGET: f32 = 44.;

    pub(super) fn width(self) -> f32 {
        Self::TARGET
            + 3.
            + if self.status.is_none() {
                0.
            } else if self.compact {
                Self::TARGET + 3.
            } else {
                Self::WIDE + 3.
            }
    }

    pub(super) fn show(self, ui: &mut Ui) -> Option<SettingsTab> {
        let settings = ui
            .add(
                Button::image(theme::icon(ui, Icon::Settings, 19.).tint(theme::palette().nav_text))
                    .min_size(Vec2::splat(Self::TARGET))
                    .frame_when_inactive(false),
            )
            .accessible_name("Settings")
            .on_hover_text("Settings");
        let mut tab = settings.clicked().then_some(SettingsTab::Workspace);
        if let Some((label, tint, devices)) = self.status {
            let (short, icon) = match label {
                "Up to date" => (label, "circle-check"),
                "Syncing…" => (label, "refresh-cw"),
                "Changes pending" => ("Pending", "clock"),
                "Waiting for devices" => ("Waiting", "radio"),
                "Reconnecting…" => ("Reconnecting", "wifi-off"),
                "Sync paused" => ("Paused", "circle-pause"),
                "Review changes" => ("Review", "triangle-alert"),
                _ => ("Pairing", "link"),
            };
            let width = if self.compact {
                Self::TARGET
            } else {
                Self::WIDE
            };
            let (rect, response) =
                ui.allocate_exact_size(vec2(width, Self::TARGET), Sense::click());
            let help = lan::description(label, devices);
            let response = response
                .accessible_name(&help)
                .on_hover_text(help)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
                ui.painter()
                    .rect_filled(rect.shrink(2.), 7, theme::palette().control);
            }
            let center = if self.compact {
                rect.center()
            } else {
                rect.left_center() + vec2(15., 0.)
            };
            theme::icon(ui, Icon::Glyph(icon), 18.)
                .tint(tint)
                .paint_at(ui, Rect::from_center_size(center, Vec2::splat(18.)));
            if !self.compact {
                let point = center + vec2(16., 0.);
                ui.painter().text(
                    point - vec2(0., 8.),
                    Align2::LEFT_CENTER,
                    short,
                    egui::FontId::proportional(13.),
                    theme::palette().ink,
                );
                let count = match devices {
                    Some(1) => "1 device".into(),
                    Some(n) => format!("{n} devices"),
                    None => "LAN sync".into(),
                };
                ui.painter().text(
                    point + vec2(0., 8.),
                    Align2::LEFT_CENTER,
                    count,
                    egui::FontId::proportional(12.),
                    theme::palette().muted,
                );
            }
            if response.clicked() {
                tab = Some(SettingsTab::Sync);
            }
        }
        tab
    }
}

impl Notebook {
    pub(super) fn workspace_tools(&self, available: f32) -> WorkspaceTools {
        let status = self
            .lan
            .show_in_sidebar()
            .then(|| self.lan.summary(&self.saved, self.dirty.is_some(), true));
        WorkspaceTools {
            status,
            compact: available < WorkspaceTools::WIDE + WorkspaceTools::TARGET + 6.,
        }
    }

    pub(super) fn open_mobile_settings(&mut self, ctx: &egui::Context, tab: SettingsTab) {
        egui::Popup::close_all(ctx);
        ctx.memory_mut(|m| m.stop_text_input());
        self.mobile_sheet = None;
        self.show_settings(tab);
    }

    pub(super) fn workbench(&mut self, ui: &mut Ui) {
        if theme::android(ui.ctx()) && self.mobile_sheet == Some(Sheet::Pages) {
            let frame = theme::sidebar_frame();
            egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                theme::background(
                    ui,
                    ui.max_rect() + frame.inner_margin,
                    theme::Region::Sidebar,
                    |ui| self.sidebar_body(ui),
                );
            });
            self.close_sheet_on_action(ui.ctx(), false);
            return;
        }
        let android = theme::android(ui.ctx());
        // The keyboard already occupies the lower part of the workbench.
        let keyboard =
            android && ui.ctx().viewport_rect().bottom() - ui.ctx().content_rect().bottom() > 100.;
        if theme::phone(ui.ctx()) {
            if !keyboard {
                self.mobile_bar(ui);
            }
        } else {
            self.mobile_sheet = None;
            if self.sidebar_shown(ui.ctx()) {
                self.sidebar(ui);
            }
            self.tab_bar(ui);
        }
        self.ai_dock(ui);
        self.show_reminders(ui);
        // The scene covers the workbench, including while its artwork
        // loads. A record can leave a gap beside its separate inspector.
        let frame = if matches!(self.route(), Route::Record { .. }) {
            Frame::new().fill(theme::palette().paper)
        } else {
            Frame::NONE
        };
        egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| self.panes(ui));
        match self.mobile_sheet {
            Some(Sheet::Pages) if android => {}
            Some(Sheet::Tabs) if android => self.android_tabs(ui, true),
            Some(sheet) => self.show_sheet(ui.ctx(), sheet),
            None if android && !keyboard => self.android_tabs(ui, false),
            None => {}
        }
    }

    fn mobile_bar(&mut self, ui: &mut Ui) {
        let height = theme::navigation_height(ui.ctx());
        egui::Panel::bottom("mobile-navigation")
            .resizable(false)
            .exact_size(height)
            .frame(Frame::new().fill(theme::palette().sidebar))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    let android = theme::android(ui.ctx());
                    let cell = vec2(
                        ui.available_width() / if android { 3. } else { 5. },
                        ui.available_height(),
                    );
                    let mut open = None;
                    if nav_item(ui, cell, Icon::PanelLeft, "Pages", false) {
                        open = Some(Sheet::Pages);
                    }
                    if !android && nav_item(ui, cell, Icon::Search, "Search", false) {
                        self.execute(ui.ctx(), Action::Search, None);
                    }
                    if nav_item(ui, cell, Icon::Plus, "New", true) {
                        open = Some(Sheet::New);
                    }
                    if android && nav_item(ui, cell, Icon::Search, "Search", false) {
                        self.execute(ui.ctx(), Action::Search, None);
                    }
                    if !android && nav_item(ui, cell, Icon::Layers, "Tabs", false) {
                        open = Some(Sheet::Tabs);
                    }
                    if !android && nav_item(ui, cell, Icon::Glyph("command"), "Actions", false) {
                        self.open_palette(ui.ctx());
                    }
                    if let Some(sheet) = open {
                        egui::Popup::close_all(ui.ctx());
                        self.mobile_sheet = Some(sheet);
                        ui.ctx().request_repaint();
                    }
                });
            });
    }

    /// A phone has no tab strip. Reserve a single row for the current
    /// title, history and workspace actions even with sync and AI enabled.
    pub(super) fn phone_header(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 0.;
        // The toolbar lays out from the right. Reserve the outermost slot
        // before Settings, then build its menu once we know if the title fits.
        let overflow = (theme::android(ui.ctx())
            && matches!(
                self.route(),
                Route::Page(_) | Route::Record { .. } | Route::Collection(_)
            ))
        .then(|| ui.allocate_space(Vec2::splat(WorkspaceTools::TARGET)).1);
        let tools = self.workspace_tools(2. * WorkspaceTools::TARGET);
        if let Some(tab) = tools.show(ui) {
            self.open_mobile_settings(ui.ctx(), tab);
        }
        self.reminder_button(ui);
        if let Some(doc) = &self.documents {
            ui.spinner().on_hover_text(doc.title());
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if let Route::Record { collection, .. } = self.route() {
                let title = database_title(&self.workspace.collections[&collection]);
                let (icon, label) = if theme::android(ui.ctx()) {
                    (Icon::Table, format!("Open database {title}"))
                } else {
                    (Icon::ArrowLeft, format!("Back to {title}"))
                };
                if icon_button(ui, icon, &label).clicked() {
                    self.close_record(collection);
                }
            } else {
                self.navigation_buttons(ui);
            }
            let route = self.route();
            let (title, key, fallback) = tab_ui::label(route, &self.workspace);
            let options = match route {
                Route::Page(_) => "Page options",
                Route::Record { .. } => "Record options",
                Route::Collection(_) => "Database options",
                _ => {
                    ui.add_space(10.);
                    ui.add(egui::Label::new(RichText::new(title).font(bold(15.))).truncate());
                    return;
                }
            };
            let locked = matches!(route, Route::Page(id) | Route::Record { page: id, .. }
                if self.workspace.pages.get(&id).is_some_and(|page| page.locked));
            if locked {
                ui.add_space(7.);
                ui.add(theme::icon(ui, Icon::Glyph("lock"), 14.).tint(theme::palette().muted));
            }
            const CHEVRON: f32 = 15.;
            const GAP: f32 = 6.;
            ui.spacing_mut().button_padding = vec2(8., 2.);
            let width = ui.available_width();
            let reserved = if overflow.is_some() {
                ui.add_space(8.);
                if let Some(key) = key {
                    ui.add(page_icons::image(
                        ui,
                        Some(key),
                        fallback,
                        20.,
                        theme::palette().nav_text,
                    ));
                    ui.add_space(GAP);
                }
                width - ui.available_width() + GAP
            } else {
                ui.spacing().button_padding.x * 2. + CHEVRON + GAP * 2.
            };
            let mut job = egui::text::LayoutJob::simple(
                title.clone(),
                bold(15.5),
                theme::palette().ink,
                (width - reserved).floor().max(1.),
            );
            job.wrap.max_rows = 2;
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            let elided = galley.elided;
            let actions = |ui: &mut Ui| {
                menu::bounded(ui, |ui| {
                    if elided {
                        ui.add(egui::Label::new(RichText::new(&title).font(bold(15.))).wrap());
                        ui.separator();
                    }
                    self.phone_page_actions(ui, route);
                });
            };
            if let Some(rect) = overflow {
                ui.add(egui::Label::new(galley).selectable(false))
                    .accessible_name(&title);
                let mut more = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("android-page-options")
                        .max_rect(rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                menu::trigger(chrome_button(&more, Icon::Ellipsis))
                    .ui(&mut more, actions)
                    .0
                    .accessible_name(options)
                    .on_hover_text(options);
            } else {
                let trigger = Button::new((
                    galley,
                    theme::icon(ui, Icon::ChevronDown, CHEVRON).tint(theme::palette().muted),
                    egui::Atom::grow(),
                ))
                .gap(GAP)
                .min_size(vec2(width, 44.))
                .frame_when_inactive(false);
                menu::trigger(trigger)
                    .ui(ui, actions)
                    .0
                    .accessible_name(format!("{title} · {options}"))
                    .on_hover_text(options);
            }
        });
    }

    fn phone_page_actions(&mut self, ui: &mut Ui, route: Route) {
        if !theme::android(ui.ctx())
            && self.forward_in_title_menu()
            && menu::action(ui, Icon::ArrowRight, "Forward").clicked()
        {
            self.back_or_forward(true);
            ui.close();
            return;
        }
        let parent = match route {
            Route::Page(id) => self.workspace.parent(id),
            Route::Collection(id) => self.workspace.collections[&id].parent,
            _ => None,
        };
        if let Some(parent) = parent.filter(|&id| !self.workspace.is_hidden(id)) {
            let name = self.workspace.item_name(parent);
            if menu::action(ui, Icon::Folder, &format!("Go to {name}")).clicked() {
                self.navigate(Route::Page(parent));
                ui.close();
                return;
            }
        }
        if self.has_chat_panel_button()
            && menu::action(ui, Icon::Glyph("sparkles"), "Ask AI").clicked()
        {
            self.open_ai(ui.ctx());
            ui.close();
            return;
        }
        match route {
            Route::Page(id) => self.page_menu(ui, id, None),
            Route::Record { collection, page } => self.page_menu(ui, page, Some(collection)),
            Route::Collection(id) => self.collection_options(ui, id),
            _ => {}
        }
    }

    fn android_tabs(&mut self, ui: &Ui, open: bool) {
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        let short = screen.height() < 460.;
        let margin = if short { 10. } else { 16. };
        let side = if short { 46. } else { 52. };
        let gap = if short { 10. } else { 16. };
        let corner = screen.right_bottom() - vec2(margin, theme::navigation_height(ctx) + margin);
        let fab = Rect::from_min_size(corner - Vec2::splat(side), Vec2::splat(side));
        let id = egui::Id::unique("android-tabs");
        let progress = ctx.animate_bool_with_time_and_easing(
            id.with("slide"),
            open,
            ui.style().animation_time.min(0.18),
            egui::emath::easing::quadratic_out,
        );
        let count = self.tabs.items.len();
        if !open {
            egui::Area::new(id.with("button"))
                .fixed_pos(fab.min)
                .default_size(fab.size())
                .movable(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    ui.set_min_size(fab.size());
                    if tabs_button(ui, fab, count, false) {
                        egui::Popup::close_all(ctx);
                        ctx.memory_mut(|m| m.stop_text_input());
                        self.mobile_sheet = Some(Sheet::Tabs);
                        self.tabs.reveal = true;
                        ctx.request_repaint();
                    }
                });
            return;
        }
        // The list can scroll independently. Keep both footer buttons within thumb reach.
        let height = (count as f32 * (PILL + PILL_GAP) - PILL_GAP)
            .min(screen.height() * 0.59)
            .min(fab.top() - gap - screen.top() - margin)
            .max(PILL);
        let width = (screen.width() - 2. * margin).min(244.);
        let bounds = Rect::from_min_max(corner - vec2(width, height + gap + side), corner);
        let panel = Rect::from_min_size(bounds.min, vec2(width, height));
        let response = Modal::new(id)
            .area(
                Modal::default_area(id)
                    .anchor(Align2::RIGHT_BOTTOM, corner - screen.max)
                    .default_size(bounds.size())
                    .fade_in(false),
            )
            .frame(Frame::NONE)
            .backdrop_color(Color32::from_black_alpha((110. * progress) as u8))
            .show(ctx, |ui| {
                ui.set_min_size(bounds.size());
                // Clip the moving rows at the footer, including their hit targets.
                let mut list = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(panel.translate(vec2(0., height * (1. - progress)))),
                );
                list.shrink_clip_rect(panel);
                let mut command = self.tab_pills(&mut list, height);
                let palette = theme::palette();
                let new_size = vec2(120., PILL);
                let new_tab = Rect::from_center_size(
                    fab.left_center() - vec2(12. + new_size.x * 0.5, 0.),
                    new_size,
                );
                let new = Button::new((
                    theme::icon(ui, Icon::Plus, 21.).tint(palette.nav_text),
                    RichText::new("New tab").size(15.).color(palette.ink),
                ))
                .gap(9.)
                .min_size(new_tab.size())
                .corner_radius(24)
                .fill(palette.surface)
                .stroke(egui::Stroke::new(1., palette.line));
                if ui.place(new_tab, new).accessible_name("New tab").clicked() {
                    command = Some(tab_ui::Command::New);
                }
                let outside = Rect::from_min_max(
                    panel.left_bottom(),
                    egui::pos2(new_tab.left(), bounds.bottom()),
                );
                if tabs_button(ui, fab, count, true)
                    || ui
                        .interact(outside, id.with("dismiss"), Sense::click())
                        .clicked()
                {
                    self.mobile_sheet = None;
                }
                self.apply_tab_choice(ctx, command);
            });
        self.close_sheet_on_action(ctx, response.should_close());
    }

    fn tab_pills(&mut self, ui: &mut Ui, height: f32) -> Option<tab_ui::Command> {
        let mut command = None;
        let palette = theme::palette();
        ui.spacing_mut().item_spacing.y = PILL_GAP;
        egui::ScrollArea::vertical()
            .id_salt("android-tab-pills")
            .max_height(height)
            .auto_shrink([false, true])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                // Show the active tab nearest the button without reordering the workspace.
                let tabs = &self.tabs.items;
                let active = self.tabs.active;
                let accents = [
                    palette.success,
                    palette.warning,
                    palette.accent.lerp_to_gamma(palette.danger, 0.40),
                    palette.danger,
                ];
                for (index, tab) in tabs
                    .iter()
                    .filter(|tab| tab.id != active)
                    .chain(tabs.iter().filter(|tab| tab.id == active))
                    .enumerate()
                {
                    let selected = tab.id == active;
                    let (name, key, fallback) = tab_ui::tab_label(tab, &self.workspace);
                    let tint = if selected {
                        palette.accent
                    } else {
                        accents[index % accents.len()]
                    };
                    let icon = page_icons::image(ui, key, fallback, 21., tint);
                    ui.push_id(tab.id, |ui| {
                        let (pill, _) = ui
                            .allocate_exact_size(vec2(ui.available_width(), PILL), Sense::hover());
                        let (body, close) = pill.split_left_right_at_x(pill.right() - 44.);
                        let (fill, line) = if selected {
                            (palette.tint, palette.accent)
                        } else {
                            (palette.surface, palette.line)
                        };
                        ui.painter().rect(
                            pill,
                            24,
                            fill,
                            egui::Stroke::new(1., line),
                            egui::StrokeKind::Inside,
                        );
                        let title = Button::new((
                            icon,
                            RichText::new(&name).font(bold(15.)).color(palette.ink),
                            egui::Atom::grow(),
                        ))
                        .min_size(body.size())
                        .gap(8.)
                        .corner_radius(23)
                        .frame_when_inactive(false)
                        .truncate();
                        ui.spacing_mut().button_padding.x = 12.;
                        let row = ui
                            .place(body, title)
                            .accessible_name(format!("Switch to {name}"));
                        if row.clicked() {
                            command = Some(tab_ui::Command::Select(tab.id));
                        }
                        if selected && self.tabs.reveal {
                            row.scroll_to_me(Some(Align::BOTTOM));
                        }
                        ui.spacing_mut().button_padding.x = 0.;
                        let close_button =
                            Button::image(theme::icon(ui, Icon::X, 17.).tint(palette.nav_text))
                                .min_size(close.size())
                                .corner_radius(22)
                                .frame_when_inactive(false);
                        if ui
                            .place(close, close_button)
                            .accessible_name(format!("Close {name}"))
                            .clicked()
                        {
                            command = Some(tab_ui::Command::Close(tab.id));
                        }
                    });
                }
            });
        self.tabs.reveal = false;
        command
    }

    fn show_sheet(&mut self, ctx: &egui::Context, sheet: Sheet) {
        let screen = ctx.content_rect().size();
        let key = egui::Id::unique(("mobile-sheet", sheet));
        let drawer = sheet == Sheet::Pages;
        let (anchor, offset, frame) = if drawer {
            (Align2::LEFT_TOP, Vec2::ZERO, theme::sidebar_frame())
        } else {
            (
                Align2::CENTER_BOTTOM,
                vec2(0., -6.),
                dialog::frame().inner_margin(12),
            )
        };
        let response = Modal::new(key)
            .area(Modal::default_area(key).anchor(anchor, offset))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(152))
            .show(ctx, |ui| {
                let space = screen - frame.total_margin().sum();
                if drawer {
                    let max = if screen.y < 460. && screen.x >= 566. {
                        640.
                    } else {
                        336.
                    };
                    ui.set_width((space.x - 26.).clamp(160., max));
                    ui.set_height(space.y.max(1.));
                    theme::background(
                        ui,
                        ui.max_rect() + frame.inner_margin,
                        theme::Region::Sidebar,
                        |ui| self.sidebar_body(ui),
                    );
                    return;
                }
                ui.set_width((space.x - 12.).clamp(160., 464.));
                ui.spacing_mut().item_spacing = vec2(4., 4.);
                let label = if sheet == Sheet::Tabs { "Tabs" } else { "New" };
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 44.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(7.);
                        ui.label(RichText::new(label).font(bold(18.)));
                        if sheet == Sheet::Tabs {
                            ui.weak(self.tabs.items.len().to_string());
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::X, "Close").clicked() {
                                self.mobile_sheet = None;
                            }
                        });
                    },
                );
                ui.separator();
                let cap = (space.y - 80.).max(44.);
                if sheet == Sheet::New {
                    egui::ScrollArea::vertical()
                        .max_height(cap)
                        .auto_shrink([false, true])
                        .show(ui, |ui| self.creation_choices(ui));
                } else {
                    self.tab_choices(ui, cap);
                }
            });
        // A selection can also launch another dialog without changing routes
        // (for example Settings, Templates, or a search from the drawer).
        self.close_sheet_on_action(ctx, response.should_close());
    }

    fn close_sheet_on_action(&mut self, ctx: &egui::Context, close: bool) {
        if close
            || self.pending_open.is_some()
            || self.search.is_some()
            || self.organizer_open()
            || self.graph_open
            || self.workspace_dialog.is_some()
            || self.library_dialog.is_some()
            || self.move_page.is_some()
            || self.page_history.is_some()
            || self.record_layout.is_some()
            || self.automation_manager.is_some()
        {
            self.mobile_sheet = None;
        }
        if self.mobile_sheet.is_none() {
            ctx.request_repaint();
        }
    }

    fn creation_choices(&mut self, ui: &mut Ui) {
        for (action, label) in [
            (Action::NewPage, "New page"),
            (Action::Subpage, "Add subpage"),
            (Action::NewMindMap, "New mind map"),
            (Action::NewDatabase, "New database"),
            (Action::Templates, "From template…"),
            (Action::Capture, "Quick capture"),
        ] {
            if self.available(action) && sheet_row(ui, action.icon(), label) {
                self.mobile_sheet = None;
                self.execute(ui.ctx(), action, None);
                return;
            }
        }
    }

    fn tab_choices(&mut self, ui: &mut Ui, cap: f32) {
        use tab_ui::Command;
        let mut cmd = None;
        egui::ScrollArea::vertical()
            .id_salt("mobile-tabs")
            .max_height(
                (cap - 52.)
                    .min(ui.ctx().content_rect().height() * 0.59)
                    .max(44.),
            )
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for tab in &self.tabs.items {
                    let id = tab.id;
                    let active = id == self.tabs.active;
                    let (name, key, fallback) = tab_ui::tab_label(tab, &self.workspace);
                    ui.push_id(id, |ui| {
                        ui.horizontal(|ui| {
                            let icon = page_icons::image(
                                ui,
                                key,
                                fallback,
                                19.,
                                if active {
                                    theme::palette().accent
                                } else {
                                    theme::palette().muted
                                },
                            );
                            let row = ui
                                .add(
                                    Button::new((
                                        icon,
                                        RichText::new(&name).size(15.),
                                        egui::Atom::grow(),
                                    ))
                                    .min_size(vec2((ui.available_width() - 48.).max(1.), 46.))
                                    .gap(10.)
                                    .selected(active)
                                    .frame_when_inactive(active)
                                    .truncate(),
                                )
                                .accessible_name(&name);
                            if row.clicked() {
                                cmd = Some(Command::Select(id));
                            }
                            if active && self.tabs.reveal {
                                row.scroll_to_me(Some(Align::Center));
                            }
                            if icon_button(ui, Icon::X, &format!("Close {name}")).clicked() {
                                cmd = Some(Command::Close(id));
                            }
                        });
                    });
                }
            });
        self.tabs.reveal = false;
        if sheet_row(ui, Icon::Plus, "New tab") {
            cmd = Some(Command::New);
        }
        self.apply_tab_choice(ui.ctx(), cmd);
    }

    fn apply_tab_choice(&mut self, ctx: &egui::Context, cmd: Option<tab_ui::Command>) {
        if let Some(cmd) = cmd {
            if !matches!(cmd, tab_ui::Command::Close(_)) || self.tabs.items.len() == 1 {
                self.mobile_sheet = None;
            }
            self.run_tab_command(ctx, cmd);
        }
    }
}

const PILL: f32 = 44.;
const PILL_GAP: f32 = 8.;

fn tabs_button(ui: &mut Ui, rect: Rect, count: usize, open: bool) -> bool {
    let palette = theme::palette();
    let icon = if open {
        Icon::ChevronDown
    } else {
        Icon::Layers
    };
    let shadow = egui::Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: Color32::from_black_alpha(65),
    };
    ui.painter()
        .add(shadow.as_shape(rect, egui::CornerRadius::same(28)));
    let button =
        Button::image(theme::icon(ui, icon, if open { 28. } else { 23. }).tint(palette.on_primary))
            .min_size(rect.size())
            .corner_radius(28)
            .fill(palette.primary)
            .stroke(egui::Stroke::NONE);
    let response = ui
        .place(rect, button)
        .accessible_name(if open { "Close tabs" } else { "Tabs" });
    let badge = rect.right_top() + vec2(-6., 6.);
    let text = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    let width = if count > 99 {
        30.
    } else if count > 9 {
        24.
    } else {
        20.
    };
    ui.painter().rect_filled(
        Rect::from_center_size(badge, vec2(width, 20.)),
        10,
        palette.accent,
    );
    ui.painter()
        .text(badge, Align2::CENTER_CENTER, text, bold(12.), palette.paper);
    response.clicked()
}

fn sheet_row(ui: &mut Ui, icon: Icon, label: &str) -> bool {
    let icon = theme::icon(ui, icon, 19.).tint(theme::palette().accent);
    ui.add(
        Button::new((icon, RichText::new(label).size(15.), egui::Atom::grow()))
            .min_size(vec2(ui.available_width(), 46.))
            .gap(10.)
            .frame_when_inactive(false)
            .truncate(),
    )
    .accessible_name(label)
    .clicked()
}

fn nav_item(ui: &mut Ui, size: Vec2, icon: Icon, label: &str, primary: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response
        .accessible_name(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    let active = response.is_pointer_button_down_on() || response.has_focus();
    let color = if active || primary {
        theme::palette().accent
    } else {
        theme::palette().nav_text
    };
    let short = size.y < 50.;
    let center = rect.center() - vec2(0., if short { 0. } else { 8. });
    if response.hovered() || active {
        painter.rect_filled(rect.shrink(3.), 8, theme::palette().control);
    }
    if primary {
        painter.rect_filled(
            Rect::from_center_size(center, vec2(42., 28.)),
            10,
            theme::palette().primary,
        );
    }
    theme::icon(ui, icon, 20.)
        .tint(if primary {
            theme::palette().on_primary
        } else {
            color
        })
        .paint_at(ui, Rect::from_center_size(center, Vec2::splat(20.)));
    if !short {
        painter.text(
            rect.center() + vec2(0., 15.),
            Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(12.),
            color,
        );
    }
    response.clicked()
}
