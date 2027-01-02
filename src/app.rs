use std::{
    collections::{BTreeSet, VecDeque},
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use eframe::{App, egui};
use egui::{Align, Button, Key, Layout, Modifiers, RichText, TextEdit, Ui};

use crate::{
    database::Collection,
    database_ui::{DatabaseUi, view_icon},
    dialog,
    editor::{Editor, EditorAction, Selection},
    images::{self, Target},
    menu,
    model::{BlockKind, Id, Workspace},
    notice::{self, Notice},
    page_icons,
    shortcuts::{self, Action},
    storage::{SearchHit, Store},
    theme::{self, Icon, bold},
};

pub(crate) mod ai;
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub(crate) use android::run_android;
mod automations;
mod autosave;
mod bindings_ui;
mod block_move;
mod capture;
mod commands;
mod cover;
mod desktop;
mod documents;
#[cfg(not(target_os = "android"))]
mod example;
mod graph;
mod journal;
mod lan;
mod library;
mod links;
mod mind_map;
mod mobile;
mod navigation;
mod page_history;
mod page_move;
mod palette;
mod preferences;
mod protection;
mod record_layout;
mod reminders;
mod replace;
mod search;
pub(crate) use search::block::{Inline as InlineSearch, Selection as QuerySelection};
mod settings;
mod sidebar;
mod sidebar_drag;
mod sound;
mod tab_ui;
mod tabs;
mod tasks;
mod undo;
mod widget_events;
mod workspace_catalog;
mod workspace_dialog;
mod workspace_paths;
use documents::Job;
pub(crate) use documents::print_selection;
use preferences::{Preferences, SettingsTab};
use tabs::{Session, Tabs};
use workspace_dialog::{FileAction, FileDialog, WorkspaceDialog};

const SAVE_DELAY: Duration = Duration::from_millis(240);
const MAX_SAVE_DELAY: Duration = Duration::from_secs(1);
const HISTORY_LIMIT: usize = 60;

#[cfg(not(target_os = "android"))]
pub fn run() -> Result<()> {
    #[cfg(windows)]
    {
        // SAFETY: the application ID is a NUL-terminated UTF-16 string.
        unsafe {
            let app_id: Vec<_> = theme::APP_ID.encode_utf16().chain([0]).collect();
            windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr());
        }
    }
    let mut args = env::args_os().skip(1).peekable();
    if args.next_if(|a| a == "--mcp").is_some() {
        let option = args.next().context("Expected --workspace PATH")?;
        let path = args.next().context("Expected --workspace PATH")?;
        anyhow::ensure!(
            option == "--workspace" && args.next().is_none(),
            "Use parchment --mcp --workspace PATH"
        );
        return ai::mcp::stdio(Path::new(&path));
    }
    let capture = args.next_if(|a| a == "--capture").is_some();
    let option = args.next();
    let example = option.as_deref() == Some(std::ffi::OsStr::new("--example"));
    let (path, locator) = match option {
        Some(arg) if arg == "--help" || arg == "-h" => {
            println!(
                "Parchment\n\nUsage: parchment [--capture] [--workspace PATH | --example]\n       parchment --mcp --workspace PATH\n\n  --capture   Open quick capture in the running notebook or a compact window.\n  --mcp       Serve an enabled, open workspace over MCP stdio.\n\nRun parchmentd separately for background LAN sync."
            );
            return Ok(());
        }
        Some(arg) if arg == "--watch-reminders" && !capture => {
            let path = args.next().context("Missing workspace path")?;
            if args.next().is_some() {
                bail!("Unexpected extra arguments");
            }
            return desktop::watch(Path::new(&path));
        }
        Some(arg) if arg == "--workspace" => {
            let path = args.next().context("--workspace needs a path")?;
            (std::path::absolute(path)?, None)
        }
        Some(other) if !example => bail!("Unknown option {other:?}. Use --help for usage."),
        _ => {
            let data = parchment_sync::paths::data_dir()
                .context("No local data directory. Use --workspace PATH.")?;
            let state = parchment_sync::paths::state_dir()
                .context("No local state directory. Use --workspace PATH.")?;
            workspace_paths::resolve(&data, &state, example)?
        }
    };
    if args.next().is_some() {
        bail!("Unexpected extra arguments. Use --help for usage.");
    }
    match desktop::request_window(&path, capture) {
        Ok(true) => return Ok(()),
        Err(e) if capture => return Err(e),
        _ => {}
    }
    let mut state = protection::Shell::open(&path, locator, example, capture)?;
    if let Err(error) = parchment_sync::background::quick::ensure_listener() {
        eprintln!("Parchment Quick capture: {error}");
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id(theme::APP_ID)
        .with_icon(eframe::icon_data::from_png_bytes(theme::WINDOW_ICON)?);
    if capture {
        let scale = state.preferences().appearance.zoom_factor();
        viewport = viewport
            .with_title("Quick capture · Parchment")
            .with_inner_size(egui::vec2(540., 252.) * scale)
            .with_min_inner_size(egui::vec2(320., 225.) * scale);
    } else {
        viewport = viewport
            .with_inner_size([1430., 960.])
            .with_min_inner_size([320., 300.]);
    }
    let options = eframe::NativeOptions {
        #[cfg(windows)]
        renderer: eframe::Renderer::Wgpu,
        #[cfg(windows)]
        centered: true,
        #[cfg(windows)]
        window_builder: Some(Box::new(|mut viewport| {
            // eframe centers the client area against the full monitor. Reserve
            // space for Windows decorations and the taskbar on smaller displays.
            if let (Some(size), Some(pos)) = (viewport.inner_size, viewport.position) {
                let margin = egui::vec2((32. - pos.x).max(0.), (64. - pos.y).max(0.));
                viewport.inner_size =
                    Some((size - margin * 2.).max(viewport.min_inner_size.unwrap_or_default()));
                viewport.position = Some(pos + margin);
            }
            viewport
        })),
        #[cfg(not(windows))]
        renderer: eframe::Renderer::Glow,
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Parchment",
        options,
        Box::new(move |creation| {
            theme::configure(&creation.egui_ctx);
            state.preferences().apply(&creation.egui_ctx);
            state.connect_desktop(&creation.egui_ctx)?;
            Ok(Box::new(state))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Route {
    Page(Id),
    Collection(Id),
    Record { collection: Id, page: Id },
    Trash,
    Empty,
    Chats,
}

impl Route {
    fn collection(self) -> Option<Id> {
        match self {
            Self::Collection(id) | Self::Record { collection: id, .. } => Some(id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PagePlacement {
    Full,
    Inspector,
}

#[derive(Clone)]
struct Position {
    tab: Id,
    route: Route,
    recent_page: Option<Id>,
    selection: Option<Selection>,
}

struct Snapshot {
    position: Position,
    workspace: std::sync::Arc<Workspace>,
}

struct Notebook {
    ai: ai::State,
    tabs: Tabs,
    saved_tabs: Session,
    image_picker: images::Picker,
    transfers: crate::attachments::Transfers,
    reminders: reminders::Reminders,
    audio: sound::Player,
    journal: Option<journal::Journal>,
    tasks: Option<tasks::Dashboard>,
    capture: Option<capture::Capture>,
    desktop: desktop::Desktop,
    lan: lan::Lan,
    wayland_drop: crate::wayland_drop::WaylandDrop,
    file_drag: Option<(Option<egui::Pos2>, Vec<PathBuf>)>,
    bookmarks: crate::bookmarks::Loader,
    workspace: Workspace,
    saved: std::sync::Arc<Workspace>,
    draft: Option<std::sync::Arc<Workspace>>,
    writer: Option<autosave::Worker>,
    store: Store,
    locator: Option<PathBuf>,
    recent_page: Option<Id>,
    saved_page: Option<Id>,
    undo: VecDeque<undo::Edit>,
    redo: Vec<undo::Edit>,
    last_typing: Option<(Route, egui::Id, Instant)>,
    dirty: Option<(Instant, Instant)>,
    // Set only when every unsaved change belongs to the same standalone note.
    dirty_note: Option<Id>,
    save_error: Option<Notice>,
    status: Option<Notice>,
    sidebar_visible: Option<bool>,
    mobile_sheet: Option<mobile::Sheet>,
    sidebar_tree: Option<std::sync::Arc<sidebar::Tree>>,
    sidebar_motion: sidebar_drag::Motion,
    collapsed: BTreeSet<Id>,
    search: Option<search::Search>,
    search_cache: search::Cache,
    pdf_index: search::pdf::Index,
    replace: Option<replace::Replace>,
    palette: Option<palette::Palette>,
    page_history: Option<page_history::History>,
    documents: Option<documents::Documents>,
    queued_command: Option<(Action, Option<egui::Id>)>,
    preferences: Preferences,
    protection: protection::Settings,
    preferences_path: Option<PathBuf>,
    preferences_due: Option<Instant>,
    #[cfg(any(target_os = "linux", windows))]
    settings_appearance: ovenling_ui::Appearance,
    #[cfg(any(target_os = "linux", windows))]
    desktop_settings: settings::DesktopSettings,
    settings_tab: SettingsTab,
    #[cfg(any(target_os = "linux", windows))]
    settings_history: ovenling_ui::History<settings::Editable>,
    settings_directory: settings::Directory,
    licenses: settings::licenses::Browser,
    recorder: bindings_ui::Recorder,
    workspace_dialog: Option<WorkspaceDialog>,
    hide_workspace_name: bool,
    library_dialog: Option<library::LibraryDialog>,
    embed_page: Option<Id>,
    move_page: Option<page_move::MovePage>,
    move_block: Option<block_move::MoveBlock>,
    pending_open: Option<tab_ui::PendingOpen>,
    links: Option<std::sync::Arc<links::Index>>,
    graph_open: bool,
    automation_manager: Option<automations::Manager>,
    record_layout: Option<record_layout::LayoutEditor>,
    automation_minute: Option<i64>,
}

impl Notebook {
    fn open(path: &Path, locator: Option<PathBuf>, example: bool) -> Result<Self> {
        Self::open_keyed(path, locator, example, None)
    }

    fn open_keyed(
        path: &Path,
        locator: Option<PathBuf>,
        example: bool,
        credentials: Option<crate::security::Credentials>,
    ) -> Result<Self> {
        let (store, saved, saved_page, lan) = lan::Lan::checkout(path, credentials)?;
        let mut workspace = saved.clone();
        if example && workspace.library.name.is_empty() {
            workspace.rename("Example")?;
        }
        if workspace.pages.is_empty()
            && workspace.collections.is_empty()
            && workspace.library.workspace_id.is_none()
            && !lan.is_configured()
        {
            workspace.library.workspace_id = Some(crate::model::new_id());
        }
        let recent_page = match workspace.pages.is_empty() {
            #[cfg(not(target_os = "android"))]
            true if example && workspace.collections.is_empty() => {
                Some(example::populate(&mut workspace))
            }
            true => Some(workspace.add_page("Home", None)),
            false => first_page(&workspace, saved_page),
        };
        let mut route = recent_page.map_or(Route::Empty, Route::Page);
        if example
            && let Some(page) = recent_page
            && let Some(db) = workspace
                .collections
                .values()
                .find(|db| db.records.contains_key(&page))
        {
            route = Route::Record {
                collection: db.id,
                page,
            };
        }
        let tabs = store
            .tab_session()?
            .and_then(|data| Tabs::restore(&workspace, &data))
            .unwrap_or_else(|| Tabs::new(route));
        let mut state = Self {
            ai: ai::State::new(path),
            saved_tabs: tabs.session(),
            tabs,
            image_picker: images::Picker::default(),
            transfers: Default::default(),
            reminders: Default::default(),
            audio: Default::default(),
            journal: None,
            tasks: None,
            capture: None,
            desktop: Default::default(),
            lan,
            wayland_drop: Default::default(),
            file_drag: None,
            bookmarks: crate::bookmarks::Loader::default(),
            workspace,
            saved: saved.into(),
            draft: None,
            writer: None,
            store,
            locator,
            recent_page,
            saved_page,
            undo: VecDeque::new(),
            redo: Vec::new(),
            last_typing: None,
            dirty: None,
            dirty_note: None,
            save_error: None,
            status: None,
            sidebar_visible: None,
            mobile_sheet: None,
            sidebar_tree: None,
            sidebar_motion: Default::default(),
            collapsed: BTreeSet::new(),
            search: None,
            search_cache: Default::default(),
            pdf_index: Default::default(),
            replace: None,
            palette: None,
            page_history: None,
            documents: None,
            queued_command: None,
            preferences: Preferences::default(),
            protection: Default::default(),
            preferences_path: None,
            preferences_due: None,
            #[cfg(any(target_os = "linux", windows))]
            settings_appearance: Default::default(),
            #[cfg(any(target_os = "linux", windows))]
            desktop_settings: settings::DesktopSettings::default(),
            settings_tab: SettingsTab::default(),
            #[cfg(any(target_os = "linux", windows))]
            settings_history: ovenling_ui::History::default(),
            settings_directory: Default::default(),
            licenses: Default::default(),
            recorder: Default::default(),
            workspace_dialog: None,
            hide_workspace_name: workspace_catalog::hidden(path),
            library_dialog: None,
            embed_page: None,
            move_page: None,
            move_block: None,
            pending_open: None,
            links: None,
            graph_open: false,
            automation_manager: None,
            record_layout: None,
            automation_minute: None,
        };
        if state.workspace != *state.saved {
            state.mark_dirty();
            state.flush();
        }
        state.remember_workspace();
        Ok(state)
    }

    fn remember_workspace(&mut self) {
        if let Err(e) = workspace_catalog::remember(
            self.store.path(),
            self.workspace.name(),
            self.hide_workspace_name,
        ) {
            self.status = Some(Notice::error(
                "Could not update the workspace list",
                e.to_string(),
            ));
        }
    }

    fn mark_dirty(&mut self) {
        self.search_cache = Default::default();
        if let Some(search) = &mut self.search {
            search.invalidate();
        }
        self.dirty_note = None;
        for tab in &mut self.tabs.items {
            tab.databases.invalidate_queries();
            tab.editor.invalidate_page();
        }
        if let Some(picker) = &mut self.move_page {
            picker.invalidate();
        }
        self.draft = None;
        self.sidebar_tree = None;
        self.pdf_index.invalidate();
        self.links = None;
        self.reminders.minute = None;
        if let Some(tasks) = &mut self.tasks {
            tasks.invalidate();
        }
        self.schedule_save();
    }

    fn schedule_save(&mut self) {
        self.search_cache.invalidate_blocks();
        self.ai.invalidate_cards();
        if let Some(writer) = &mut self.writer {
            writer.edited();
        }
        let now = Instant::now();
        self.dirty = Some((self.dirty.map_or(now, |(first, _)| first), now));
    }

    fn after_save(&mut self) {
        self.search_cache.invalidate_blocks();
        if self.dirty.is_none() {
            self.dirty_note = None;
        }
        if let Some(index) = &self.links {
            index.rebase(&self.saved);
        }
        self.save_error = None;
        #[cfg(target_os = "android")]
        self.refresh_android_reminders();
        if let Some(search) = &mut self.search {
            search.invalidate();
        }
    }

    fn flush(&mut self) -> bool {
        if !self.complete_save(true) {
            return false;
        }
        let session = self.tabs.session();
        if self.dirty.is_none() && self.recent_page == self.saved_page && self.saved_tabs == session
        {
            return true;
        }
        let encoded = serde_json::to_string(&session).expect("tab session can be serialized");
        match self.store.save_with_session(
            &self.saved,
            &self.workspace,
            self.recent_page,
            Some(&encoded),
        ) {
            Ok(()) => {
                self.saved_tabs = session;
                if self.saved.name() != self.workspace.name() {
                    self.remember_workspace();
                }
                if let Some(draft) = self.draft.take().filter(|w| **w == self.workspace) {
                    self.saved = draft;
                } else if self.workspace != *self.saved {
                    self.saved = self.workspace.clone().into();
                }
                self.saved_page = self.recent_page;
                self.dirty = None;
                self.after_save();
                true
            }
            Err(error) => {
                self.save_error = Some(Notice::unsaved(format!("{error:#}")));
                false
            }
        }
    }

    fn position(&self) -> Position {
        Position {
            tab: self.tabs.active,
            route: self.route(),
            recent_page: self.recent_page,
            selection: self.tabs.current().editor.selection(),
        }
    }

    fn snapshot(&mut self) -> Snapshot {
        let mut base = self.draft.take().unwrap_or_else(|| self.saved.clone());
        if *base != self.workspace {
            // External updates (e.g. a completed bookmark) and undo can arrive
            // between input events, independently of the normal editing pass.
            base = self.workspace.clone().into();
        }
        Snapshot {
            position: self.position(),
            workspace: base,
        }
    }

    fn restore_position(&mut self, snapshot: Position) {
        self.tabs.reconcile(&self.workspace);
        if self.tabs.items.iter().any(|tab| tab.id == snapshot.tab) {
            self.tabs.activate(snapshot.tab);
        } else {
            self.tabs.open(snapshot.route);
        }
        let tab = self.tabs.current_mut();
        tab.visit(snapshot.route.valid_or_empty(&self.workspace));
        if let Some(selection) = snapshot.selection
            && let Route::Page(id) = tab.route
            && let Some(page) = self.workspace.pages.get(&id)
        {
            tab.reveal_node(page, selection.focus.block);
        }
        tab.editor.restore_selection(snapshot.selection);
        self.recent_page = snapshot.recent_page;
        self.last_typing = None;
        self.mark_dirty();
    }

    fn history(&mut self, redo: bool) {
        let candidate = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        };
        if let Some(mut candidate) = candidate {
            let position = self.position();
            let target = candidate.swap(&mut self.workspace, position);
            if redo {
                self.undo.push_back(candidate);
            } else {
                self.redo.push(candidate);
            }
            self.restore_position(target);
        }
    }

    fn navigate(&mut self, route: Route) {
        self.mobile_sheet = None;
        if self.route() == route || !self.visible_route(route) {
            return;
        }
        let tab = self.tabs.current_mut();
        if !cfg!(target_os = "android") {
            tab.back.push(tab.route);
        }
        tab.forward.clear();
        self.set_route(route);
    }

    fn set_route(&mut self, route: Route) {
        self.tabs.current_mut().visit(route);
        self.last_typing = None;
        if let Route::Page(id) = route {
            self.recent_page = Some(id);
            for ancestor in self.workspace.ancestors(id) {
                self.collapsed.remove(&ancestor);
            }
        }
    }

    fn visible_route(&self, route: Route) -> bool {
        route.valid_or_empty(&self.workspace) == route
    }

    fn route(&self) -> Route {
        self.tabs.current().route
    }

    fn add_page(&mut self, parent: Option<Id>) {
        let id = self.workspace.add_page("", parent);
        if let Some(parent) = parent {
            self.collapsed.remove(&parent);
        }
        self.navigate(Route::Page(id));
        self.tabs.current_mut().focus_title = Some(id);
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let maximum = (ui.available_width() - 345.0).clamp(180.0, 340.0);
        let inset = egui::Margin::symmetric(
            if maximum >= 276. { 16 } else { 12 },
            if sidebar::short(ui) { 9 } else { 14 },
        );
        egui::Panel::left("navigation")
            .default_size(maximum)
            .size_range(180.0..=(ui.available_width() - 345.).clamp(180., 560.))
            .resizable(true)
            .frame(theme::sidebar_frame().inner_margin(inset))
            .show(ui, |ui| {
                theme::background(ui, ui.max_rect() + inset, theme::Region::Sidebar, |ui| {
                    self.sidebar_body(ui)
                });
            });
    }

    fn sidebar_body(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 2.;
        let landscape = theme::phone(ui.ctx()) && ui.available_width() >= 504.;
        let compact = ui.available_width() < if theme::touch(ui.ctx()) { 250. } else { 198. };
        let top = ui.cursor().top();
        let branded = self.sidebar_shows_brand(ui);
        self.sidebar_heading(ui, compact, branded);
        theme::shade_rows(ui, top);

        let extra =
            f32::from(self.store.credentials().is_some()) + f32::from(self.lan.show_in_sidebar());
        let library_rows = 1. + extra;
        let workspace_rows = if theme::android(ui.ctx()) { 1. } else { 2. };
        let footer_rows = if landscape {
            library_rows.max(workspace_rows)
        } else {
            library_rows + workspace_rows
        };
        let gap = ui.spacing().item_spacing.y;
        let row = sidebar::row_height(ui);
        let footer = sidebar::section_space(ui) + gap + footer_rows * (row + gap);
        // A keyboard or large interface scale can leave too little room to
        // swipe. In that case put the footer at the end of the same list.
        let available = ui.available_height();
        let pin_footer = available - footer >= 2. * row;
        egui::ScrollArea::vertical()
            .id_salt("sidebar-navigation")
            .min_scrolled_height(0.)
            .max_height(if pin_footer {
                available - footer
            } else {
                available
            })
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if landscape {
                    // Both columns travel together, even for a swipe on a shortcut.
                    ui.columns(2, |cols| {
                        self.sidebar_shortcuts(&mut cols[0], false, branded);
                        if !pin_footer {
                            self.sidebar_footer(&mut cols[0], false);
                        }
                        self.sidebar_pages(&mut cols[1], true);
                    });
                } else {
                    self.sidebar_shortcuts(ui, compact, branded);
                    self.sidebar_pages(ui, pin_footer);
                    if !pin_footer {
                        self.sidebar_footer(ui, false);
                    }
                }
            });
        if pin_footer {
            self.sidebar_footer(ui, landscape);
        }
    }

    fn sidebar_footer(&mut self, ui: &mut Ui, landscape: bool) {
        let top = ui.cursor().top();
        ui.add(egui::Separator::default().spacing(sidebar::section_space(ui)));
        if landscape {
            ui.columns(2, |cols| {
                self.sidebar_library_tools(&mut cols[0]);
                self.sidebar_workspace_tools(&mut cols[1]);
            });
        } else {
            self.sidebar_library_tools(ui);
            self.sidebar_workspace_tools(ui);
        }
        theme::shade_rows(ui, top);
    }

    fn sidebar_library_tools(&mut self, ui: &mut Ui) {
        self.lan_sidebar_row(ui);
        if ui
            .add(nav_button(
                ui,
                "Templates",
                theme::icon(ui, Icon::Template, 17.0).tint(theme::palette().muted),
                self.library_dialog
                    .as_ref()
                    .is_some_and(|d| d.is_template()),
                None,
            ))
            .clicked()
        {
            self.open_templates(None);
        }
        if self.store.credentials().is_some()
            && ui
                .add(nav_button(
                    ui,
                    Action::LockWorkspace.label(),
                    theme::icon(ui, Action::LockWorkspace.icon(), 17.).tint(theme::palette().muted),
                    false,
                    None,
                ))
                .accessible_name("Lock workspace")
                .on_hover_text(shortcuts::hint(
                    ui.ctx(),
                    Action::LockWorkspace,
                    "Lock workspace",
                ))
                .clicked()
        {
            self.protection.request_lock(ui.ctx());
        }
    }

    fn sidebar_workspace_tools(&mut self, ui: &mut Ui) {
        if ui
            .add(nav_button(
                ui,
                "Trash",
                theme::icon(ui, Icon::Trash2, 17.0).tint(if self.route() == Route::Trash {
                    theme::palette().accent
                } else {
                    theme::palette().muted
                }),
                self.route() == Route::Trash,
                None,
            ))
            .clicked()
        {
            self.navigate(Route::Trash);
        }
        if theme::android(ui.ctx()) {
            return;
        }
        if ui
            .add(nav_button(
                ui,
                "Settings",
                theme::icon(ui, Icon::Settings, 17.0).tint(theme::palette().muted),
                self.workspace_dialog.is_some(),
                None,
            ))
            .accessible_name("Settings")
            .clicked()
        {
            egui::Popup::close_all(ui.ctx());
            self.show_settings(SettingsTab::Workspace);
        }
    }

    fn sidebar_shows_brand(&self, _ui: &Ui) -> bool {
        #[cfg(any(target_os = "linux", windows))]
        if self.mobile_sheet != Some(mobile::Sheet::Pages) && !theme::phone(_ui.ctx()) {
            use preferences::SidebarBrand;
            return match self.preferences.sidebar_brand {
                SidebarBrand::Auto => !self.desktop.titled,
                SidebarBrand::Show => true,
                SidebarBrand::Hide => false,
            };
        }
        true
    }

    fn sidebar_heading(&mut self, ui: &mut Ui, compact: bool, branded: bool) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = if compact { 3.0 } else { 9.0 };
            if theme::touch(ui.ctx()) {
                ui.set_height(44.);
            }
            if compact {
                ui.spacing_mut().button_padding.x = 4.;
            }
            if branded {
                ui.add(theme::logo(ui, if compact { 21.0 } else { 30.0 }));
                ui.label(RichText::new("Parchment").font(bold(if compact { 13.0 } else { 18.0 })));
            } else if self.sidebar_action_visible(Action::Search) {
                let size = if theme::touch(ui.ctx()) { 44. } else { 28. };
                let width = ui.available_width() - 2. * (size + ui.spacing().item_spacing.x);
                self.sidebar_search(ui, width);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let drawer = self.mobile_sheet == Some(mobile::Sheet::Pages);
                if drawer && icon_button(ui, Icon::X, "Close pages").clicked() {
                    self.mobile_sheet = None;
                }
                if icon_button(ui, Icon::Glyph("waypoints"), "Page graph").clicked() {
                    self.graph_open = true;
                }
                if !drawer && icon_button(ui, Icon::ChevronsLeft, "Collapse sidebar").clicked() {
                    self.sidebar_visible = Some(false);
                }
            });
        });
    }

    fn sidebar_shortcuts(&mut self, ui: &mut Ui, compact: bool, branded: bool) {
        let start = ui.cursor().top();
        let search = branded && self.sidebar_action_visible(Action::Search);
        let has_actions = sidebar::ACTIONS
            .iter()
            .any(|(action, _)| *action != Action::Search && self.sidebar_action_visible(*action));
        if search {
            ui.add_space(if sidebar::short(ui) { 9. } else { 14. });
            self.sidebar_search(ui, ui.available_width());
        }
        if has_actions {
            ui.add_space(if !search {
                6.
            } else if sidebar::short(ui) {
                5.
            } else {
                8.
            });
            self.sidebar_actions(ui, compact);
        }
        ui.add_space(sidebar::section_space(ui) - 4.);
        theme::shade_rows(ui, start);
    }

    fn sidebar_search(&mut self, ui: &mut Ui, width: f32) {
        let short = sidebar::short(ui);
        let search = Button::new((
            theme::icon(ui, Icon::Search, 17.0).tint(theme::palette().glyph),
            RichText::new("Search").size(14.5),
        ))
        .gap(10.0)
        .fill(theme::palette().paper)
        .stroke(egui::Stroke::new(1.0, theme::palette().line))
        .corner_radius(8);
        let binding = self.preferences.bindings.label(Action::Search);
        let search = if theme::touch(ui.ctx())
            || width < 170.
            || binding.is_empty()
            || (binding.len() > 9 && width < 226.)
        {
            search.right_text(())
        } else {
            let width = 12.0 + 7.0 * binding.chars().count() as f32;
            search.right_text(egui::Atom::paint(
                egui::vec2(width, 20.0),
                move |ui, args| {
                    ui.painter().rect(
                        args.rect,
                        5.0,
                        theme::palette().surface,
                        egui::Stroke::new(1.0, theme::palette().line),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        args.rect.center(),
                        egui::Align2::CENTER_CENTER,
                        &binding,
                        egui::FontId::proportional(12.0),
                        theme::palette().muted,
                    );
                },
            ))
        };
        if ui
            .add_sized(
                [
                    width,
                    sidebar::row_height(ui).max(if short { 34. } else { 38. }),
                ],
                search,
            )
            .accessible_name("Search pages")
            .on_hover_text(shortcuts::hint(
                ui.ctx(),
                Action::Search,
                "Search workspace",
            ))
            .clicked()
        {
            self.start_search(ui.ctx());
        }
    }

    fn sidebar_pages(&mut self, ui: &mut Ui, fill: bool) {
        let start = ui.cursor().top();
        self.favorites(ui);
        let heading = ui
            .horizontal(|ui| {
                if theme::touch(ui.ctx()) {
                    ui.set_height(44.);
                }
                let switch = Button::new((
                    RichText::new(self.workspace.name())
                        .font(bold(14.))
                        .color(theme::palette().nav_text),
                    theme::icon(ui, Icon::ChevronDown, 14.).tint(theme::palette().muted),
                ))
                .gap(6.)
                .frame_when_inactive(false)
                .truncate();
                let width = (ui.available_width() - 54.).max(20.);
                let height = if theme::touch(ui.ctx()) { 44. } else { 28. };
                if ui
                    .allocate_ui(egui::vec2(width, height), |ui| ui.add(switch))
                    .inner
                    .accessible_name("Switch workspace")
                    .on_hover_text(format!("{} · Switch workspace", self.workspace.name()))
                    .clicked()
                {
                    self.mobile_sheet = None;
                    self.start_file_dialog(FileAction::Open);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    menu::trigger(chrome_button(ui, Icon::Plus))
                        .ui(ui, |ui| {
                            if menu::action(ui, Icon::FilePlus, "New page").clicked() {
                                self.add_page(None);
                                ui.close();
                            }
                            if menu::action(ui, mind_map::ICON, "New mind map").clicked() {
                                self.add_mind_map(None);
                                ui.close();
                            }
                            if menu::action(ui, Icon::Table, "New database").clicked() {
                                self.new_database();
                                ui.close();
                            }
                            if menu::action(ui, Icon::Template, "From template…").clicked() {
                                self.open_templates(None);
                                ui.close();
                            }
                            ui.separator();
                            self.import_actions(ui);
                        })
                        .0
                        .accessible_name("Add to workspace")
                        .on_hover_text("Add to workspace");
                });
            })
            .response
            .rect;
        ui.add_space(3.);

        theme::shade_rows(ui, start);
        self.show_tree(ui, heading, fill);
    }

    fn sidebar_items(
        &mut self,
        ui: &mut Ui,
        items: &[sidebar::Entry],
        rows: &mut Vec<sidebar_drag::Row>,
    ) {
        for entry in items {
            let item = &entry.item;
            let depth = entry.depth;
            let folder = entry.folder;
            ui.push_id(item.id, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let indent = sidebar::indent(depth, ui.available_width());
                    ui.add_space(indent);
                    let selected = match item.route {
                        Route::Collection(id) => self.route().collection() == Some(id),
                        route => self.route() == route,
                    };
                    let closed = self.collapsed.contains(&item.id);
                    let disclosure = folder.then_some(if closed {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    });
                    let fallback = if matches!(item.route, Route::Collection(_)) {
                        Icon::Table
                    } else {
                        Icon::FileText
                    };
                    let icon = page_icons::image(
                        ui,
                        item.icon.as_deref(),
                        fallback,
                        17.0,
                        if selected {
                            theme::palette().ink
                        } else {
                            theme::palette().glyph
                        },
                    );
                    let touch = theme::touch(ui.ctx());
                    let button = self
                        .sidebar_motion
                        .button(
                            ui,
                            item.id,
                            nav_button(ui, &item.title, icon, selected, disclosure).sense(
                                if touch {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::click_and_drag()
                                },
                            ),
                        )
                        .accessible_name(format!("Open {}", item.title))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if !touch
                        && button.hovered()
                        && let Route::Page(id) = item.route
                    {
                        let links = self.links.get_or_insert_with(|| {
                            std::sync::Arc::new(links::Index::new(&self.workspace, &self.saved))
                        });
                        if let Some(page) = links.names.iter().find(|p| p.id == id) {
                            page.preview(&button, None);
                        }
                    }
                    rows.push(sidebar_drag::Row::register(&button, item, depth));
                    if let Route::Page(id) = item.route {
                        crate::editor::block_drag::page_target(ui, &button, &self.workspace, id);
                    }
                    // The chevron toggles the tree without opening the page.
                    let toggle = folder
                        && button.clicked_by(egui::PointerButton::Primary)
                        && button
                            .interact_pointer_pos()
                            .is_some_and(|p| p.x >= button.rect.right() - sidebar::row_height(ui));
                    let keyboard = folder
                        && button.has_focus()
                        && ui.input_mut(|i| {
                            i.consume_key(
                                Modifiers::NONE,
                                if closed {
                                    Key::ArrowRight
                                } else {
                                    Key::ArrowLeft
                                },
                            )
                        });
                    if toggle || keyboard {
                        if closed {
                            self.collapsed.remove(&item.id);
                        } else {
                            self.collapsed.insert(item.id);
                        }
                    } else if menu::new_tab_click(&button) {
                        self.collapsed.remove(&item.id);
                        self.queue_page_open(item.route, menu::PageOpen::NewTab, None);
                    } else if button.clicked() {
                        // Expand even when navigation to the current page is a no-op.
                        self.collapsed.remove(&item.id);
                        self.navigate(item.route);
                    }
                    menu::context(&button).show(|ui| {
                        menu::bounded(ui, |ui| {
                            if let Some(destination) = menu::page_actions(ui) {
                                self.queue_page_open(item.route, destination, None);
                            }
                            ui.separator();
                            match item.route {
                                Route::Collection(id) => self.collection_options(ui, id),
                                Route::Page(id) => self.page_menu(ui, id, None),
                                _ => {}
                            }
                        })
                    });
                });
            });
        }
    }

    fn collection_options(&mut self, ui: &mut Ui, id: Id) {
        if theme::phone(ui.ctx()) {
            self.favorite_action(ui, id);
        }
        let Some(database) = self.workspace.collections.get_mut(&id) else {
            return;
        };
        menu::form_submenu(ui, Icon::Pencil, "Rename", |ui| {
            let name = ui
                .add(
                    TextEdit::singleline(&mut database.name)
                        .desired_width(230.0)
                        .hint_text("Untitled database"),
                )
                .accessible_name("Database name");
            if name.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                ui.close();
            }
        });
        page_icons::submenu(ui, &mut database.icon, Target::DatabaseIcon(id));
        let parent = database.parent;
        self.layout_item(ui, id);
        if menu::action(ui, Icon::Glyph("zap"), "Automations").clicked() {
            self.automation_manager = Some(automations::Manager::new(id));
            ui.close();
        }
        self.database_files(ui, id);
        menu::submenu(ui, Icon::FolderInput, "Move to", |ui| {
            let hidden = self.workspace.hidden_pages();
            let members: BTreeSet<_> = self
                .workspace
                .collections
                .values()
                .flat_map(|db| db.records.keys().copied())
                .collect();
            let mut targets: Vec<_> = self
                .workspace
                .pages
                .values()
                .filter(|page| !hidden.contains(&page.id) && !members.contains(&page.id))
                .map(|page| (Some(page.id), page.display_title().to_owned()))
                .collect();
            targets.sort_by_cached_key(|(id, title)| (title.to_lowercase(), *id));
            targets.insert(0, (None, "Workspace root".to_owned()));
            egui::ScrollArea::vertical()
                .max_height(310.0)
                .show(ui, |ui| {
                    for (target, name) in targets {
                        if menu::choice(ui, parent == target, &name).clicked() {
                            self.workspace.collections.get_mut(&id).unwrap().parent = target;
                            if let Some(page) = target {
                                self.collapsed.remove(&page);
                                for ancestor in self.workspace.ancestors(page) {
                                    self.collapsed.remove(&ancestor);
                                }
                            }
                            ui.close();
                        }
                    }
                });
        });
        self.manage_item(ui, id);
        ui.separator();
        if menu::danger(ui, Icon::Trash2, "Move to Trash").clicked() {
            self.move_to_trash(id);
            ui.close();
        }
    }

    fn topbar(&mut self, ui: &mut Ui) {
        let touch = theme::touch(ui.ctx());
        let height = if touch { 44.0 } else { 30.0 };
        let phone = theme::phone(ui.ctx());
        egui::Panel::top("toolbar")
            .exact_size(height + 6.)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::palette().paper)
                    .inner_margin(egui::Margin::symmetric(if phone { 5 } else { 9 }, 3)),
            )
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), height),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if phone {
                            return self.phone_header(ui);
                        }
                        if touch {
                            ui.spacing_mut().item_spacing.x = 2.;
                        }
                        self.reminder_button(ui);
                        self.chat_panel_button(ui);
                        if let Some(collection) = self.route().collection() {
                            menu::trigger(chrome_button(ui, Icon::Ellipsis))
                                .ui(ui, |ui| {
                                    menu::bounded(ui, |ui| {
                                        if let Route::Record { page, .. } = self.route() {
                                            menu::submenu(
                                                ui,
                                                Icon::FileText,
                                                "Record options",
                                                |ui| self.page_menu(ui, page, Some(collection)),
                                            );
                                            ui.separator();
                                        }
                                        self.collection_options(ui, collection);
                                    })
                                })
                                .0
                                .accessible_name("Database options")
                                .on_hover_text("Database options");
                            self.inspector_toggle(ui, collection);
                            self.favorite_button(ui, collection);
                        } else if let Route::Page(page) = self.route() {
                            self.page_options(ui, page);
                            self.favorite_button(ui, page);
                        }
                        if let Route::Page(id) | Route::Record { page: id, .. } = self.route()
                            && let Some(page) = self.workspace.pages.get_mut(&id)
                            && page.locked
                            && icon_button(ui, Icon::Glyph("lock"), "Unlock page").clicked()
                        {
                            page.locked = false;
                        }
                        if let Some(doc) = &self.documents {
                            ui.spinner().on_hover_text(doc.title());
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            self.navigation_buttons(ui);
                            ui.add_space(5.0);
                            self.breadcrumbs(ui);
                        });
                    },
                );
            });
    }

    fn breadcrumbs(&mut self, ui: &mut Ui) {
        let (mut parents, name) = match self.route() {
            Route::Page(id) if self.workspace.pages.contains_key(&id) => (
                self.workspace.ancestors(id),
                self.workspace.pages[&id].display_title().to_owned(),
            ),
            Route::Collection(id) | Route::Record { collection: id, .. } => {
                let db = &self.workspace.collections[&id];
                let parent = db.parent.filter(|&id| !self.workspace.is_hidden(id));
                (parent.into_iter().collect(), database_title(db))
            }
            Route::Trash => (Vec::new(), "Trash".to_owned()),
            Route::Chats => (Vec::new(), "AI chat".to_owned()),
            _ => return,
        };
        let available = ui.available_width();
        parents.truncate(if available > 500.0 { 2 } else { 1 });
        if available >= 205.0 {
            let max_parent_width = (available - 108.0) / parents.len().max(1) as f32;
            for &ancestor in parents.iter().rev() {
                let title = self.workspace.pages[&ancestor].display_title();
                let width = ui
                    .painter()
                    .layout_no_wrap(
                        title.to_owned(),
                        egui::FontId::proportional(14.5),
                        theme::palette().muted,
                    )
                    .size()
                    .x;
                let button = ui.add_sized(
                    [max_parent_width.min(width + 11.0), 28.0],
                    Button::new((
                        RichText::new(title)
                            .color(theme::palette().muted)
                            .size(14.5),
                        egui::Atom::grow(),
                    ))
                    .frame(false)
                    .truncate(),
                );
                if let Some(destination) = menu::page_shortcut(&button) {
                    self.queue_page_open(Route::Page(ancestor), destination, None);
                } else if button.clicked() {
                    self.navigate(Route::Page(ancestor));
                }
                ui.label(
                    RichText::new("/")
                        .size(14.0)
                        .color(theme::palette().control_outline),
                );
            }
        }
        if ui.available_width() > 20.0 {
            ui.add(egui::Label::new(RichText::new(&name).font(bold(14.5))).truncate())
                .on_hover_text(name);
        }
    }

    fn inspector_toggle(&mut self, ui: &mut Ui, collection: Id) {
        let open = matches!(self.route(), Route::Record { .. });
        let label = if open {
            "Close record panel"
        } else {
            "Open record panel"
        };
        let button = chrome_button(ui, theme::Icon::PanelRight)
            .min_size(egui::vec2(37.0, 29.0))
            .selected(open);
        let button = if open {
            button.fill(theme::palette().tint)
        } else {
            button
        };
        if ui
            .add(button)
            .accessible_name(label)
            .on_hover_text(label)
            .clicked()
        {
            let key = egui::Id::unique(("recent-record", self.tabs.current().id, collection));
            if let Route::Record { page, .. } = self.route() {
                ui.data_mut(|data| data.insert_temp(key, page));
                self.navigate(Route::Collection(collection));
            } else if let Some(page) = ui
                .data(|data| data.get_temp::<Id>(key))
                .filter(|id| {
                    self.workspace.collections[&collection]
                        .records
                        .contains_key(id)
                        && !self.workspace.is_hidden(*id)
                })
                .or_else(|| {
                    self.tabs
                        .current()
                        .databases
                        .first_record(&self.workspace, collection)
                })
            {
                self.navigate(Route::Record { collection, page });
            }
        }
    }

    fn page_options(&mut self, ui: &mut Ui, page: Id) {
        menu::trigger(chrome_button(ui, Icon::Ellipsis))
            .ui(ui, |ui| {
                menu::bounded(ui, |ui| self.page_menu(ui, page, None))
            })
            .0
            .accessible_name("Page options")
            .on_hover_text("Page options");
    }

    fn page_menu(&mut self, ui: &mut Ui, page: Id, collection: Option<Id>) {
        let Some(locked) = self.workspace.pages.get(&page).map(|page| page.locked) else {
            return;
        };
        if theme::phone(ui.ctx()) {
            self.favorite_action(ui, page);
        }
        if menu::action(ui, Icon::Search, "Find in page").clicked() {
            if !matches!(self.route(), Route::Page(p) | Route::Record {page:p,..} if p == page) {
                self.navigate(Route::Page(page));
            }
            self.tabs.current_mut().editor.open_find(false);
            ui.close();
        }
        self.page_files(ui, page);
        self.ai_page_menu(ui, page);
        if let Some(id) = collection.or_else(|| {
            self.workspace
                .collections
                .values()
                .find(|db| db.records.contains_key(&page))
                .map(|db| db.id)
        }) {
            self.layout_item(ui, id);
        }
        if menu::action(ui, Icon::Glyph("file-clock"), "Page history…").clicked() {
            ui.close();
            self.open_history(page);
        }
        let (icon, label) = if locked {
            ("lock-open", "Unlock page")
        } else {
            ("lock", "Lock page")
        };
        if menu::action(ui, Icon::Glyph(icon), label)
            .on_hover_text("Protect the title, icon, cover and page content")
            .clicked()
        {
            self.workspace.pages.get_mut(&page).unwrap().locked = !locked;
            ui.close();
        }
        ui.separator();
        if !locked && let Some(page) = self.workspace.pages.get_mut(&page) {
            page_icons::submenu(ui, &mut page.icon, Target::PageIcon(page.id));
            if page.mind_map.is_none() {
                self.tabs.current_mut().cover.menu(ui, page);
            }
            ui.separator();
        }
        if collection.is_some() {
            if let Some(destination) = menu::page_actions(ui) {
                self.queue_page_open(Route::Page(page), destination, None);
            }
            if menu::action(ui, Icon::ExternalLink, "Open as full page").clicked() {
                self.navigate(Route::Page(page));
                ui.close();
            }
        } else if !locked
            && let Some(page) = self.workspace.pages.get_mut(&page)
            && page.mind_map.is_none()
        {
            let label = if page.wide {
                "Use writing width"
            } else {
                "Use full width"
            };
            if menu::action(ui, Icon::Maximize2, label).clicked() {
                page.wide = !page.wide;
                ui.close();
            }
        }
        // Children of database records may have no row in the sidebar.
        let mut children: Vec<_> = self
            .workspace
            .pages
            .values()
            .filter(|child| child.parent == Some(page) && !self.workspace.is_hidden(child.id))
            .map(|child| (child.position, child.display_title().to_owned(), child.id))
            .collect();
        if !children.is_empty() {
            children
                .sort_by_cached_key(|(position, name, id)| (*position, name.to_lowercase(), *id));
            menu::submenu(ui, Icon::Folder, "Subpages", |ui| {
                for (_, title, id) in children {
                    if ui
                        .push_id(id, |ui| menu::action(ui, Icon::FileText, &title))
                        .inner
                        .clicked()
                    {
                        self.navigate(Route::Page(id));
                        ui.close();
                    }
                }
            });
        }
        if locked {
            self.manage_item(ui, page);
            return;
        }
        if menu::action(ui, Icon::FilePlus, "Add subpage").clicked() {
            self.add_page(Some(page));
            ui.close();
        }
        if menu::action(ui, mind_map::ICON, "Add mind map").clicked() {
            self.add_mind_map(Some(page));
            ui.close();
        }
        if menu::enabled_action(
            ui,
            self.workspace.can_detach(page),
            Icon::FolderInput,
            "Move page…",
        )
        .on_disabled_hover_text("Unlock the parent page to move this subpage link.")
        .clicked()
        {
            self.move_page = Some(page_move::MovePage::open(ui.ctx(), page));
            ui.close();
        }
        self.manage_item(ui, page);
        ui.separator();
        if menu::danger(ui, Icon::Trash2, "Move to Trash").clicked() {
            self.move_to_trash(page);
            ui.close();
        }
    }

    fn sidebar_shown(&self, ctx: &egui::Context) -> bool {
        if theme::phone(ctx) {
            return self.mobile_sheet == Some(mobile::Sheet::Pages);
        }
        self.sidebar_visible
            .unwrap_or_else(|| ctx.content_rect().width() >= 880.0)
    }

    fn inspector_width(ui: &Ui) -> Option<f32> {
        let available = ui.available_width();
        (!theme::phone(ui.ctx()) && available >= 710.).then(|| (available - 365.).min(640.))
    }

    fn content(&mut self, ui: &mut Ui) {
        match self.route() {
            Route::Page(page) => self.page(ui, page, PagePlacement::Full),
            Route::Collection(collection) => {
                self.collection(ui, collection, None);
            }
            Route::Record { collection, page } => {
                if theme::phone(ui.ctx()) {
                    self.page(ui, page, PagePlacement::Inspector);
                } else if let Some(width) = Self::inspector_width(ui) {
                    let pane = egui::Panel::right("record-inspector")
                        .default_size(width)
                        .size_range(320.0..=(ui.available_width() - 320.).min(900.))
                        .resizable(true)
                        .show_separator_line(false)
                        .frame(egui::Frame::new().fill(theme::palette().inspector))
                        .show(ui, |ui| self.record_pane(ui, collection, page));
                    ui.data_mut(|data| {
                        data.insert_temp(
                            egui::Id::unique("record-width"),
                            pane.response.rect.width(),
                        )
                    });
                    let left = pane.response.rect.left();
                    ui.painter().vline(
                        left,
                        pane.response.rect.y_range(),
                        egui::Stroke::new(1.0, theme::palette().line),
                    );
                    let selected = match self.route() {
                        Route::Record {
                            collection: current,
                            page,
                        } if current == collection => Some(page),
                        _ => None,
                    };
                    if self.route().collection() == Some(collection) {
                        self.collection(ui, collection, selected);
                    }
                } else {
                    self.record_pane(ui, collection, page);
                }
            }
            Route::Trash => self.trash(ui),
            Route::Chats => self.ai_chat_page(ui),
            Route::Empty => self.new_tab_page(ui),
        }
    }

    fn collection(&mut self, ui: &mut Ui, collection: Id, selected: Option<Id>) {
        egui::Frame::new()
            .inner_margin(
                if ui.available_width() < 460.0 || ui.available_height() < 290.0 {
                    egui::Margin::same(6)
                } else {
                    egui::Margin {
                        left: 18,
                        right: 16,
                        top: 16,
                        bottom: 8,
                    }
                },
            )
            .show(ui, |ui| {
                if let Some(page) = self.tabs.current_mut().databases.show(
                    ui,
                    &mut self.workspace,
                    collection,
                    None,
                    selected,
                ) {
                    self.navigate(Route::Record { collection, page });
                    if self
                        .workspace
                        .pages
                        .get(&page)
                        .is_some_and(|page| page.title.is_empty())
                    {
                        self.tabs.current_mut().focus_title = Some(page);
                    }
                }
            });
    }

    fn close_record(&mut self, collection: Id) {
        let tab = self.tabs.current_mut();
        while tab
            .back
            .last()
            .is_some_and(|route| route.collection() == Some(collection))
        {
            tab.back.pop();
        }
        tab.forward.clear();
        self.set_route(Route::Collection(collection));
    }

    fn record_pane(&mut self, ui: &mut Ui, collection: Id, page: Id) {
        let pane = ui.available_rect_before_wrap();
        theme::background(ui, pane, theme::Region::Inspector, |ui| {
            self.record_body(ui, collection, page)
        });
    }

    fn record_body(&mut self, ui: &mut Ui, collection: Id, page: Id) {
        let pane = ui.available_rect_before_wrap();
        let touch = theme::touch(ui.ctx());
        let controls_width = if touch { 253. } else { 201. };
        let controls_height = if touch { 44. } else { 29. };
        if touch {
            ui.add_space(controls_height + 4.);
        }
        self.page(ui, page, PagePlacement::Inspector);
        let mut controls = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("record-controls", page))
                .max_rect(egui::Rect::from_min_max(
                    pane.right_top() + egui::vec2(-controls_width, if touch { 2. } else { 8. }),
                    pane.right_top()
                        + egui::vec2(-12.0, if touch { 2. + controls_height } else { 37. }),
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        if touch {
            controls.spacing_mut().item_spacing.x = 3.;
        }
        if icon_button(&mut controls, theme::Icon::X, "Close record").clicked() {
            self.close_record(collection);
        }
        if icon_button(&mut controls, Icon::Maximize2, "Open as full page").clicked() {
            self.navigate(Route::Page(page));
        }
        if icon_button(&mut controls, Icon::AppWindow, "Open in new tab").clicked() {
            self.queue_page_open(Route::Page(page), menu::PageOpen::NewTab, None);
        }
        self.favorite_button(&mut controls, page);
        self.chat_panel_button(&mut controls);
        theme::shade_rect(&controls, controls.min_rect());
    }

    fn page(&mut self, ui: &mut Ui, id: Id, placement: PagePlacement) {
        let links = self
            .links
            .get_or_insert_with(|| {
                std::sync::Arc::new(links::Index::new(&self.workspace, &self.saved))
            })
            .clone();
        if self
            .workspace
            .pages
            .get(&id)
            .is_some_and(|p| p.mind_map.is_some())
        {
            self.mind_map_page(ui, id, placement, &links);
            return;
        }
        let Some(source) = self.workspace.pages.get_mut(&id) else {
            return;
        };
        let locked = source.locked;
        let tab = self.tabs.current_mut();
        let is_record = self
            .workspace
            .collections
            .values()
            .any(|db| db.records.contains_key(&id));
        let mut page = tab.begin_page(source, is_record);
        let cached = tab.editor.use_page_cache(id, links.slots.clone());
        // TextEdit may consume the key that accepted a URL before dispatch.
        let editing = !cached
            || ui.input(|i| {
                i.events.iter().any(|e| {
                    !matches!(
                        e,
                        egui::Event::PointerMoved(_)
                            | egui::Event::MouseMoved(_)
                            | egui::Event::MouseWheel { .. }
                    )
                })
            });
        let previous_title = page.title.clone();
        let inspector = placement == PagePlacement::Inspector;
        let appearance = theme::appearance(ui);
        let finding = tab.editor.finding();
        let touch = theme::touch(ui.ctx());
        if finding && inspector && !touch {
            ui.add_space(41.0);
        }
        let find_top = ui.cursor().top();
        tab.editor.find_bar(ui, &mut page);
        if finding {
            theme::shade_rows(ui, find_top);
        }
        let viewport_height = ui.available_height();
        let mut record = None;
        let mut linked_record = None;
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt(("page-scroll", id, placement == PagePlacement::Inspector))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let available = ui.available_width();
                let margin = if available < 440.0 { 21.0 } else { 25.0 };
                let width = if touch && available < 600. {
                    available - 24.
                } else if inspector {
                    available - margin - 20.0
                } else if page.wide {
                    available - 42.0
                } else {
                    (available - 46.0).min(appearance.writing_width())
                };
                ui.horizontal_top(|ui| {
                    ui.add_space(if touch {
                        ((available - width) * 0.5).max(0.)
                    } else if inspector {
                        margin
                    } else {
                        ((available - width) / 2.0 - ui.spacing().item_spacing.x).max(0.0)
                    });
                    ui.vertical(|ui| {
                        ui.set_width(width.max(120.0));
                        if let Some(bytes) = &page.cover {
                            let viewport = viewport_height;
                            let height = if inspector {
                                (viewport * 0.25).clamp(98.0, 196.0)
                            } else {
                                (viewport * 0.32).clamp(120.0, 244.0)
                            };
                            ui.add_space(if finding || touch {
                                8.0
                            } else if inspector {
                                17.0
                            } else {
                                26.0
                            });
                            self.tabs
                                .current_mut()
                                .cover
                                .show(ui, id, bytes, height, locked);
                        } else {
                            ui.add_space(if finding || touch {
                                10.0
                            } else if inspector {
                                38.0
                            } else {
                                28.0
                            });
                        }
                        let header_top = ui.cursor().top();
                        if self.workspace.library.ai_prompt == Some(id) {
                            ui.label(
                                RichText::new("AI system prompt")
                                    .font(bold(13.))
                                    .color(theme::palette().accent),
                            );
                        }
                        let title_font =
                            bold((width * 0.08).clamp(24.0, if inspector { 31.0 } else { 34.0 }));
                        let title = ui
                            .horizontal(|ui| {
                                if page.icon.is_some() {
                                    page_icons::button(
                                        ui,
                                        &mut page,
                                        title_font.size * 0.88,
                                        theme::palette().ink,
                                    );
                                }
                                let mut read_only;
                                let title: &mut dyn egui::TextBuffer = if locked {
                                    read_only = page.title.as_str();
                                    &mut read_only
                                } else {
                                    &mut page.title
                                };
                                let output = theme::title_edit(
                                    ui,
                                    title,
                                    ("title", id),
                                    title_font,
                                    "Untitled",
                                );
                                if page.icon.is_none() && output.galley.rows.len() == 1 {
                                    theme::marks::title(ui, &output);
                                }
                                self.tabs
                                    .current()
                                    .editor
                                    .paint_found_title(ui, id, &output);
                                output.response.response.accessible_name("Page title")
                            })
                            .inner;
                        if self.tabs.current().focus_title == Some(id) {
                            if !locked && !finding {
                                title.request_focus();
                            }
                            self.tabs.current_mut().focus_title = None;
                        }
                        if !locked && title.lost_focus() {
                            self.tabs.current_mut().editor.enter_from_title(ui, &page);
                        }
                        if !locked && page.title != previous_title {
                            self.workspace
                                .pages
                                .get_mut(&id)
                                .expect("visible page")
                                .title
                                .clone_from(&page.title);
                        }
                        ui.add_space(5.0);
                        linked_record = self.tabs.current_mut().databases.record_properties(
                            ui,
                            &mut self.workspace,
                            id,
                        );
                        if inspector {
                            ui.separator();
                            ui.add_space(6.0);
                            ui.spacing_mut().item_spacing.y = 5.0;
                        }
                        let backlink = links.backlinks(ui, id);
                        theme::shade_rows(ui, header_top);
                        let (event, opened) =
                            self.render_document(ui, id, &mut page, inspector, &links);
                        action = backlink.or(event);
                        record = opened;
                        ui.add_space(54.0);
                    });
                });
            });
        if let Some(current) = self.workspace.pages.get(&id) {
            page.title.clone_from(&current.title);
            page.trashed = current.trashed;
            page.wide = current.wide;
        }
        if !locked && (editing || crate::bookmarks::requested(ui.ctx())) {
            self.bookmarks.after_edit(ui.ctx(), &mut page);
        }
        if let Some(current) = self.workspace.pages.get_mut(&id) {
            self.tabs.current_mut().finish_page(current, page);
        }
        self.dispatch_document(ui, id, action, record, linked_record);
    }

    fn render_document(
        &mut self,
        ui: &mut Ui,
        id: Id,
        page: &mut crate::model::Page,
        inspector: bool,
        links: &links::Index,
    ) -> (Option<EditorAction>, Option<Id>) {
        let locked = page.locked;
        let mut record = None;
        let active = self.tabs.current().id == self.tabs.active;
        let tab = self.tabs.current_mut();
        if !locked
            && self.file_drag.as_ref().is_some_and(|(pos, _)| {
                pos.map_or(active, |pos| {
                    ui.clip_rect().contains(pos) && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
                })
            })
        {
            tab.editor.file_drag = self.file_drag.take();
        }
        tab.editor.markdown_on_double_click = self.preferences.markdown_on_double_click;
        let action = tab
            .editor
            .document(ui, page, &links.names, inspector, &mut |ui, slot| {
                let view = match slot {
                    crate::editor::Embedded::Database(view) => view,
                    crate::editor::Embedded::ProgressView(source) => {
                        crate::editor::progress::view_picker(ui, source, &self.workspace);
                        return None;
                    }
                    crate::editor::Embedded::Progress(source) => {
                        crate::editor::progress::database(
                            ui,
                            source,
                            &self.workspace,
                            &mut tab.databases,
                            locked,
                        );
                        return None;
                    }
                    crate::editor::Embedded::Page(target, blocks) => {
                        return mind_map::preview(
                            ui,
                            &self.workspace,
                            &mut tab.databases,
                            id,
                            target,
                            blocks,
                        );
                    }
                    crate::editor::Embedded::Widget(block, anchors, focus) => {
                        use crate::widgets::Kind;
                        let can_interact = !locked
                            || matches!(
                                block.kind,
                                BlockKind::Widget(
                                    Kind::Backlinks
                                        | Kind::Index
                                        | Kind::Query
                                        | Kind::Pdf
                                        | Kind::PdfExcerpt
                                        | Kind::RecordComparison
                                        | Kind::Compare
                                        | Kind::Qr
                                        | Kind::Countdown
                                        | Kind::QuickLog
                                        | Kind::Json
                                        | Kind::Gallery
                                )
                            );
                        return ui
                            .add_enabled_ui(can_interact, |ui| {
                                crate::widgets::show(
                                    ui,
                                    block,
                                    &self.workspace,
                                    id,
                                    anchors,
                                    crate::widgets::Render {
                                        active,
                                        focus,
                                        search: Some(InlineSearch {
                                            store: &self.store,
                                            cache: &mut self.search_cache,
                                        }),
                                    },
                                )
                            })
                            .inner
                            .map(|event| EditorAction::Widget(block.id, event));
                    }
                };
                let collection = self
                    .workspace
                    .collections
                    .values()
                    .find_map(|db| db.views.iter().any(|v| v.id == view).then_some(db.id));
                if collection.is_some_and(|id| self.workspace.is_hidden(id)) {
                    ui.weak("Database in Trash");
                } else if let Some(collection) = collection {
                    record = tab
                        .databases
                        .show(ui, &mut self.workspace, collection, Some(view), None)
                        .or(record);
                } else {
                    ui.label(
                        RichText::new("This database view was removed.")
                            .color(theme::palette().muted),
                    );
                }
                None
            });
        (action, record)
    }

    fn dispatch_document(
        &mut self,
        ui: &mut Ui,
        id: Id,
        action: Option<EditorAction>,
        record: Option<Id>,
        linked_record: Option<Id>,
    ) {
        if let Some(page) = linked_record {
            let route = self
                .workspace
                .collections
                .values()
                .find(|db| db.records.contains_key(&page))
                .map_or(Route::Page(page), |db| Route::Record {
                    collection: db.id,
                    page,
                });
            self.navigate(route);
        } else if let Some(record) = record {
            self.navigate(Route::Page(record));
        }
        match action {
            Some(EditorAction::Duplicate(block)) => self.duplicate_block(id, block),
            Some(EditorAction::MoveTo(block)) => {
                self.move_block = Some(block_move::MoveBlock::new(id, block));
            }
            Some(EditorAction::Widget(block, event)) => {
                self.widget_event(ui.ctx(), id, block, event)
            }
            Some(EditorAction::OpenBlock(block, destination)) => {
                self.follow_block(block, destination)
            }
            Some(EditorAction::OpenPage(page, Some(destination))) => {
                self.queue_page_open(Route::Page(page), destination, None);
            }
            Some(EditorAction::OpenPage(page, None)) => self.navigate(Route::Page(page)),
            Some(EditorAction::OpenDatabase(db, Some(destination))) => {
                self.queue_page_open(Route::Collection(db), destination, None);
            }
            Some(EditorAction::OpenDatabase(db, None)) => self.navigate(Route::Collection(db)),
            Some(EditorAction::OpenUrl(url))
                if url.starts_with("https://") || url.starts_with("http://") =>
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            Some(EditorAction::AddChild) => {
                let page = self.workspace.add_page("", Some(id));
                self.collapsed.remove(&id);
                self.tabs.current_mut().insert_block(
                    self.workspace.pages.get_mut(&id).expect("visible parent"),
                    BlockKind::ChildPage { page },
                );
                self.navigate(Route::Page(page));
                self.tabs.current_mut().focus_title = Some(page);
            }
            Some(EditorAction::AddEmbed) => self.embed_page = Some(id),
            Some(EditorAction::Attachment(request)) => {
                self.transfers.enqueue(self.tabs.current().id, id, request);
            }
            _ => {}
        }
    }

    fn apply_file_action(
        &mut self,
        ctx: &egui::Context,
        dialog: &FileDialog,
        mut credentials: Option<crate::security::Credentials>,
    ) -> Result<()> {
        if dialog.action != FileAction::SaveCopy && !self.flush() {
            bail!("Save the current workspace before continuing.");
        }
        self.writer = None;
        if dialog.action == FileAction::Backup {
            let path = &dialog.destination;
            self.store.backup_to(path)?;
            self.status = Some(Notice::success("Backup saved", path.display().to_string()));
            return Ok(());
        }
        let path = match dialog.action {
            FileAction::Restore => {
                let source = dialog.source.as_ref().context("Choose a file first.")?;
                let destination = dialog.destination.clone();
                Store::restore_with_key(source, &destination, credentials.clone())?;
                destination
            }
            FileAction::SaveCopy => {
                let destination = dialog.destination.clone();
                let session = serde_json::to_string(&self.tabs.session())?;
                credentials = self.store.credentials().map(|(key, id)| (key.clone(), id));
                Store::save_copy_with_key(
                    &destination,
                    &self.workspace,
                    self.recent_page,
                    Some(&session),
                    credentials.clone(),
                )?;
                destination
            }
            _ => {
                let source = dialog.source.as_ref().context("Choose a file first.")?;
                fs::metadata(source).context("The workspace file does not exist")?;
                source.clone()
            }
        };
        if self.desktop.connected_elsewhere(&path) {
            bail!("This workspace is open in another Parchment window.");
        }
        let (store, workspace, last_page, lan) = lan::Lan::checkout(&path, credentials)?;
        let recent = first_page(&workspace, last_page);
        let tabs = store
            .tab_session()?
            .and_then(|data| Tabs::restore(&workspace, &data))
            .unwrap_or_else(|| Tabs::new(recent.map_or(Route::Empty, Route::Page)));
        workspace_paths::remember(self.locator.as_deref(), &path)?;
        self.lan.handoff(&self.store, &self.saved)?;
        self.lan = lan;
        self.reset_ai(ctx);
        self.ai = ai::State::new(&path);
        self.store.forget_media();
        self.store = store;
        self.search_cache = Default::default();
        self.protection = Default::default();
        self.image_picker = images::Picker::default();
        self.transfers = Default::default();
        self.reminders = Default::default();
        self.audio = Default::default();
        self.tasks = None;
        self.journal = None;
        self.capture = None;
        self.bookmarks.clear(ctx);

        self.saved = workspace.clone().into();
        self.draft = None;
        self.workspace = workspace;
        self.recent_page = recent;
        self.saved_page = last_page;
        self.save_error = None;
        self.dirty = None;
        self.dirty_note = None;
        self.tabs = tabs;
        self.saved_tabs = self.tabs.session();
        self.pending_open = None;
        self.links = None;
        self.graph_open = false;
        self.automation_minute = None;
        self.automation_manager = None;
        self.record_layout = None;
        self.move_page = None;
        self.move_block = None;
        self.embed_page = None;
        self.collapsed.clear();
        self.sidebar_tree = None;
        self.sidebar_motion = Default::default();
        self.last_typing = None;
        self.undo.clear();
        self.redo.clear();
        self.search = None;
        self.pdf_index = Default::default();
        self.replace = None;
        self.palette = None;
        self.page_history = None;
        self.documents = None;
        self.queued_command = None;
        self.library_dialog = None;
        self.hide_workspace_name = workspace_catalog::hidden(&path);
        self.status = Some(Notice::success("Workspace opened", self.workspace.name()));
        self.remember_workspace();
        if let Err(e) = self.connect_desktop(ctx) {
            self.status = Some(Notice::error(
                "Desktop integration unavailable",
                e.to_string(),
            ));
        }
        Ok(())
    }

    fn placement_dialogs(&mut self, ctx: &egui::Context) {
        if self
            .embed_page
            .is_some_and(|id| self.workspace.pages.get(&id).is_none_or(|p| p.locked))
        {
            self.embed_page = None;
        }
        if let Some(page) = self.embed_page {
            let mut open = true;
            let mut selected = None;
            dialog::show(
                ctx,
                egui::Id::unique("insert-database-dialog"),
                &mut open,
                "Insert database view",
                Icon::Table,
                420.0,
                |ui| {
                    let mut collections: Vec<_> = self
                        .workspace
                        .collections
                        .values()
                        .filter(|db| !self.workspace.is_hidden(db.id))
                        .collect();
                    if collections.is_empty() {
                        if dialog::primary(ui, "Create database and insert table").clicked() {
                            let collection = Collection::new("Untitled database");
                            selected = collection.views.first().map(|view| view.id);
                            self.workspace.collections.insert(collection.id, collection);
                        }
                        return;
                    }
                    collections.sort_by_cached_key(|db| (db.position, db.name.to_lowercase()));
                    for (index, db) in collections.into_iter().enumerate() {
                        if index > 0 {
                            ui.separator();
                        }
                        dialog::section(ui, &database_title(db));
                        for view in &db.views {
                            let title = if view.name.trim().is_empty() {
                                view.layout.label()
                            } else {
                                &view.name
                            };
                            if ui
                                .push_id(view.id, |ui| {
                                    dialog::row(ui, view_icon(view.layout), title, false)
                                })
                                .inner
                                .clicked()
                            {
                                selected = Some(view.id);
                            }
                        }
                    }
                },
            );
            if let Some(view) = selected
                && let Some(page) = self.workspace.pages.get_mut(&page)
            {
                self.tabs
                    .current_mut()
                    .insert_block(page, BlockKind::DatabaseView { view });
                open = false;
            }
            if !open {
                self.embed_page = None;
            }
        }
        self.move_page_dialog(ctx);
    }
}

