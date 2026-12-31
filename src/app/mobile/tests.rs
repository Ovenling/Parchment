use super::*;
use egui::{Event, PointerButton, Pos2, RawInput, TouchPhase, pos2};
use std::collections::BTreeMap;

struct Phone {
    ctx: egui::Context,
    app: Notebook,
    size: Vec2,
    _dir: tempfile::TempDir,
}

impl Phone {
    fn open(size: Vec2) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let app = Notebook::open(&dir.path().join("touch.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        Ok(Self {
            ctx,
            app,
            size,
            _dir: dir,
        })
    }

    fn frame(&mut self, events: Vec<Event>) -> BTreeMap<String, Rect> {
        let output = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            },
            |ui| {
                self.app.navigation_shortcuts(ui.ctx());
                self.app.workbench(ui);
                self.app.apply_page_open();
                if theme::android(ui.ctx()) {
                    self.app.search_dialog(ui.ctx());
                }
            },
        );
        let controls = output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                let b = node.bounds()?;
                Some((
                    node.label()?.to_owned(),
                    Rect::from_min_max(
                        pos2(b.x0 as f32, b.y0 as f32),
                        pos2(b.x1 as f32, b.y1 as f32),
                    ),
                ))
            })
            .collect();
        output.drop_without_applying_deltas();
        controls
    }

    fn settle(&mut self) -> BTreeMap<String, Rect> {
        self.frame(vec![]);
        self.frame(vec![]);
        self.frame(vec![])
    }

    fn finger(&mut self, phase: TouchPhase, pos: Pos2) -> BTreeMap<String, Rect> {
        let mut events = vec![
            Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(1),
                phase,
                pos,
                force: None,
            },
            Event::PointerMoved(pos),
        ];
        if phase != TouchPhase::Move {
            events.push(Event::PointerButton {
                pos,
                pressed: phase == TouchPhase::Start,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            });
        }
        if phase == TouchPhase::End {
            events.push(Event::PointerGone);
        }
        self.frame(events)
    }

    fn tap(&mut self, name: &str) {
        let items = self.settle();
        let rect = items
            .get(name)
            .unwrap_or_else(|| panic!("Missing {name} in {items:?}"));
        assert!(
            Rect::from_min_size(Pos2::ZERO, self.size).contains_rect(*rect),
            "{name} {rect:?}"
        );
        assert!(rect.height() >= 40., "{name} {rect:?}");
        self.finger(TouchPhase::Start, rect.center());
        self.finger(TouchPhase::End, rect.center());
    }

    fn check_settings_shortcut(&mut self, label: &str, tab: SettingsTab) {
        let route = self.app.route();
        let active = self.app.tabs.active;
        self.tap(label);
        assert!(matches!(
            self.app.workspace_dialog.take(),
            Some(WorkspaceDialog::Settings)
        ));
        assert_eq!(self.app.settings_tab, tab);
        assert_eq!(self.app.route(), route);
        assert_eq!(self.app.tabs.active, active);
        assert!(self.app.mobile_sheet.is_none());
    }
}

const WAITING: &str = "LAN sync · Waiting for devices · 0 devices";
const CURRENT: &str = "LAN sync · Up to date · 1 device";

#[test]
fn each_workspace_panel_paints_its_background_once() -> Result<()> {
    let mut desktop = Phone::open(vec2(1460., 880.))?;
    desktop.settle();
    let output = desktop.ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, desktop.size)),
            ..Default::default()
        },
        |ui| desktop.app.workbench(ui),
    );
    let colors = theme::palette();
    for (point, color) in [
        (pos2(50., 760.), colors.sidebar),
        (pos2(820., 760.), colors.paper),
    ] {
        let fills = output
            .shapes
            .iter()
            .filter(|s| {
                matches!(&s.shape, egui::Shape::Rect(r)
                    if r.fill == color && r.rect.contains(point) && r.rect.height() > 700.)
            })
            .count();
        assert_eq!(fills, 1, "background fills at {point:?}");
    }
    output.drop_without_applying_deltas();
    Ok(())
}

