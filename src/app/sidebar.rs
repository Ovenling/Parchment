//! Keep sidebar order independent of the number of rows on screen. The model
//! changes invalidate the tree, while tab selection and scrolling can reuse it.
use super::*;
use egui::{Rect, vec2};
use std::sync::Arc;

pub(super) const ACTIONS: [(Action, &str); 5] = [
    (Action::Search, "Search"),
    (Action::AiChat, "AI chat"),
    (Action::Today, "Today"),
    (Action::Tasks, "Tasks & reminders"),
    (Action::Capture, "Quick capture"),
];

pub(super) fn short(ui: &Ui) -> bool {
    ui.ctx().content_rect().height() <= 600.
}

pub(super) fn row_height(ui: &Ui) -> f32 {
    if theme::touch(ui.ctx()) {
        44.
    } else if short(ui) {
        32.
    } else {
        35.
    }
}

pub(super) fn section_space(ui: &Ui) -> f32 {
    if short(ui) { 12. } else { 20. }
}

pub(super) fn indent(depth: usize, width: f32) -> f32 {
    (depth as f32 * 21.).min((width - 108.).max(0.))
}

// Reserve the entire list in the shared scroller, but only lay out rows
// intersecting its clip and one trailing row. Each section starts below a
// variable number of shortcuts, so measure from its current screen position.
pub(super) fn visible_rows<R>(
    ui: &mut Ui,
    count: usize,
    draw: impl FnOnce(&mut Ui, std::ops::Range<usize>, Rect) -> R,
) -> R {
    let spacing = ui.spacing().item_spacing.y;
    let stride = row_height(ui) + spacing;
    let height = (count as f32 * stride - spacing).max(0.);
    let (_, content) = ui.allocate_space(vec2(ui.available_width(), height));
    let clip = ui.clip_rect();
    let first = (((clip.top() - content.top()) / stride).floor() as usize).min(count);
    let end = (((clip.bottom() - content.top()) / stride).ceil() as usize + 1).min(count);
    let mut slice = content;
    slice.min.y += first as f32 * stride;
    slice.max.y = slice.max.y.max(slice.min.y);
    let mut rows = ui.new_child(egui::UiBuilder::new().max_rect(slice));
    rows.skip_ahead_auto_ids(first);
    draw(&mut rows, first..end.max(first), content)
}

pub(super) struct Entry {
    pub(super) item: NavigationItem,
    pub(super) depth: usize,
    pub(super) folder: bool,
}

pub(super) struct Tree {
    collapsed: BTreeSet<Id>,
    entries: Vec<Entry>,
}

impl Tree {
    fn new(workspace: &Workspace, collapsed: &BTreeSet<Id>) -> Self {
        let mut tree = navigation_tree(workspace);
        // Iterative preorder handles deeply nested imports without a recursive
        // layout pass. Consume siblings in their sorted sidebar order.
        let mut pending = Vec::new();
        let mut entries = Vec::new();
        if let Some(roots) = tree.remove(&None) {
            pending.extend(roots.into_iter().rev().map(|item| (item, 0)));
        }
        while let Some((item, depth)) = pending.pop() {
            let children = tree.remove(&Some(item.id));
            let folder = children.is_some();
            if let Some(children) = children
                && !collapsed.contains(&item.id)
            {
                pending.extend(children.into_iter().rev().map(|item| (item, depth + 1)));
            }
            entries.push(Entry {
                item,
                depth,
                folder,
            });
        }
        Self {
            collapsed: collapsed.clone(),
            entries,
        }
    }
}

impl Notebook {
    pub(super) fn sidebar_action_visible(&self, action: Action) -> bool {
        // In MCP-only mode this slot is the independent AI changes command.
        if action == Action::AiChat && !self.ai_enabled() {
            return self.ai_available();
        }
        !self.preferences.hidden_sidebar_actions.contains(&action)
    }

    fn tree(&mut self) -> Arc<Tree> {
        if let Some(tree) = &self.sidebar_tree
            && tree.collapsed == self.collapsed
        {
            return Arc::clone(tree);
        }
        let tree = Arc::new(Tree::new(&self.workspace, &self.collapsed));
        self.sidebar_tree = Some(Arc::clone(&tree));
        tree
    }