impl Drop for Notebook {
    fn drop(&mut self) {
        self.complete_save(true);
        self.writer = None;
        if let Err(error) = self.lan.handoff(&self.store, &self.saved) {
            eprintln!("Parchment: background sync paused. Reopen the workspace to retry. {error}");
        }
        self.store.forget_media();
    }
}

impl App for Notebook {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_desktop(&ctx);
        if self.desktop.compact {
            self.compact_capture(ui);
            return;
        }
        #[cfg(target_os = "linux")]
        self.desktop.update_titlebar(&ctx, frame);
        #[cfg(any(target_os = "linux", windows))]
        self.settings_tray(&ctx);
        #[cfg(windows)]
        {
            self.desktop.titled = true;
        }
        if self.complete_save(false) {
            self.poll_lan(&ctx);
        }
        let previous_preferences = self.preferences.clone();
        self.poll_ai(&ctx);
        if matches!(&self.workspace_dialog, Some(WorkspaceDialog::Settings))
            && self.settings_tab == SettingsTab::Shortcuts
        {
            self.recorder.capture(&ctx, &mut self.preferences.bindings);
        }
        let workspace_modal = self.organizer_open()
            || self.replace.is_some()
            || self.graph_open
            || self.automation_manager.is_some()
            || self.record_layout.is_some()
            || self.workspace_dialog.is_some()
            || self.page_history.is_some()
            || self.palette.is_some()
            || self.library_dialog.is_some()
            || self.move_page.is_some()
            || self.move_block.is_some();
        let local_undo = workspace_modal
            || self.search.is_some()
            || self.ai_composing(&ctx)
            || page_icons::searching(&ctx)
            || crate::editor::uses_local_undo(&ctx)
            || crate::database_ui::uses_local_undo(&ctx);
        let (typing, deleting, had_input, end_typing) = ctx.input(|input| {
            let typing = input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Text(_) | egui::Event::Ime(egui::ImeEvent::Commit(_))
                )
            });
            let deleting = input.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: Key::Delete | Key::Backspace,
                        pressed: true,
                        ..
                    }
                )
            });
            let had_input = input.events.iter().any(|event| match event {
                egui::Event::MouseWheel { .. } => input.pointer.any_down(),
                egui::Event::PointerMoved(_) => input.pointer.any_down(),
                egui::Event::MouseMoved(_) | egui::Event::Key { pressed: false, .. } => false,
                _ => true,
            });
            let end_typing = input.events.iter().any(|event| match event {
                egui::Event::PointerButton { pressed: true, .. } => true,
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    modifiers.command
                        || matches!(
                            key,
                            Key::ArrowDown
                                | Key::ArrowLeft
                                | Key::ArrowRight
                                | Key::ArrowUp
                                | Key::Home
                                | Key::End
                                | Key::Enter
                                | Key::Tab
                                | Key::Escape
                        )
                }
                _ => false,
            });
            (typing, deleting, had_input, end_typing)
        });
        // A palette choice is deferred to the next frame so it follows the
        // same history and focus rules as its keyboard equivalent.
        let mut command = self.queued_command.take().or_else(|| {
            self.take_shortcut(&ctx, local_undo)
                .map(|action| (action, None))
        });
        if let Some((action @ (Action::Undo | Action::Redo), _)) = command {
            self.history(action == Action::Redo);
            command = None;
        }
        let old_route = (self.tabs.active, self.route());
        self.navigation_shortcuts(&ctx);
        let picked = self.image_picker.poll();
        let incoming = self.transfers.poll(&mut self.status);
        self.file_drag = self
            .wayland_drop
            .update(&ctx, frame)
            .map(|(p, paths)| (Some(p), paths))
            .or_else(|| {
                ctx.input_mut(|input| {
                    let files = std::mem::take(&mut input.raw.dropped_files);
                    (!files.is_empty() || !input.raw.hovered_files.is_empty()).then(|| {
                        (
                            input.pointer.hover_pos(),
                            files.into_iter().map(|f| f.path().to_owned()).collect(),
                        )
                    })
                })
            });
        if workspace_modal || self.search.is_some() || ctx.memory(|m| m.top_modal_layer().is_some())
        {
            self.file_drag = None;
        }
        let previews = self.bookmarks.poll(&ctx, &self.workspace);
        for preview in previews.iter().filter(|p| p.is_enrichment()) {
            if preview.apply(&mut self.workspace) {
                // The automatic fetch belongs to the accepted URL edit. Keep
                // later snapshots consistent without adding a second undo step.
                for history in [&mut self.undo.make_contiguous()[..], &mut self.redo[..]] {
                    for snapshot in history.iter_mut().rev() {
                        if !snapshot.enrich(preview) {
                            break;
                        }
                    }
                }
                self.mark_dirty();
            }
        }
        let imported = if !workspace_modal && self.search.is_none() && self.embed_page.is_none() {
            self.poll_document()
        } else {
            None
        };
        let automation_tick = self.automation_tick();
        let importing = imported.is_some();
        let external = automation_tick
            || importing
            || command.is_some()
            || incoming.is_some()
            || picked.is_some()
            || previews.iter().any(|p| !p.is_enrichment());
        let text_before = if (typing || deleting) && !external && !local_undo && !end_typing {
            self.typing_snapshot(&ctx)
        } else {
            None
        };
        let navigation = !local_undo
            && !external
            && self.file_drag.is_none()
            && had_input
            && !typing
            && !deleting
            && self.navigating_body(&ctx);
        let before = (text_before.is_none() && (had_input || external) && !navigation)
            .then(|| self.snapshot());
        if let Some(change) = incoming {
            let tab = change.tab;
            let id = change.page;
            let result = change.apply_to_workspace(&ctx, &mut self.workspace);
            let original_page = matches!(
                self.route(), Route::Page(p) | Route::Record { page: p, .. } if p == id
            );
            match result {
                Ok(Some(block))
                    if self.tabs.active == tab && original_page && self.search.is_none() =>
                {
                    if let Some(page) = self.workspace.pages.get_mut(&id) {
                        self.tabs.current_mut().reveal_block(page, block);
                    }
                }
                Err(error) => {
                    self.status = Some(Notice::error("Couldn’t add attachment", error.to_string()))
                }
                _ => {}
            }
            self.last_typing = None;
        }
        for preview in previews.into_iter().filter(|p| !p.is_enrichment()) {
            preview.apply(&mut self.workspace);
            self.last_typing = None;
        }
        if let Some(change) = picked {
            if let Some((bytes, preview)) = change.apply(&mut self.workspace) {
                self.tabs
                    .current_mut()
                    .cover
                    .cache(ui, bytes, Some(preview));
            }
            self.last_typing = None;
        }
        if let Some(imported) = imported
            && let Err(e) = self.insert_import(imported)
        {
            self.status = Some(Notice::error("Import failed", format!("{e:#}")));
        }
        if let Some((action, focus)) = command {
            self.execute(&ctx, action, focus);
        }
        self.focus_capture(&ctx);
        let was_file_dialog = self.workspace_dialog.is_some();
        self.workbench(ui);
        self.search_cache.finish_queries(&ctx);
        self.ai_float(&ctx);
        if let Err(error) = crate::editor::block_drag::finish(&ctx, &mut self.workspace) {
            self.status = Some(Notice::error("Couldn’t move block", error.to_string()));
        }
        self.placement_dialogs(&ctx);
        self.move_block_dialog(&ctx);
        self.image_picker.show(&ctx, frame);
        if let Some((page, request)) = crate::database_ui::take_file_request(&ctx) {
            self.transfers
                .enqueue(self.tabs.current().id, page, request);
        }
        self.transfers.show(&ctx, frame);
        self.workspace_dialog(&ctx, frame);
        #[cfg(target_os = "linux")]
        self.recorder.recording_window(frame);
        self.show_library_dialog(&ctx);
        if self.search.as_ref().is_some_and(|s| s.opening) {
            self.flush();
        }
        self.search_dialog(&ctx);
        self.pdf_index.show(&ctx);
        self.replace_dialog(&ctx);
        self.command_palette(&ctx);
        self.history_dialog(&ctx);
        self.automation_dialog(&ctx);
        self.layout_editor(&ctx);
        self.show_journal(&ctx);
        self.show_tasks(&ctx);
        self.capture_dialog(&ctx);
        self.column_progress(&ctx);
        self.chat_expanded(&ctx);
        self.ai_permissions(&ctx);
        if self.graph_open {
            let current = match self.route() {
                Route::Page(id) | Route::Record { page: id, .. } => Some(id),
                _ => None,
            };
            let (close, go) = graph::show(&ctx, &self.workspace, current);
            self.graph_open = !close && go.is_none();
            if let Some(page) = go {
                self.navigate(Route::Page(page));
            }
        }
        self.start_document(&ctx, frame);
        if ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::unique("widget-dirty")))
            .unwrap_or(false)
        {
            self.mark_dirty();
        }

        // A shortcut is a distinct edit, even during a rapid typing burst.
        let converted = ctx
            .data_mut(|d| d.remove_temp::<bool>(egui::Id::unique("markdown-converted")))
            .unwrap_or(false);
        let typing = typing && !converted && command.is_none();
        let before = before.filter(|_| {
            !(was_file_dialog && self.workspace_dialog.is_none() && self.workspace == *self.saved)
        });
        let wall_time = chrono::Local::now().naive_local();
        let cells = crate::database_ui::take_cell_changes(&ctx);
        let inline = !external
            && !cells.is_empty()
            && before
                .as_ref()
                .is_some_and(|s| self.only_cells(&s.workspace, &cells));
        if let Some(before) = &before
            && !inline
        {
            self.workspace.reconcile_relations(&before.workspace);
            self.trigger_rules(&before.workspace, automation_tick, wall_time);
        }
        if let Some((position, page)) = text_before {
            self.record_typing(&ctx, position, page, typing);
        } else if let Some(before) = before.filter(|s| {
            if self.workspace == *s.workspace {
                self.draft = Some(s.workspace.clone());
                false
            } else {
                true
            }
        }) {
            let focused = ctx.memory(|memory| memory.focused());
            let now = Instant::now();
            let same_typing = typing
                && !end_typing
                && self.last_typing.is_some_and(|(route, id, then)| {
                    route == before.position.route
                        && Some(id) == focused
                        && now.duration_since(then) < Duration::from_millis(650)
                });
            if inline {
                self.record_cells(before, cells, same_typing, wall_time);
            } else {
                if !self.workspace.library.automations.rules.is_empty() {
                    self.workspace.reconcile_relations(&before.workspace);
                }
                self.workspace.track_edits(&before.workspace, wall_time);
                self.record_edit(before, same_typing);
            }
            self.last_typing = focused.filter(|_| typing).map(|id| (self.route(), id, now));
            self.redo.clear();
        } else if end_typing {
            self.last_typing = None;
        }

        let close = ctx.input(|input| input.viewport().close_requested());
        #[cfg(any(target_os = "linux", windows))]
        let tray_close = std::mem::take(&mut self.desktop_settings.quit);
        #[cfg(not(any(target_os = "linux", windows)))]
        let tray_close = false;
        let close = close || tray_close;
        self.update_preferences(&ctx, &previous_preferences, close);
        self.apply_page_open();
        self.tabs.reconcile(&self.workspace);
        let navigated = (self.tabs.active, self.route()) != old_route;
        if navigated {
            if self.status.as_ref().is_some_and(Notice::is_step) {
                self.status = None;
            }
            self.last_typing = None;
            if let Route::Page(page) | Route::Record { page, .. } = self.route() {
                self.recent_page = Some(page);
                for parent in self.workspace.ancestors(page) {
                    self.collapsed.remove(&parent);
                }
            }
            ctx.request_repaint();
        }
        if self.saved_tabs != self.tabs.session() && self.dirty.is_none() {
            self.schedule_save();
        }
        // A completed import promises that the new document is on disk.
        if close || importing {
            if !self.flush() && close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if tray_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if navigated && self.save_error.is_none() {
            self.autosave(&ctx);
        }
        #[cfg(any(target_os = "linux", windows))]
        if !matches!(self.workspace_dialog, Some(WorkspaceDialog::Settings)) {
            ovenling_ui::show_toast(&ctx);
        }
        if let Some(message) = self.save_error.as_mut().or(self.status.as_mut()) {
            if let Some(success) = message.take_sound(&ctx) {
                self.audio.notice(self.preferences.sound, success);
            }
            match message.show(&ctx) {
                notice::Response::Close => self.status = None,
                notice::Response::Retry => {
                    self.flush();
                }
                notice::Response::SaveCopy => self.start_file_dialog(FileAction::SaveCopy),
                notice::Response::Keep => {}
            }
        }
        if let Some((first, last)) = self.dirty
            && self.save_error.is_none()
        {
            let delay = (first + MAX_SAVE_DELAY)
                .min(last + SAVE_DELAY)
                .saturating_duration_since(Instant::now());
            if delay.is_zero() {
                self.autosave(&ctx);
            } else {
                ctx.request_repaint_after(delay);
            }
        }
    }
}