#[test]
fn open_settings_and_sync_from_phone_without_the_pages_drawer() -> Result<()> {
    for width in [320., 390., 420.] {
        let mut phone = Phone::open(vec2(width, 640.))?;
        let unpaired = phone.settle();
        assert!(!unpaired.keys().any(|label| label.starts_with("LAN sync")));
        assert!(unpaired["Settings"].bottom() < 80.);
        phone.check_settings_shortcut("Settings", SettingsTab::Workspace);

        phone.app.simulate_mobile_sync(false)?;
        phone.check_settings_shortcut(WAITING, SettingsTab::Sync);
        phone.app.simulate_mobile_sync(true)?;
        let linked = phone.settle();
        assert!(linked[CURRENT].bottom() < 80.);
        for label in ["Pages", "Search", "New", "Tabs", "Actions"] {
            assert_eq!(unpaired[label], linked[label], "{label} moved at {width}");
        }
        phone.check_settings_shortcut(CURRENT, SettingsTab::Sync);
        phone.check_settings_shortcut("Settings", SettingsTab::Workspace);
    }
    Ok(())
}

#[test]
fn phone_shortcuts_leave_history_and_page_controls_reachable() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 640.))?;
    phone.app.simulate_mobile_sync(true)?;
    let home = phone.app.route();
    phone.tap("New");
    phone.tap("New page");
    let new_page = phone.app.route();
    assert_ne!(new_page, home);
    let header = phone.settle();
    let labels = ["Back", "Untitled · Page options", "Settings", CURRENT];
    for (i, label) in labels.iter().enumerate() {
        let rect = *header
            .get(*label)
            .unwrap_or_else(|| panic!("Missing {label} in {header:?}"));
        assert!(Rect::from_min_size(Pos2::ZERO, phone.size).contains_rect(rect));
        assert!(rect.bottom() <= 50., "{label} left the header");
        for other in &labels[..i] {
            assert!(
                !rect.intersect(header[*other]).is_positive(),
                "{label} overlaps {other}"
            );
        }
    }
    assert!(!header.contains_key("Add to favorites"));
    assert!(header["Untitled · Page options"].width() >= 170.);
    phone.tap("Untitled · Page options");
    phone.tap("Add to favorites");
    let Route::Page(id) = new_page else {
        unreachable!()
    };
    assert!(phone.app.workspace.library.favorites.contains(&id));
    phone.check_settings_shortcut(CURRENT, SettingsTab::Sync);
    phone.tap("Back");
    assert_eq!(phone.app.route(), home);
    phone.tap("Forward");
    assert_eq!(phone.app.route(), new_page);
    Ok(())
}

#[test]
fn nested_page_title_uses_two_lines_and_preserves_navigation() -> Result<()> {
    let mut phone = Phone::open(vec2(360., 720.))?;
    phone.app.simulate_mobile_sync(true)?;
    let parent = phone.app.recent_page.unwrap();
    let title = "December travel arrangements";
    let child = phone.app.workspace.add_page(title, Some(parent));
    phone.app.navigate(Route::Page(child));
    phone.app.navigate(Route::Trash);
    let back = phone.settle()["Back"].center();
    phone.finger(TouchPhase::Start, back);
    let released = phone.finger(TouchPhase::End, back);
    let button = format!("{title} · Page options");
    let controls = phone.settle();
    assert_eq!(released[&button], controls[&button]);
    assert!(controls.contains_key("Back") && !controls.contains_key("Forward"));
    assert_eq!(controls[&button].height(), 44.);
    let output = phone.ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, phone.size)),
            ..Default::default()
        },
        |ui| phone.app.topbar(ui),
    );
    let heading = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.job.text == title => Some(t),
            _ => None,
        })
        .expect("current title in header");
    assert_eq!(heading.galley.rows.len(), 2);
    assert!(!heading.galley.elided);
    assert!(heading.pos.x + heading.galley.size().x < controls[CURRENT].left());
    assert!(heading.pos.y >= 0. && heading.pos.y + heading.galley.size().y <= 50.);
    output.drop_without_applying_deltas();
    phone.tap(&button);
    phone.tap("Forward");
    assert_eq!(phone.app.route(), Route::Trash);
    phone.tap("Back");
    phone.tap(&button);
    phone.tap("Go to Home");
    assert_eq!(phone.app.route(), Route::Page(parent));
    Ok(())
}

