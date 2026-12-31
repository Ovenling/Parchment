//! Device settings. Compact windows use a section list and a
//! full-screen detail page. Wide windows keep both panes visible.
use super::*;
use egui::{Frame, Rect, UiBuilder, vec2};

#[cfg(any(target_os = "linux", windows))]
mod desktop;
#[cfg(any(target_os = "linux", windows))]
pub(super) use desktop::DesktopSettings;
mod about;
mod directory;
pub(super) mod licenses;
pub(super) use directory::Directory;

const SECTION_COUNT: usize = if cfg!(any(target_os = "linux", windows)) {
    10
} else {
    9
};
const SECTIONS: [(SettingsTab, Icon, &str); SECTION_COUNT] = [
    (SettingsTab::Workspace, Icon::Folder, "Workspace"),
    (SettingsTab::Security, Icon::Glyph("shield"), "Security"),
    (SettingsTab::Sync, Icon::Glyph("network"), "LAN sync"),
    (
        SettingsTab::Appearance,
        #[cfg(any(target_os = "linux", windows))]
        Icon::Glyph("sliders-horizontal"),
        #[cfg(not(any(target_os = "linux", windows)))]
        Icon::Glyph("palette"),
        "Appearance",
    ),
    #[cfg(any(target_os = "linux", windows))]
    (SettingsTab::Theme, Icon::Glyph("palette"), "Theme"),
    (
        SettingsTab::Notifications,
        Icon::Glyph("bell"),
        "Notifications",
    ),
    (SettingsTab::Ai, Icon::Glyph("sparkles"), "AI"),
    (SettingsTab::Shortcuts, Icon::Glyph("keyboard"), "Shortcuts"),
    (SettingsTab::Licenses, Icon::Glyph("scale"), "OSS licenses"),
    (SettingsTab::About, Icon::Glyph("info"), "About"),
];

fn pane(ui: &mut Ui, rect: Rect, salt: &'static str) -> Ui {
    let builder = UiBuilder::new().id_salt(salt);
    #[cfg(any(target_os = "linux", windows))]
    let builder =
        builder.ui_stack_info(egui::UiStackInfo::default().with_tag(dialog::SETTINGS_PANE));
    let mut child = ui.new_child(builder.max_rect(rect).layout(Layout::top_down(Align::Min)));
    child.shrink_clip_rect(rect.expand(2.));
    child
}

pub(super) fn group(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    #[cfg(any(target_os = "linux", windows))]
    let frame = Frame::NONE;
    #[cfg(not(any(target_os = "linux", windows)))]
    let frame = Frame::new()
        .fill(theme::palette().inspector)
        .corner_radius(9)
        .inner_margin(11);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.;
        draw(ui);
    });
}

pub(super) fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.5).color(theme::palette().muted));
}

#[cfg(any(target_os = "linux", windows))]
pub(super) fn toggle(ui: &mut Ui, label: &str, on: bool) -> bool {
    // The label and switch must expose just one tab stop and accessible state.
    let width = ui.available_width();
    let galley = ui.painter().layout(
        label.to_owned(),
        egui::TextStyle::Button.resolve(ui.style()),
        theme::palette().ink,
        (width - ovenling_ui::SWITCH_SIZE.x - ovenling_ui::GAP_SM).max(1.),
    );
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, ui.spacing().interact_size.y.max(galley.size().y)),
        egui::Sense::click(),
    );
    let switch = Rect::from_center_size(
        rect.right_center() - vec2(ovenling_ui::SWITCH_SIZE.x / 2., 0.),
        ovenling_ui::SWITCH_SIZE,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, response.enabled(), on, label)
    });
    ui.painter().galley(
        rect.left_center() - vec2(0., galley.size().y / 2.),
        galley,
        theme::palette().ink,
    );
    ovenling_ui::paint_switch(ui, &response, switch, on);
    ovenling_ui::focus_ring(ui, &response);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(super) fn toggle(ui: &mut Ui, label: &str, on: bool) -> bool {
    ui.horizontal(|ui| {
        let switch_width = 34.;
        let width = (ui.available_width() - ui.spacing().item_spacing.x - switch_width).max(1.);
        let text = ui.add(
            Button::new((
                RichText::new(label).color(theme::palette().ink),
                egui::Atom::grow(),
            ))
            .min_size(vec2(width, ui.spacing().interact_size.y))
            .frame(false)
            .wrap(),
        );
        let switch = ui
            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                dialog::switch(ui, label, on)
            })
            .inner;
        text.clicked() || switch.clicked()
    })
    .inner
}