fn first_page(workspace: &Workspace, preferred: Option<Id>) -> Option<Id> {
    if preferred.is_some_and(|page| !workspace.is_hidden(page)) {
        return preferred;
    }
    let hidden = workspace.hidden_pages();
    let parents = workspace.page_parents();
    workspace
        .pages
        .values()
        .filter(|page| !hidden.contains(&page.id))
        .min_by_key(|page| {
            (
                parents.contains_key(&page.id),
                page.display_title().to_lowercase(),
                page.id,
            )
        })
        .map(|page| page.id)
}

struct NavigationItem {
    id: Id,
    route: Route,
    icon: Option<std::sync::Arc<str>>,
    title: String,
    position: i64,
}

type NavigationTree = std::collections::BTreeMap<Option<Id>, Vec<NavigationItem>>;

fn database_title(database: &Collection) -> String {
    if database.name.trim().is_empty() {
        "Untitled database".to_owned()
    } else {
        database.name.clone()
    }
}

fn navigation_tree(workspace: &Workspace) -> NavigationTree {
    let mut tree = NavigationTree::new();
    let hidden = workspace.hidden_pages();
    let members: BTreeSet<_> = workspace
        .collections
        .values()
        .flat_map(|db| db.records.keys().copied())
        .collect();
    for page in workspace.pages.values() {
        let parent = page.parent;
        if hidden.contains(&page.id) || (parent.is_none() && members.contains(&page.id)) {
            continue;
        }
        tree.entry(parent).or_default().push(NavigationItem {
            id: page.id,
            route: Route::Page(page.id),
            icon: page.icon.clone(),
            title: page.display_title().to_owned(),
            position: page.position,
        });
    }
    for db in workspace.collections.values() {
        if workspace.is_hidden(db.id) {
            continue;
        }
        let parent = db
            .parent
            .filter(|&id| !workspace.is_hidden(id) && !members.contains(&id));
        tree.entry(parent).or_default().push(NavigationItem {
            id: db.id,
            route: Route::Collection(db.id),
            icon: db.icon.clone(),
            title: database_title(db),
            position: db.position,
        });
    }
    for items in tree.values_mut() {
        items.sort_by_cached_key(|item| (item.position, item.title.to_lowercase(), item.id));
    }
    tree
}