#[test]
fn very_long_titles_leave_room_for_sync_and_can_be_read_in_the_menu() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 640.))?;
    phone.app.simulate_mobile_sync(true)?;
    let title = "WWWWWWWWWWWWW".repeat(5);
    let id = phone.app.workspace.add_page(&title, None);
    phone.app.workspace.pages.get_mut(&id).unwrap().locked = true;
    phone.app.navigate(Route::Page(id));
    let label = format!("{title} · Page options");
    let header = phone.settle();
    assert!(
        header[&label].right() <= header[CURRENT].left(),
        "{header:?}"
    );
    assert!(header[&label].bottom() <= 50.);
    phone.tap(&label);
    let menu = phone.settle();
    assert!(menu.contains_key("Unlock page"));
    let output = phone.ctx.run_ui(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, phone.size)),
            ..Default::default()
        },
        |ui| phone.app.workbench(ui),
    );
    assert!(
        output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Text(t)
        if t.galley.job.text == title && !t.galley.elided && t.galley.rows.len() > 2
        && t.pos.y >= 50. && t.galley.job.sections[0].format.font_id.size < 16.
        && t.pos.x + t.galley.size().x <= phone.size.x))
    );
    output.drop_without_applying_deltas();
    Ok(())
}

#[test]
fn phone_heading_wraps_during_edits_and_enter_moves_to_the_first_block() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 640.))?;
    let page = phone.app.recent_page.unwrap();
    let title = "Winter projects and holiday shopping list";
    phone.app.workspace.pages.get_mut(&page).unwrap().title = title.into();
    let items = phone.settle();
    let heading = items["Page title"];
    assert!(
        heading.height() > 44. && heading.right() <= phone.size.x,
        "{heading:?}"
    );
    phone.tap("Page title");
    phone.frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    phone.settle();
    phone.frame(vec![Event::Text("Tasks".into())]);
    let saved = &phone.app.workspace.pages[&page];
    assert_eq!(saved.title, title);
    assert_eq!(saved.blocks[0].text.plain(), "Tasks");
    Ok(())
}

#[test]
fn title_and_body_input_in_one_frame_are_each_applied_once() -> Result<()> {
    for size in [vec2(320., 640.), vec2(1100., 740.)] {
        let mut view = Phone::open(size)?;
        view.app.add_page(None);
        view.settle();
        let page = view.app.recent_page.unwrap();
        let enter = |pressed| Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        view.frame(vec![Event::Text("Parchment Wi".into())]);
        view.frame(vec![
            Event::Text("ndows check".into()),
            enter(true),
            enter(false),
            Event::Text("Notes persist".into()),
        ]);
        view.frame(vec![Event::Text(" on Windows 11".into())]);
        view.settle();
        let saved = &view.app.workspace.pages[&page];
        assert_eq!(saved.title, "Parchment Windows check");
        assert_eq!(saved.blocks.len(), 1);
        assert_eq!(saved.blocks[0].text.plain(), "Notes persist on Windows 11");

        view.app.add_page(None);
        view.settle();
        let page = view.app.recent_page.unwrap();
        view.frame(vec![
            Event::Paste("Überblick".into()),
            enter(true),
            enter(false),
            Event::Text("First".into()),
            enter(true),
            enter(false),
            Event::Text("Second".into()),
        ]);
        view.settle();
        let saved = &view.app.workspace.pages[&page];
        assert_eq!(saved.title, "Überblick");
        assert_eq!(saved.blocks.len(), 2);
        assert_eq!(saved.blocks[0].text.plain(), "First");
        assert_eq!(saved.blocks[1].text.plain(), "Second");
    }
    Ok(())
}

#[test]
fn record_title_and_direct_database_back_fit_the_smallest_phone() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 640.))?;
    let mut db = Collection::new("Suppliers");
    let collection = db.id;
    let page = db.add_record(&mut phone.app.workspace.pages, "Local market");
    phone.app.workspace.collections.insert(collection, db);
    phone.app.navigate(Route::Record { collection, page });
    phone.app.simulate_mobile_sync(true)?;
    phone.tap("Local market · Record options");
    phone.tap("Add to favorites");
    assert!(phone.app.workspace.library.favorites.contains(&page));
    phone.tap("Back to Suppliers");
    assert_eq!(phone.app.route(), Route::Collection(collection));
    phone.tap("Suppliers · Database options");
    phone.tap("Add to favorites");
    assert!(phone.app.workspace.library.favorites.contains(&collection));
    Ok(())
}