fn row(ui: &mut Ui, icon: Icon, label: &str) -> bool {
    let response = ui
        .add(
            Button::new((
                theme::icon(ui, icon, 17.).tint(theme::palette().nav_text),
                RichText::new(label).size(14.5),
                egui::Atom::grow(),
                theme::icon(ui, Icon::ChevronRight, 15.).tint(theme::palette().muted),
            ))
            .min_size(vec2(ui.available_width(), 34.))
            .gap(10.)
            .frame_when_inactive(false)
            .truncate(),
        )
        .accessible_name(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.clicked()
}

#[cfg(any(target_os = "linux", windows))]
#[derive(PartialEq)]
pub(super) struct Editable {
    appearance: theme::Appearance,
    markdown_on_double_click: bool,
    hidden_sidebar_actions: BTreeSet<Action>,
    bindings: crate::shortcuts::Bindings,
    sidebar_brand: preferences::SidebarBrand,
    hide_tray_icon: bool,
    sound: sound::Settings,
    mute_locked_reminders: bool,
}
#[cfg(any(target_os = "linux", windows))]
impl Editable {
    fn capture(p: &preferences::Preferences) -> Self {
        Self {
            appearance: p.appearance,
            markdown_on_double_click: p.markdown_on_double_click,
            hidden_sidebar_actions: p.hidden_sidebar_actions.clone(),
            bindings: p.bindings.clone(),
            sidebar_brand: p.sidebar_brand,
            hide_tray_icon: p.hide_tray_icon,
            sound: p.sound,
            mute_locked_reminders: p.mute_locked_reminders,
        }
    }
    fn restore(self, p: &mut preferences::Preferences) {
        p.appearance = self.appearance;
        p.markdown_on_double_click = self.markdown_on_double_click;
        p.hidden_sidebar_actions = self.hidden_sidebar_actions;
        p.bindings = self.bindings;
        p.sidebar_brand = self.sidebar_brand;
        p.hide_tray_icon = self.hide_tray_icon;
        p.sound = self.sound;
        p.mute_locked_reminders = self.mute_locked_reminders;
    }
}
impl Notebook {
    fn sidebar_settings(&mut self, ui: &mut Ui) {
        dialog::section(ui, "Sidebar");
        #[cfg(any(target_os = "linux", windows))]
        if !theme::phone(ui.ctx()) {
            use preferences::SidebarBrand;
            group(ui, |ui| {
                ui.label("App name and icon");
                if ovenling_ui::reset_row(
                    ui,
                    self.preferences.sidebar_brand != SidebarBrand::Auto,
                    "Auto",
                    |ui| {
                        dialog::segmented(
                            ui,
                            &mut self.preferences.sidebar_brand,
                            &[
                                (SidebarBrand::Auto, "Auto", None),
                                (SidebarBrand::Show, "Show", None),
                                (SidebarBrand::Hide, "Hide", None),
                            ],
                        )
                    },
                )
                .1
                .clicked()
                {
                    self.preferences.sidebar_brand = SidebarBrand::Auto;
                }
                hint(
                    ui,
                    "Auto hides the name and icon when the desktop shows a title bar.",
                );
            });
            ui.add_space(6.);
        }
        group(ui, |ui| {
            let hidden = &mut self.preferences.hidden_sidebar_actions;
            for (action, label) in sidebar::ACTIONS {
                let visible = !hidden.contains(&action);
                #[cfg(any(target_os = "linux", windows))]
                let clicked = {
                    let (changed, reset) = ovenling_ui::reset_row(ui, !visible, "Visible", |ui| {
                        toggle(ui, label, visible)
                    });
                    changed || reset.clicked()
                };
                #[cfg(not(any(target_os = "linux", windows)))]
                let clicked = toggle(ui, label, visible);
                if clicked {
                    if visible {
                        hidden.insert(action);
                    } else {
                        hidden.remove(&action);
                    }
                }
            }
        });
        hint(
            ui,
            "Hidden items remain available through the command palette and keyboard shortcuts.",
        );
    }

    fn switch_section(&mut self, ctx: &egui::Context, tab: SettingsTab) {
        if self.protection.busy() {
            return;
        }
        self.settings_directory.open = false;
        ctx.memory_mut(|mem| mem.stop_text_input());
        ctx.request_repaint();
        if self.settings_tab != tab {
            if self.settings_tab == SettingsTab::Sync {
                self.lan.clear_join();
            }
            self.settings_tab = tab;
            self.protection.clear_form(ctx);
            self.recorder = Default::default();
        }
    }

    #[cfg(any(target_os = "linux", windows))]
    fn settings_navigation(&mut self, ui: &mut Ui, rect: Rect) {
        let fill = if ui.visuals().dark_mode {
            ovenling_ui::SIDEBAR
        } else {
            theme::palette().inspector
        };
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius {
                nw: 11,
                sw: 11,
                ne: 0,
                se: 0,
            },
            fill,
        );
        let ui = &mut pane(ui, rect, "settings-nav");
        ui.visuals_mut().panel_fill = fill;
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.add_space(ovenling_ui::NAV_TOP);
        ui.horizontal(|ui| {
            ui.add_space(ovenling_ui::TOOL_ICON_SIZE);
            ui.label(RichText::new("Settings").font(bold(ovenling_ui::SECTION_SIZE)));
        });
        ui.add_space(ovenling_ui::GAP_LG);
        ui.add_enabled_ui(!self.protection.busy(), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("settings-sections")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut marker = None;
                    for (tab, icon, label) in SECTIONS {
                        if matches!(tab, SettingsTab::Appearance | SettingsTab::Licenses) {
                            ui.add_space(ovenling_ui::GAP_SM);
                            ui.painter().hline(
                                ui.max_rect().shrink(ovenling_ui::GAP_LG).x_range(),
                                ui.cursor().top(),
                                (1., theme::palette().line),
                            );
                            ui.add_space(ovenling_ui::GAP_SM);
                        }
                        let (_, row) =
                            ui.allocate_space(vec2(ui.available_width(), ovenling_ui::ROW_HEIGHT));
                        let response = ui
                            .interact(row, ui.make_persistent_id(tab), egui::Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if response.clicked() {
                            self.switch_section(ui.ctx(), tab);
                        }
                        let active = self.settings_tab == tab;
                        if active {
                            marker = Some(row);
                        }
                        ovenling_ui::category(ui, &response, active, label, |_, bounds, color| {
                            theme::icon(ui, icon, ovenling_ui::TOOL_ICON_SIZE)
                                .tint(color)
                                .paint_at(ui, bounds);
                        });
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                ui.is_enabled(),
                                active,
                                label,
                            )
                        });
                        if response.gained_focus() {
                            response.scroll_to_me(None);
                        }
                    }
                    if let Some(row) = marker {
                        ovenling_ui::marker(ui, ui.make_persistent_id("active-section"), row);
                    }
                });
        });
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    fn settings_navigation(&mut self, ui: &mut Ui, rect: Rect) {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius {
                nw: 11,
                sw: 11,
                ne: 0,
                se: 0,
            },
            theme::palette().inspector,
        );
        ui.painter()
            .vline(rect.right(), rect.y_range(), (1., theme::palette().line));
        let ui = &mut pane(ui, rect.shrink2(vec2(12., 18.)), "settings-nav");
        ui.horizontal(|ui| {
            ui.add_space(4.);
            ui.add(theme::logo(ui, 30.));
            ui.label(RichText::new("Settings").font(bold(17.)));
        });
        ui.add_space(14.);
        ui.spacing_mut().item_spacing.y = 4.;
        ui.add_enabled_ui(!self.protection.busy(), |ui| {
            for (tab, icon, label) in SECTIONS {
                if matches!(tab, SettingsTab::Appearance | SettingsTab::Licenses) {
                    ui.add_space(6.);
                    ui.separator();
                    ui.add_space(6.);
                }
                let active = self.settings_tab == tab;
                let color = if active {
                    theme::palette().accent
                } else {
                    theme::palette().nav_text
                };
                let response = ui.add(
                    Button::new((
                        theme::icon(ui, icon, 17.).tint(color),
                        RichText::new(label).size(14.5).color(if active {
                            theme::palette().ink
                        } else {
                            color
                        }),
                        egui::Atom::grow(),
                    ))
                    .selected(active)
                    .frame_when_inactive(active)
                    .min_size(vec2(ui.available_width(), 35.))
                    .gap(10.),
                );
                if response.clicked() {
                    self.switch_section(ui.ctx(), tab);
                }
            }
        });
    }

    fn workspace_section(
        &mut self,
        ui: &mut Ui,
        selection: &mut Option<FileAction>,
        import: &mut Option<Job>,
    ) {
        ui.horizontal(|ui| {
            ui.add(
                theme::icon(ui, Icon::Glyph("panels-top-left"), 20.).tint(theme::palette().accent),
            );
            let width = (ui.available_width() - 56.).max(12.);
            ui.allocate_ui(egui::vec2(width, 26.), |ui| {
                ui.add(
                    egui::Label::new(RichText::new(self.workspace.name()).font(bold(16.)))
                        .truncate(),
                )
                .on_hover_text(self.workspace.name());
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if dialog::touch_icon_button(ui, Icon::Pencil, "Rename workspace", true).clicked() {
                    self.rename_workspace_dialog();
                }
            });
        });
        if self.store.credentials().is_some() {
            if toggle(ui, "Hide name when locked", self.hide_workspace_name) {
                let hide = !self.hide_workspace_name;
                match workspace_catalog::remember(self.store.path(), self.workspace.name(), hide) {
                    Ok(()) => self.hide_workspace_name = hide,
                    Err(e) => {
                        self.status = Some(Notice::error(
                            "Cannot change name visibility",
                            e.to_string(),
                        ))
                    }
                }
            }
            hint(
                ui,
                "Showing the name while locked keeps a local copy of the name outside the encrypted workspace.",
            );
        }
        #[cfg(target_os = "android")]
        hint(ui, "Back up your workspaces before uninstalling Parchment.");
        ui.add_space(7.);
        group(ui, |ui| {
            for (icon, label, action) in [
                (Icon::FolderOpen, "Switch workspace", FileAction::Open),
                (Icon::Archive, "Back up workspace", FileAction::Backup),
                (Icon::ArchiveRestore, "Restore backup", FileAction::Restore),
            ] {
                if row(ui, icon, label) {
                    *selection = Some(action);
                }
            }
        });
        ui.add_space(13.);
        dialog::section(ui, "Import into this workspace");
        ui.add_space(2.);
        group(ui, |ui| {
            if row(ui, Icon::Glyph("file-input"), "Markdown as a new page") {
                *import = Some(Job::ImportMarkdown);
            }
            if row(ui, Icon::Table, "CSV as a new database") {
                *import = Some(Job::ImportCsv);
            }
        });
        #[cfg(not(target_os = "android"))]
        {
            ui.add_space(13.);
            dialog::section(ui, "Quick capture");
            if parchment_sync::shortcuts::supported() {
                if ui.link("Set a global shortcut in Shortcuts").clicked() {
                    self.switch_section(ui.ctx(), SettingsTab::Shortcuts);
                }
            } else {
                hint(
                    ui,
                    "To capture from any app, bind this command in your desktop settings.",
                );
            }
            ui.horizontal(|ui| {
                ui.monospace("parchment --capture");
                if dialog::touch_icon_button(ui, Icon::Copy, "Copy command", true).clicked() {
                    ui.ctx().copy_text("parchment --capture".into());
                }
            });
        }
    }

    pub(super) fn settings(&mut self, ctx: &egui::Context) {
        #[cfg(any(target_os = "linux", windows))]
        {
            let step = ovenling_ui::category_step(
                ctx,
                self.protection.busy() || self.recorder.active() || self.lan.joining_workspace(),
            );
            if step != 0
                && let Some(index) = SECTIONS.iter().position(|s| s.0 == self.settings_tab)
            {
                let index = if step < 0 {
                    index + SECTIONS.len() - 1
                } else {
                    index + 1
                };
                self.switch_section(ctx, SECTIONS[index % SECTIONS.len()].0);
                self.desktop_settings.restore = Some(0.);
            }
            let dark = self.settings_appearance.dark(ctx);
            let mut colors = if dark {
                theme::Theme::Graphite
            } else {
                theme::Theme::Porcelain
            }
            .palette();
            colors.paper = ovenling_ui::tone(dark, ovenling_ui::BODY);
            colors.sidebar = ovenling_ui::tone(dark, ovenling_ui::SIDEBAR);
            colors.inspector = colors.sidebar;
            colors.accent = ovenling_ui::tone(dark, ovenling_ui::ACCENT);
            colors.primary = ovenling_ui::ACCENT;
            colors.on_primary = egui::Color32::BLACK;
            colors.tint = ovenling_ui::selected_fill(dark);
            colors.nav_selection = colors.tint;
            colors.checkbox = colors.primary;
            colors.on_checkbox = colors.on_primary;
            use ovenling_ui::Command;
            let mut before = Editable::capture(&self.preferences);
            let command = ovenling_ui::embedded_command(
                ctx,
                self.protection.busy()
                    || self.recorder.active()
                    || !matches!(
                        self.settings_tab,
                        SettingsTab::Appearance
                            | SettingsTab::Theme
                            | SettingsTab::Shortcuts
                            | SettingsTab::Notifications
                    ),
            );
            if matches!(command, Some(Command::Undo | Command::Redo))
                && self
                    .settings_history
                    .step(&mut before, command == Some(Command::Redo))
            {
                before.restore(&mut self.preferences);
                before = Editable::capture(&self.preferences);
            }
            if command == Some(Command::Apply) {
                self.preferences_due = Some(Instant::now());
            }
            theme::with_palette(colors, || {
                self.settings_modal(ctx);
                if matches!(self.workspace_dialog, Some(WorkspaceDialog::Settings)) {
                    ovenling_ui::show_toast(ctx);
                }
            });
            if !matches!(self.workspace_dialog, Some(WorkspaceDialog::Settings)) {
                self.settings_history = ovenling_ui::History::default();
            } else if before != Editable::capture(&self.preferences) {
                self.settings_history.record(before, None);
            }
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        self.settings_modal(ctx);
    }

    fn settings_modal(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut selection = None;
        let mut import = None;
        let touch = theme::touch(ctx);
        let viewport = ctx.content_rect().size();
        let wide = !theme::phone(ctx)
            && viewport.x >= 688.
            && viewport.y >= if touch { 522. } else { 467. };
        #[cfg(any(target_os = "linux", windows))]
        if wide {
            self.remember_section(ctx);
        }
        let directory = !wide && self.settings_directory.open;
        let mut back = false;
        let frame = if wide {
            dialog::frame().inner_margin(0)
        } else {
            Frame::NONE.fill(theme::palette().paper)
        };
        #[cfg(any(target_os = "linux", windows))]
        let frame = frame.fill(theme::palette().paper);
        let modal = egui::Modal::new(egui::Id::unique("settings"))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(154))
            .show(ctx, |ui| {
                dialog::adaptive_form_style(ui);
                #[cfg(any(target_os = "linux", windows))]
                {
                    ovenling_ui::settings_style(ui.style_mut(), !theme::light());
                    if touch {
                        dialog::adaptive_form_style(ui);
                    }
                }
                let size = if wide {
                    #[cfg(any(target_os = "linux", windows))]
                    let limit = vec2(960., 640.);
                    #[cfg(not(any(target_os = "linux", windows)))]
                    let limit = vec2(774., 526.);
                    (viewport - egui::Vec2::splat(32.)).min(limit)
                } else {
                    viewport
                };
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let mut panel = rect;
                if wide {
                    let mut nav = rect;
                    #[cfg(any(target_os = "linux", windows))]
                    nav.set_width(ovenling_ui::sidebar_width(rect.width()));
                    #[cfg(not(any(target_os = "linux", windows)))]
                    nav.set_width(196.);
                    self.settings_navigation(ui, nav);
                    panel.min.x = nav.right();
                }
                #[cfg(any(target_os = "linux", windows))]
                let inset = if wide {
                    vec2(f32::from(ovenling_ui::INSET), 18.)
                } else {
                    vec2(14., 10.)
                };
                #[cfg(not(any(target_os = "linux", windows)))]
                let inset = if wide { vec2(26., 18.) } else { vec2(14., 10.) };
                let inner = panel.shrink2(inset);
                let header = &mut pane(ui, inner, "settings-heading");
                let (_, _, label) = SECTIONS
                    .into_iter()
                    .find(|(tab, _, _)| self.settings_tab == *tab)
                    .unwrap();
                header.horizontal(|ui| {
                    if !wide {
                        back = dialog::touch_icon_button(
                            ui,
                            Icon::Glyph("arrow-left"),
                            if directory {
                                "Close settings"
                            } else {
                                "Back to settings"
                            },
                            !self.protection.busy(),
                        )
                        .clicked();
                    }
                    #[cfg(any(target_os = "linux", windows))]
                    let size = ovenling_ui::PAGE_SIZE;
                    #[cfg(not(any(target_os = "linux", windows)))]
                    let size = 19.;
                    let heading = if directory { "Settings" } else { label };
                    ui.label(RichText::new(heading).font(bold(size)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if directory {
                            ui.add(theme::logo(ui, 36.));
                        } else if dialog::touch_icon_button(
                            ui,
                            Icon::Glyph("x"),
                            "Close settings",
                            !self.protection.busy(),
                        )
                        .clicked()
                        {
                            open = false;
                        }
                    });
                });
                let divider = panel.top()
                    + if touch {
                        inset.y * 2. + dialog::TOUCH_SIZE
                    } else if wide {
                        66.
                    } else {
                        57.
                    };
                ui.painter()
                    .hline(inner.x_range(), divider, (1., theme::palette().line));
                if directory {
                    let bounds =
                        Rect::from_min_max(egui::pos2(panel.left(), divider + 1.), panel.max);
                    self.settings_index(&mut pane(ui, bounds, "settings-index"));
                    return;
                }
                let body =
                    Rect::from_min_max(egui::pos2(inner.left(), divider + inset.y), inner.max);
                if self.settings_tab == SettingsTab::Sync && self.lan.joining_workspace() {
                    let bounds = if !wide {
                        Rect::from_min_max(egui::pos2(panel.left(), divider + 1.), panel.max)
                    } else {
                        body
                    };
                    self.lan_settings(&mut pane(ui, bounds, "join-workspace"));
                    return;
                }
                #[cfg(any(target_os = "linux", windows))]
                let body = Rect::from_min_max(egui::pos2(panel.left(), divider + 1.), panel.max);
                let ui = &mut pane(ui, body, "settings-body");
                // Keep search, navigation and copy actions above the scrolling notices.
                if self.settings_tab == SettingsTab::Licenses {
                    #[cfg(any(target_os = "linux", windows))]
                    {
                        ui.add_space(inset.y);
                        ui.spacing_mut().scroll.content_margin =
                            egui::Margin::symmetric(inset.x as i8, 0);
                    }
                    self.licenses.show(ui);
                    return;
                }
                let scroll = egui::ScrollArea::vertical();
                #[cfg(any(target_os = "linux", windows))]
                let scroll =
                    scroll.content_margin(egui::Margin::symmetric(inset.x as i8, inset.y as i8));
                #[cfg(any(target_os = "linux", windows))]
                let scroll = if let Some(offset) = self.desktop_settings.restore.take() {
                    scroll.vertical_scroll_offset(offset)
                } else {
                    scroll
                };
                let result = scroll
                    .id_salt(self.settings_tab)
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.settings_tab {
                        #[cfg(any(target_os = "linux", windows))]
                        SettingsTab::Theme => self.preferences.appearance.theme_gallery(ui),
                        SettingsTab::Appearance => {
                            #[cfg(any(target_os = "linux", windows))]
                            ovenling_ui::heading(ui, "Block editing");
                            #[cfg(not(any(target_os = "linux", windows)))]
                            ui.label(RichText::new("Block editing").strong());
                            #[cfg(any(target_os = "linux", windows))]
                            let enabled = self.preferences.markdown_on_double_click;
                            let draw = |ui: &mut Ui, value: &mut bool| {
                                ui.radio_value(value, false, "Visual editing only");
                                ui.radio_value(
                                    value,
                                    true,
                                    "Visual editing with Markdown on double-click",
                                );
                            };
                            #[cfg(any(target_os = "linux", windows))]
                            if ovenling_ui::reset_row(ui, enabled, "Visual editing only", |ui| {
                                draw(ui, &mut self.preferences.markdown_on_double_click)
                            })
                            .1
                            .clicked()
                            {
                                self.preferences.markdown_on_double_click = false;
                            }
                            #[cfg(not(any(target_os = "linux", windows)))]
                            draw(ui, &mut self.preferences.markdown_on_double_click);
                            ui.add_space(10.);
                            self.preferences.appearance.controls(ui);
                            ui.add_space(10.);
                            self.sidebar_settings(ui);
                            #[cfg(any(target_os = "linux", windows))]
                            {
                                ui.add_space(10.);
                                dialog::section(ui, "System tray");
                                let hidden = &mut self.preferences.hide_tray_icon;
                                if toggle(ui, "Show tray icon", !*hidden) {
                                    *hidden = !*hidden;
                                    ui.ctx().request_repaint();
                                }
                            }
                        }
                        SettingsTab::Security => self.security_settings(ui),
                        SettingsTab::Sync => self.lan_settings(ui),
                        SettingsTab::Notifications => self.notification_settings(ui),
                        SettingsTab::Ai => self.ai_settings(ui, &mut open),
                        SettingsTab::Licenses => unreachable!(),
                        SettingsTab::About => about::show(ui),
                        SettingsTab::Shortcuts => {
                            self.recorder.show(ui, &mut self.preferences.bindings)
                        }
                        SettingsTab::Workspace => {
                            self.workspace_section(ui, &mut selection, &mut import)
                        }
                    });
                #[cfg(any(target_os = "linux", windows))]
                {
                    self.desktop_settings.scroll = result.state.clamped_offset().y;
                }
                #[cfg(not(any(target_os = "linux", windows)))]
                let _ = result;
            });
        #[cfg(any(target_os = "linux", windows))]
        let escape = !self.recorder.active() && modal.should_close();
        #[cfg(not(any(target_os = "linux", windows)))]
        let escape = modal.should_close();
        if self.protection.busy() {
            self.workspace_dialog = Some(WorkspaceDialog::Settings);
        } else if open && !wide && !directory && (back || escape) {
            self.switch_section(ctx, SettingsTab::Workspace);
            self.settings_directory.open = true;
            self.licenses = Default::default();
            self.workspace_dialog = Some(WorkspaceDialog::Settings);
        } else if !open || back || escape {
            self.settings_directory = Default::default();
            self.lan.clear_join();
            self.protection.clear_form(ctx);
            self.recorder = Default::default();
            self.licenses = Default::default();
        } else if let Some(job) = import {
            self.request_document(job);
        } else if let Some(action) = selection {
            self.start_file_dialog(action);
            ctx.request_repaint();
        } else if self.workspace_dialog.is_none() {
            self.workspace_dialog = Some(WorkspaceDialog::Settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, pos2};

    fn control_centers(out: egui::FullOutput) -> std::collections::BTreeMap<String, Pos2> {
        let controls = out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter_map(|(_, n)| {
                let bounds = n.bounds()?;
                Some((
                    n.label()?.to_owned(),
                    pos2(
                        (bounds.x0 + bounds.x1) as f32 / 2.,
                        (bounds.y0 + bounds.y1) as f32 / 2.,
                    ),
                ))
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        out.drop_without_applying_deltas();
        controls
    }

    #[test]
    fn sidebar_switches_hide_individual_rows_and_reclaim_space_without_disabling_ai() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("settings.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let desktop = vec2(1230., 810.);
        let frame = |app: &mut Notebook, size, tab, events| {
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                },
                |ui| match tab {
                    Some(SettingsTab::Ai) => app.ai_settings(ui, &mut true),
                    Some(SettingsTab::Appearance) => app.sidebar_settings(ui),
                    _ if theme::phone(ui.ctx()) => app.sidebar_body(ui),
                    _ => app.sidebar(ui),
                },
            );
            control_centers(out)
        };
        let click = |app: &mut Notebook, tab, name: &str| {
            let pos = frame(app, desktop, Some(tab), vec![])[name];
            for pressed in [true, false] {
                frame(
                    app,
                    desktop,
                    Some(tab),
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        assert!(!frame(&mut app, desktop, None, vec![]).contains_key("AI chat"));
        click(&mut app, SettingsTab::Ai, "Enable AI for this workspace");
        let before = frame(&mut app, desktop, None, vec![]);
        let labels = [
            "Search pages",
            "AI chat",
            "Today",
            "Tasks & reminders",
            "Quick capture",
        ];
        for (index, (_, label)) in sidebar::ACTIONS.into_iter().enumerate() {
            click(&mut app, SettingsTab::Appearance, label);
            let rows = frame(&mut app, desktop, None, vec![]);
            for (i, name) in labels.iter().enumerate() {
                assert!(before.contains_key(*name));
                assert_eq!(rows.contains_key(*name), i > index, "{name}");
            }
            assert_eq!(rows.contains_key("Daily notes and templates"), index < 2);
            assert_eq!(rows["Settings"], before["Settings"]);
        }
        assert!(app.ai_enabled());
        let after = frame(&mut app, desktop, None, vec![]);
        assert!(before["Add to workspace"].y - after["Add to workspace"].y >= 175.);
        for size in [vec2(390., 844.), vec2(844., 390.)] {
            let rows = frame(&mut app, size, None, vec![]);
            assert!(labels.iter().all(|name| !rows.contains_key(*name)));
            assert!(rows.contains_key("Settings") && rows.contains_key("Open Home"));
        }
        for (_, label) in sidebar::ACTIONS {
            click(&mut app, SettingsTab::Appearance, label);
        }
        assert!(app.preferences.hidden_sidebar_actions.is_empty());
        #[cfg(any(target_os = "linux", windows))]
        {
            use preferences::SidebarBrand;
            app.desktop.titled = true;
            let top = frame(&mut app, desktop, None, vec![]);
            assert!((top["Search pages"].y - top["Page graph"].y).abs() < 1.);
            assert!(top["Today"].y < before["Today"].y);
            app.preferences.sidebar_brand = SidebarBrand::Show;
            assert_eq!(
                frame(&mut app, desktop, None, vec![])["Search pages"],
                before["Search pages"]
            );
            app.desktop.titled = false;
            app.preferences.sidebar_brand = SidebarBrand::Hide;
            assert_eq!(
                frame(&mut app, desktop, None, vec![])["Search pages"],
                top["Search pages"]
            );
            let drawer = frame(&mut app, vec2(390., 844.), None, vec![]);
            assert!(drawer["Search pages"].y > drawer["Page graph"].y);
            app.preferences
                .hidden_sidebar_actions
                .insert(Action::Search);
            assert!(!frame(&mut app, desktop, None, vec![]).contains_key("Search pages"));
        }
        Ok(())
    }

    #[test]
    fn android_settings_header_stays_in_place_when_opening_a_section() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("header.sqlite3"), None, false)?;
        for size in [vec2(390., 844.), vec2(844., 390.)] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.set_os(egui::os::OperatingSystem::Android);
            ctx.enable_accesskit();
            let frame = |app: &mut Notebook| {
                ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ui| {
                        app.workspace_dialog.take();
                        app.settings(ui.ctx());
                    },
                )
            };
            let header = |app: &mut Notebook, tab, title: &str, back: &str| {
                app.show_settings(tab);
                frame(app).drop_without_applying_deltas();
                let out = frame(app);
                let text = out
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(t) if t.galley.text() == title => {
                            Some((t.pos, t.galley.size().y))
                        }
                        _ => None,
                    })
                    .expect("settings title");
                (text, control_centers(out)[back])
            };
            let main = header(
                &mut app,
                SettingsTab::Workspace,
                "Settings",
                "Close settings",
            );
            let detail = header(
                &mut app,
                SettingsTab::Appearance,
                "Appearance",
                "Back to settings",
            );
            assert_eq!(main, detail, "{size:?}");
        }
        Ok(())
    }

    #[test]
    fn compact_settings_open_and_return_to_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("test.sqlite3"), None, false)?;
        app.show_settings(SettingsTab::Workspace);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let frame = |app: &mut Notebook, events| {
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(390., 844.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if app.workspace_dialog.take().is_some() {
                        app.settings(ui.ctx());
                    }
                },
            );
            control_centers(out)
        };
        let tap = |app: &mut Notebook, pos| {
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let back = |app: &mut Notebook| {
            for pressed in [true, false] {
                frame(
                    app,
                    vec![Event::Key {
                        key: Key::Escape,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }],
                );
            }
        };
        frame(&mut app, vec![]);
        let index = frame(&mut app, vec![]);
        for (_, _, name) in SECTIONS {
            assert!(index.contains_key(name), "{name} missing from {index:?}");
        }
        assert!(!index.contains_key("Search settings"));
        tap(&mut app, index["Appearance"]);
        assert_eq!(app.settings_tab, SettingsTab::Appearance);
        assert!(frame(&mut app, vec![]).contains_key("Back to settings"));
        back(&mut app);
        assert!(app.settings_directory.open);
        back(&mut app);
        assert!(app.workspace_dialog.is_none());
        app.show_settings(SettingsTab::About);
        assert!(frame(&mut app, vec![]).contains_key("Copy system information"));
        app.show_settings(SettingsTab::Sync);
        assert!(!app.settings_directory.open);
        assert!(frame(&mut app, vec![]).contains_key("Back to settings"));
        back(&mut app);
        assert!(app.settings_directory.open);
        Ok(())
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn desktop_navigation_selects_each_section_without_changing_preferences() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("navigation.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let initial = app.preferences.clone();
        app.show_settings(SettingsTab::Workspace);
        let frame = |app: &mut Notebook, events| {
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 740.))),
                    events,
                    ..Default::default()
                },
                |ui| app.settings(ui.ctx()),
            );
            let labels = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let bounds = node.bounds()?;
                    (node.role() == egui::accesskit::Role::Button && bounds.x1 < 270.).then_some((
                        node.label()?.to_owned(),
                        pos2(bounds.x0 as f32 + 24., bounds.y0 as f32 + 20.),
                    ))
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            out.drop_without_applying_deltas();
            labels
        };
        frame(&mut app, vec![]);
        let labels = frame(&mut app, vec![]);
        for (tab, _, label) in SECTIONS.into_iter().cycle().skip(1).take(SECTIONS.len()) {
            let pos = labels[label];
            for pressed in [true, false] {
                frame(
                    &mut app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            assert_eq!(app.settings_tab, tab);
        }
        assert_eq!(app.preferences, initial);
        Ok(())
    }

    #[test]
    fn settings_sections_share_a_centered_frame_across_viewports() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("test.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        for size in [
            vec2(1360., 810.),
            vec2(520., 420.),
            vec2(320., 568.),
            vec2(390., 844.),
            vec2(844., 390.),
        ] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut expected = None;
            for (tab, _, _) in SECTIONS {
                app.show_settings(tab);
                for _ in 0..3 {
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        },
                        |ui| app.settings(ui.ctx()),
                    )
                    .drop_without_applying_deltas();
                }
                let bounds = ctx
                    .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
                    .unwrap();
                assert!(screen.contains_rect(bounds), "{tab:?}: {bounds:?}");
                assert!(screen.center().distance(bounds.center()) <= 1.);
                assert_eq!(*expected.get_or_insert(bounds), bounds);
                assert_eq!(app.settings_tab, tab);
            }
        }
        Ok(())
    }
}