    pub(super) fn show_tree(&mut self, ui: &mut Ui, heading: Rect, fill: bool) -> usize {
        let tree = self.tree();
        visible_rows(ui, tree.entries.len(), |ui, range, content| {
            // Empty space below a short tree is a root drop target, except
            // when the footer itself scrolls immediately after the tree.
            if !fill {
                let mut clip = ui.clip_rect();
                clip.max.y = clip.max.y.min(content.bottom());
                ui.set_clip_rect(clip);
            }
            theme::shade_rect(ui, content);
            let mut rows = Vec::with_capacity(range.len());
            self.sidebar_motion.begin(ui, content, &tree.entries);
            self.sidebar_items(ui, &tree.entries[range], &mut rows);
            self.tree_drop(ui, &rows, heading, content);
            if tree.collapsed != self.collapsed {
                ui.ctx().request_repaint();
            }
            rows.len()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_over_shortcuts_moves_favorites_workspace_and_pages_together() -> Result<()> {
        use egui::{
            Event, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, TouchPhase,
            pos2,
        };
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("scroll.sqlite3"), None, false)?;
        // Enable the fifth shortcut through settings without starting an account check.
        app.preferences.ai = serde_json::from_value(serde_json::json!({"chatgpt":false}))?;
        let home = app.recent_page.unwrap();
        app.toggle_favorite(home);
        for i in 0..100 {
            app.workspace.add_page(format!("Page {i:03}"), None);
        }
        let frame = |app: &mut Notebook, ctx: &egui::Context, size, settings, events| {
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if settings {
                        app.ai_settings(ui, &mut true);
                    } else if theme::phone(ctx) {
                        app.mobile_sheet = Some(mobile::Sheet::Pages);
                        app.sidebar_body(ui);
                    } else {
                        app.sidebar(ui);
                    }
                },
            );
            let controls = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let b = node.bounds()?;
                    Some((
                        node.label().or_else(|| node.value())?.to_owned(),
                        pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32),
                    ))
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            out.drop_without_applying_deltas();
            controls
        };
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let desktop = vec2(1230., 810.);
        let pos = frame(&mut app, &ctx, desktop, true, vec![])["Enable AI for this workspace"];
        for pressed in [true, false] {
            frame(
                &mut app,
                &ctx,
                desktop,
                true,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(app.ai_enabled());
        for size in [desktop, vec2(390., 844.), vec2(844., 440.)] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.enable_accesskit();
            let mut draw = |events| frame(&mut app, &ctx, size, false, events);
            draw(vec![]);
            let before = draw(vec![]);
            let pos = before["Today"];
            for _ in 0..3 {
                draw(vec![
                    Event::PointerMoved(pos),
                    Event::MouseWheel {
                        unit: MouseWheelUnit::Point,
                        delta: vec2(0., -6.),
                        phase: TouchPhase::Move,
                        source: MouseWheelSource::Trackpad,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            let after = draw(vec![]);
            let offset = before["Today"].y - after["Today"].y;
            assert!(offset > 10., "{size:?} {offset}");
            for label in [
                "Search pages",
                "AI chat",
                "Tasks & reminders",
                "Quick capture",
                "Favorites",
                "Switch workspace",
                "Open Home",
            ] {
                let delta = before[label].y - after[label].y;
                assert!(
                    (delta - offset).abs() <= 1.,
                    "{size:?} {label}: {delta} vs {offset}"
                );
            }
            for label in [
                "Page graph",
                "Settings",
                if size == desktop {
                    "Collapse sidebar"
                } else {
                    "Close pages"
                },
            ] {
                assert_eq!(before[label], after[label], "{size:?} {label}");
            }
            assert!(!after.contains_key("Open Page 099"));
        }
        Ok(())
    }

    #[test]
    fn desktop_navigation_has_stable_rows_and_separate_sections() -> Result<()> {
        use egui::{Event, Pos2, RawInput, pos2, vec2};
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("sidebar.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let mut frame = |events| {
            let out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1230., 810.))),
                    events,
                    ..Default::default()
                },
                |ui| app.sidebar(ui),
            );
            let controls = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    Some((
                        n.label()?.to_owned(),
                        Rect::from_min_max(
                            pos2(b.x0 as f32, b.y0 as f32),
                            pos2(b.x1 as f32, b.y1 as f32),
                        ),
                    ))
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            for shape in &out.shapes {
                if let egui::Shape::Text(t) = &shape.shape {
                    assert!(!t.galley.job.text.starts_with("Ctrl+Shift+"));
                }
            }
            out.drop_without_applying_deltas();
            controls
        };
        frame(vec![]);
        let rest = frame(vec![]);
        let hovered = frame(vec![Event::PointerMoved(rest["Quick capture"].center())]);
        for label in [
            "Today",
            "Tasks & reminders",
            "Quick capture",
            "Open Home",
            "Settings",
        ] {
            assert_eq!(hovered[label], rest[label], "{label}");
            assert!(rest[label].height() >= 35., "{label}");
        }
        assert!(rest["Today"].top() >= rest["Search pages"].bottom() + 8.);
        assert!(rest["Add to workspace"].top() >= rest["Quick capture"].bottom() + 12.);
        assert!(rest["Settings"].bottom() <= 810.);
        Ok(())
    }

    #[test]
    fn sidebar_reserves_room_for_lock_only_for_encrypted_workspaces() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("test.sqlite3"), None, false)?;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520., 420.));
        for encrypted in [false, true] {
            if encrypted {
                app.store
                    .protect(Some((crate::security::Key::new([13; 32]), [51; 16])))?;
            }
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| app.sidebar(ui),
            );
            output.textures_delta.clear();
            let rows: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|entry| {
                    let egui::Shape::Text(text) = &entry.shape else {
                        return None;
                    };
                    let label = text.galley.job.text.as_str();
                    if !matches!(label, "Templates" | "Lock workspace" | "Trash" | "Settings") {
                        return None;
                    }
                    assert!(
                        text.pos.y + text.galley.size().y <= screen.bottom(),
                        "{label} is clipped"
                    );
                    Some(label)
                })
                .collect();
            if encrypted {
                assert_eq!(rows, ["Templates", "Lock workspace", "Trash", "Settings"]);
            } else {
                assert_eq!(rows, ["Templates", "Trash", "Settings"]);
            }
        }
        Ok(())
    }

    #[test]
    fn flattened_tree_preserves_order_and_excludes_hidden_pages_and_records() {
        let mut workspace = Workspace::default();
        let last = workspace.add_page("z", None);
        let parent = workspace.add_page("A", None);
        let child = workspace.add_page("nested", Some(parent));
        let leaf = workspace.add_page("deep", Some(child));
        let hidden = workspace.add_page("trash", Some(parent));
        workspace.pages.get_mut(&hidden).unwrap().trashed = true;
        workspace.add_page("hidden descendant", Some(hidden));
        let mut db = Collection::new("database");
        db.parent = Some(parent);
        db.add_record(&mut workspace.pages, "record");
        let database = db.id;
        workspace.collections.insert(database, db);
        let rows = |closed| {
            Tree::new(&workspace, &closed)
                .entries
                .into_iter()
                .map(|entry| (entry.item.id, entry.depth, entry.folder))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rows(BTreeSet::new()),
            [
                (parent, 0, true),
                (database, 1, false),
                (child, 1, true),
                (leaf, 2, false),
                (last, 0, false),
            ]
        );
        assert_eq!(
            rows(BTreeSet::from([parent])),
            [(parent, 0, true), (last, 0, false)]
        );
    }

    #[test]
    fn large_sidebar_only_draws_viewport_and_refreshes_after_edits_and_toggles() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("tree.sqlite3"), None, false)?;
        let folder = app.recent_page.unwrap();
        for i in 0..2_000 {
            app.workspace.add_page(format!("Page {i}"), Some(folder));
        }
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let rows = |app: &mut Notebook| {
            let mut shown = 0;
            ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                egui::ScrollArea::vertical()
                    .max_height(165.)
                    .show(ui, |ui| {
                        shown = app.show_tree(ui, Rect::NOTHING, true);
                    });
            })
            .drop_without_applying_deltas();
            shown
        };
        let tree = app.tree();
        assert_eq!(tree.entries.len(), 2_001);
        assert!((5..=7).contains(&rows(&mut app)));
        assert!(Arc::ptr_eq(&tree, &app.tree()));
        app.collapsed.insert(folder);
        assert_eq!(rows(&mut app), 1);
        app.collapsed.remove(&folder);
        assert_eq!(app.tree().entries.len(), 2_001);
        app.workspace.pages.get_mut(&folder).unwrap().title = "Updated".into();
        app.mark_dirty();
        assert_eq!(app.tree().entries[0].item.title, "Updated");
        Ok(())
    }
}