#[test]
fn collapsed_touch_tablet_uses_toolbar_and_expanded_sidebar_keeps_its_controls() -> Result<()> {
    let mut tablet = Phone::open(vec2(720., 960.))?;
    tablet.app.simulate_mobile_sync(true)?;
    for _ in 0..6 {
        tablet.app.tabs.open(Route::Empty);
    }
    tablet.app.sidebar_visible = Some(false);
    tablet.finger(TouchPhase::Start, pos2(1., 1.));
    tablet.finger(TouchPhase::End, pos2(1., 1.));
    let controls = tablet.settle();
    for label in [
        "Show sidebar",
        "Tab layout",
        "All tabs",
        CURRENT,
        "Settings",
    ] {
        let rect = controls[label];
        assert!(
            rect.bottom() < 80. && rect.right() <= tablet.size.x,
            "{label} {rect:?}"
        );
    }
    tablet.check_settings_shortcut(CURRENT, SettingsTab::Sync);
    tablet.check_settings_shortcut("Settings", SettingsTab::Workspace);
    tablet.tap("Show sidebar");
    let expanded = tablet.settle();
    for label in [CURRENT, "Settings"] {
        assert!(expanded[label].right() <= 340. && expanded[label].top() > 400.);
    }
    Ok(())
}

#[test]
fn collapsed_desktop_keeps_existing_tab_strip() -> Result<()> {
    let mut desktop = Phone::open(vec2(1240., 800.))?;
    desktop.app.sidebar_visible = Some(false);
    desktop.app.simulate_mobile_sync(true)?;
    let controls = desktop.settle();
    assert!(controls.contains_key("Show sidebar"));
    assert!(!controls.contains_key("Settings"));
    assert!(!controls.contains_key(CURRENT));
    Ok(())
}

#[test]
fn tap_through_creation_tabs_and_drawer_without_a_keyboard() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 640.))?;
    let home = phone.app.route();
    phone.tap("New");
    phone.tap("New page");
    let page = phone.app.route();
    assert_ne!(home, page);
    assert!(phone.app.mobile_sheet.is_none());
    phone.tap("Tabs");
    phone.tap("New tab");
    assert_eq!(phone.app.tabs.items.len(), 2);
    assert_eq!(phone.app.route(), Route::Empty);
    phone.tap("Pages");
    phone.tap("Open Home");
    assert_eq!(phone.app.route(), home);
    assert!(phone.app.mobile_sheet.is_none());
    phone.tap("Tabs");
    phone.tap("Untitled");
    assert_eq!(phone.app.route(), page);
    phone.tap("Tabs");
    phone.tap("Close Home");
    assert_eq!(phone.app.tabs.items.len(), 1);
    phone.tap("Close");
    assert!(phone.app.mobile_sheet.is_none());
    phone.tap("Search");
    assert!(phone.app.search.is_some());
    Ok(())
}