fn nav_button(
    ui: &Ui,
    text: &str,
    icon: egui::Image<'static>,
    selected: bool,
    disclosure: Option<Icon>,
) -> Button<'static> {
    let button = Button::new((
        icon,
        RichText::new(text).size(14.5).color(if selected {
            theme::palette().ink
        } else {
            theme::palette().nav_text
        }),
    ))
    .gap(10.0)
    .min_size(egui::vec2(
        ui.available_width().max(15.0),
        sidebar::row_height(ui),
    ))
    .corner_radius(7)
    .selected(selected)
    .truncate();
    let button = match disclosure {
        Some(icon) => button.right_text(theme::icon(ui, icon, 15.0).tint(theme::palette().muted)),
        None => button.right_text(()),
    };
    if selected {
        button.fill(theme::palette().nav_selection)
    } else {
        button.frame_when_inactive(false)
    }
}

fn chrome_button(ui: &Ui, icon: theme::Icon) -> Button<'static> {
    let touch = theme::touch(ui.ctx());
    Button::new(
        theme::icon(ui, icon, if touch { 19. } else { 17. }).tint(theme::palette().nav_text),
    )
    .frame_when_inactive(false)
    .min_size(egui::Vec2::splat(if touch { 44. } else { 28. }))
    .corner_radius(6)
}

fn icon_button(ui: &mut Ui, icon: theme::Icon, label: &str) -> egui::Response {
    ui.add(chrome_button(ui, icon))
        .accessible_name(label)
        .on_hover_text(label)
}