#[test]
fn rotate_while_reading_a_split_and_dismiss_pages_without_navigating() -> Result<()> {
    let mut phone = Phone::open(vec2(390., 800.))?;
    phone.app.sidebar_visible = Some(true);
    let id = phone.app.workspace.add_page("Second pane", None);
    phone.app.open_beside(Route::Page(id));
    phone.app.tabs.split = [0.41, 0.53];
    let session = phone.app.tabs.session();
    for size in [vec2(390., 800.), vec2(780., 360.)] {
        phone.size = size;
        phone.tap("Pages");
        let rows = phone.settle();
        assert!(rows.contains_key("Close pages"));
        assert!(rows["Open Home"].bottom() <= size.y);
        phone.frame(vec![Event::Key {
            key: Key::BrowserBack,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(phone.app.mobile_sheet.is_none());
        assert_eq!(phone.app.tabs.session(), session);
    }
    phone.size = vec2(768., 912.);
    let tablet = phone.settle();
    for name in ["Open Home", "Tab layout", "Collapse sidebar"] {
        let rect = tablet[name];
        assert!(
            rect.height() >= 40. && Rect::from_min_size(Pos2::ZERO, phone.size).contains_rect(rect),
            "{name} {rect:?}"
        );
    }
    assert_eq!(phone.app.tabs.session(), session);
    phone.size = vec2(1320., 800.);
    let items = phone.settle();
    assert!(items.contains_key("Tab layout"));
    assert!(items.contains_key("Collapse sidebar"));
    assert_eq!(phone.app.tabs.session(), session);
    Ok(())
}

#[test]
fn swiping_the_page_tree_neither_opens_nor_reorders_entries() -> Result<()> {
    let mut phone = Phone::open(vec2(390., 800.))?;
    for i in 0..50 {
        phone.app.workspace.add_page(format!("Item {i:02}"), None);
    }
    let initial = phone.app.workspace.clone();
    let route = phone.app.route();
    phone.tap("Pages");
    let rows = phone.settle();
    let start = rows["Open Item 02"].center();
    phone.finger(TouchPhase::Start, start);
    for delta in [18., 50., 85., 140.] {
        phone.finger(TouchPhase::Move, start - vec2(0., delta));
    }
    phone.finger(TouchPhase::End, start - vec2(0., 140.));
    let rows = phone.settle();
    assert!(
        rows.get("Open Item 02")
            .is_none_or(|r| r.center().y < start.y - 40.)
    );
    assert!(phone.app.workspace == initial);
    assert_eq!(phone.app.route(), route);
    assert_eq!(phone.app.mobile_sheet, Some(Sheet::Pages));
    Ok(())
}

#[test]
fn android_pages_are_a_screen_and_search_handles_commands() -> Result<()> {
    let mut phone = Phone::open(vec2(390., 780.))?;
    phone.ctx.set_os(egui::os::OperatingSystem::Android);
    phone.tap("New");
    phone.tap("New page");
    let page = phone.app.route();
    let buttons = phone.settle();
    assert!(buttons.contains_key("Search"));
    for absent in ["Back", "Forward", "Actions"] {
        assert!(!buttons.contains_key(absent));
    }
    phone.tap("Pages");
    let buttons = phone.settle();
    assert!(buttons.contains_key("Open Home"));
    assert!(!buttons.contains_key("New"));
    assert!(phone.ctx.memory(|m| m.top_modal_layer().is_none()));
    phone.tap("Close pages");
    assert_eq!(page, phone.app.route());
    phone.tap("Search");
    assert!(phone.app.search.is_some(), "search did not open");
    let controls = phone.settle();
    assert!(
        controls.contains_key("Search pages and actions"),
        "{controls:?}"
    );
    let field = controls["Search pages and actions"].center();
    phone.finger(TouchPhase::Start, field);
    phone.finger(TouchPhase::End, field);
    phone.frame(vec![Event::Text("New database".into())]);
    assert!(phone.settle().contains_key("New database"));
    let rect = phone.settle()["New database"];
    assert!(
        rect.bottom() < 500.,
        "Search did not filter results: {rect:?}"
    );
    phone.finger(TouchPhase::Start, rect.center());
    assert!(phone.app.search.is_some(), "closed on start");
    phone.finger(TouchPhase::End, rect.center());
    assert!(phone.app.search.is_none());
    assert_eq!(phone.app.queued_command.unwrap().0, Action::NewDatabase);
    Ok(())
}

#[test]
fn android_header_reserves_space_only_for_selected_icons() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 640.))?;
    phone.ctx.set_os(egui::os::OperatingSystem::Android);
    let page = phone.app.workspace.add_page("Card", None);
    phone.app.navigate(Route::Page(page));
    let header = phone.settle();
    let more = header["Page options"];
    assert!(more.left() >= header["Settings"].right());
    assert!(more.width() >= 44. && more.height() >= 44.);
    assert!(!header.contains_key("Card · Page options"));
    let plain = header["Card"];
    assert!(plain.left() < 18.);
    phone.finger(TouchPhase::Start, plain.center());
    phone.finger(TouchPhase::End, plain.center());
    assert!(!phone.settle().contains_key("Add to favorites"));
    phone.app.workspace.pages.get_mut(&page).unwrap().icon = Some("star".into());
    let selected = phone.settle();
    assert!(selected["Card"].left() >= plain.left() + 20.);
    assert_eq!(selected["Page options"], more);
    phone.tap("Page options");
    phone.tap("Add to favorites");
    assert!(phone.app.workspace.library.favorites.contains(&page));
    Ok(())
}

#[test]
fn android_record_and_database_options_follow_settings() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 640.))?;
    phone.ctx.set_os(egui::os::OperatingSystem::Android);
    phone.app.simulate_mobile_sync(true)?;
    let mut db = Collection::new("Suppliers");
    let collection = db.id;
    let page = db.add_record(&mut phone.app.workspace.pages, "Local market");
    phone.app.workspace.collections.insert(collection, db);
    phone.app.navigate(Route::Record { collection, page });
    for (label, item) in [("Record options", page), ("Database options", collection)] {
        let controls = phone.settle();
        assert!(controls[label].left() >= controls["Settings"].right());
        phone.tap(label);
        phone.tap("Add to favorites");
        assert!(phone.app.workspace.library.favorites.contains(&item));
        if item == page {
            phone.tap("Open database Suppliers");
        }
    }
    Ok(())
}

#[test]
fn android_page_menu_swipe_does_not_enter_icon_picker() -> Result<()> {
    let mut phone = Phone::open(vec2(390., 740.))?;
    phone.ctx.set_os(egui::os::OperatingSystem::Android);
    let page = phone.app.workspace.add_page("Card", None);
    phone.app.navigate(Route::Page(page));
    phone.tap("Page options");
    let menu = phone.settle();
    let icon = menu
        .get("Icon")
        .unwrap_or_else(|| panic!("{menu:?}"))
        .center();
    phone.finger(TouchPhase::Start, icon + vec2(0., 56.));
    phone.finger(TouchPhase::Move, icon);
    assert!(!phone.settle().contains_key("Search icons"));
    phone.finger(TouchPhase::End, icon);
    assert!(!phone.settle().contains_key("Search icons"));
    phone.tap("Icon");
    assert!(phone.settle().contains_key("Search icons"));
    Ok(())
}

#[test]
fn trash_page_can_be_previewed_and_restored() -> Result<()> {
    let mut phone = Phone::open(vec2(390., 740.))?;
    let page = phone.app.workspace.add_page("Removed item", None);
    phone.app.workspace.pages.get_mut(&page).unwrap().trashed = true;
    phone.app.navigate(Route::Trash);
    phone.tap("Preview Removed item");
    let banner = phone.settle();
    assert!(banner.contains_key("Delete forever…"), "{banner:?}");
    assert!(phone.app.workspace.pages[&page].trashed);
    phone.tap("Restore");
    assert!(!phone.app.workspace.pages[&page].trashed);
    assert!(!phone.settle().contains_key("Back to Trash"));
    Ok(())
}

#[test]
fn android_tabs_rise_above_the_fab_and_switch_without_history_buttons() -> Result<()> {
    for size in [vec2(320., 640.), vec2(780., 320.), vec2(840., 1080.)] {
        let mut phone = Phone::open(size)?;
        phone.ctx.set_os(egui::os::OperatingSystem::Android);
        let controls = phone.settle();
        let fab = controls["Tabs"];
        let bar = controls["Search"];
        assert!(controls["Pages"].center().x < controls["New"].center().x);
        assert!(controls["New"].center().x < bar.center().x);
        assert!(
            fab.bottom() < bar.top() && size.x - fab.right() <= 16.5 && fab.width() >= 44.,
            "{fab:?} {bar:?}"
        );
        let home = phone.app.route();
        phone.tap("Tabs");
        let mut positions = Vec::new();
        for _ in 0..16 {
            let buttons = phone.frame(vec![]);
            if let Some(row) = buttons.get("Switch to Home") {
                positions.push(row.center().y);
            }
        }
        assert!(
            positions.len() > 2 && positions[0] > positions[positions.len() - 1],
            "{positions:?}"
        );
        let tabs = phone.settle();
        assert!(tabs["New tab"].right() < fab.left());
        assert_eq!(tabs["New tab"].center().y, fab.center().y);
        assert!(tabs["Switch to Home"].bottom() < fab.top());
        assert_eq!(tabs["Close tabs"].center(), fab.center());
        phone.tap("New tab");
        assert_eq!(phone.app.route(), Route::Empty);
        assert!(phone.app.mobile_sheet.is_none());
        phone.tap("Tabs");
        for _ in 0..12 {
            phone.frame(vec![]);
        }
        let items = phone.settle();
        assert!(items["Switch to Home"].bottom() < items["Switch to New tab"].top());
        assert!(items["Switch to New tab"].bottom() < items["New tab"].top());
        phone.tap("Switch to Home");
        assert_eq!(
            phone.app.route(),
            home,
            "size {size:?} sheet {:?}",
            phone.app.mobile_sheet
        );
        assert!(phone.app.mobile_sheet.is_none());
        phone.tap("Tabs");
        phone.tap("Close tabs");
        assert!(phone.app.mobile_sheet.is_none());
    }
    Ok(())
}

#[test]
fn android_tabs_scroll_and_dismiss_after_rotation() -> Result<()> {
    let mut phone = Phone::open(vec2(390., 780.))?;
    phone.ctx.set_os(egui::os::OperatingSystem::Android);
    for _ in 0..12 {
        phone.app.run_tab_command(&phone.ctx, tab_ui::Command::New);
    }
    phone.tap("Tabs");
    for _ in 0..12 {
        phone.frame(vec![]);
    }
    phone.size = vec2(640., 320.);
    let buttons = phone.settle();
    assert!(buttons["New tab"].right() < buttons["Close tabs"].left());
    assert!(buttons["New tab"].top() > 50.);
    let outside = pos2(12., 112.);
    phone.finger(TouchPhase::Start, outside);
    phone.finger(TouchPhase::End, outside);
    assert!(phone.app.mobile_sheet.is_none());
    assert_eq!(phone.app.tabs.items.len(), 13);
    Ok(())
}

#[test]
fn android_fab_closes_individual_tabs_with_motion_off() -> Result<()> {
    let mut phone = Phone::open(vec2(360., 640.))?;
    phone.ctx.set_os(egui::os::OperatingSystem::Android);
    phone
        .ctx
        .global_style_mut(|style| style.animation_time = 0.);
    phone.app.run_tab_command(&phone.ctx, tab_ui::Command::New);
    phone.tap("Tabs");
    let controls = phone.settle();
    assert!(controls["Switch to Home"].bottom() < controls["New tab"].top());
    phone.tap("Close Home");
    assert_eq!(phone.app.tabs.items.len(), 1);
    assert_eq!(phone.app.mobile_sheet, Some(Sheet::Tabs));
    phone.tap("Close tabs");
    assert!(phone.app.mobile_sheet.is_none());
    phone.tap("Pages");
    assert!(!phone.settle().contains_key("Tabs"));
    Ok(())
}

#[test]
fn android_settings_stays_in_editor_header_only() -> Result<()> {
    for size in [vec2(360., 780.), vec2(780., 360.)] {
        let mut phone = Phone::open(size)?;
        phone.ctx.set_os(egui::os::OperatingSystem::Android);
        phone.tap("Pages");
        let controls = phone.settle();
        assert!(!controls.contains_key("Settings"));
        assert!(controls.contains_key("Trash"));
        phone.tap("Close pages");
        phone.check_settings_shortcut("Settings", SettingsTab::Workspace);
    }
    Ok(())
}

#[test]
fn android_long_tab_names_keep_a_separate_close_target() -> Result<()> {
    let mut phone = Phone::open(vec2(320., 600.))?;
    phone.ctx.set_os(egui::os::OperatingSystem::Android);
    let title = "Recipes and shopping for the entire holiday weekend";
    let page = phone.app.workspace.add_page(title, None);
    let id = phone.app.tabs.open(Route::Page(page));
    phone.tap("Tabs");
    for _ in 0..12 {
        phone.frame(vec![]);
    }
    let controls = phone.settle();
    let main = controls[&format!("Switch to {title}")];
    let close = controls[&format!("Close {title}")];
    assert!(close.width() >= 44. && close.height() >= 44.);
    assert!(main.right() <= close.left());
    assert!(main.top() > controls["Switch to Home"].bottom());
    assert_eq!(phone.app.tabs.items.last().unwrap().id, id);
    phone.tap(&format!("Close {title}"));
    assert_eq!(phone.app.tabs.items.len(), 1);
    assert!(phone.app.mobile_sheet.is_some());
    Ok(())
}
