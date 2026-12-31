use super::*;
use crate::{
    model::{Link, Page, RichText, new_id},
    storage::Version,
};
use std::{collections::BTreeMap, sync::Arc};

mod panel;
pub(super) mod preview;

/// Only the page's own content travels through history. Replaying an old
/// layout must not take ownership of blocks or children moved elsewhere.
fn restored(workspace: &Workspace, mut saved: Page) -> Result<Page> {
    let current = workspace.pages.get(&saved.id).context("Page was removed")?;
    anyhow::ensure!(
        !workspace.is_hidden(saved.id) && !current.locked,
        "Unlock or restore this page first."
    );
    let id = saved.id;
    saved.parent = current.parent;
    saved.position = current.position;
    saved.wide = current.wide;
    saved.trashed = current.trashed;
    saved.locked = current.locked;
    let mut taken = BTreeSet::new();
    for other in workspace.pages.values().filter(|p| p.id != id) {
        other.visit_blocks(&mut |b| {
            taken.insert(b.id);
            if let Some(w) = &b.widget {
                taken.extend(w.panels().iter().map(|p| p.id));
            }
        });
    }
    let mut restored_ids = BTreeMap::new();
    saved.visit_blocks(&mut |b| {
        restored_ids.insert(
            b.id,
            if taken.contains(&b.id) {
                new_id()
            } else {
                b.id
            },
        );
    });
    if let Some(map) = &mut saved.mind_map {
        map.owners = std::mem::take(&mut map.owners)
            .into_iter()
            .filter_map(|(block, node)| restored_ids.get(&block).map(|id| (*id, node)))
            .collect();
    }
    saved.visit_blocks_mut(&mut |block| {
        block.id = restored_ids[&block.id];
        if let Some(crate::widgets::Widget::PdfExcerpt(clip)) = block.widget.as_deref()
            && let Some(new) = clip.source.and_then(|source| restored_ids.get(&source))
            && let Some(crate::widgets::Widget::PdfExcerpt(clip)) =
                block.widget.as_mut().map(Arc::make_mut)
        {
            clip.source = Some(*new);
        }
        if let Some(widget) = block.widget.as_mut().filter(|w| !w.panels().is_empty()) {
            for p in Arc::make_mut(widget).panels_mut() {
                if taken.contains(&p.id) {
                    p.id = new_id();
                }
            }
        }
        match block.kind {
            BlockKind::ChildPage { page }
            | BlockKind::PageEmbed { page: Some(page) }
            | BlockKind::PageLink { page: Some(page) }
                if !workspace.pages.contains_key(&page) =>
            {
                block.kind = BlockKind::Paragraph;
                block.embedded_blocks.clear();
                block.text = RichText::from_plain("[Removed page]");
            }
            // A block moved to a different page can have the same ID as a
            // block recreated in this snapshot. Leave external embeds alone.
            BlockKind::PageEmbed { page: Some(page) } if page == id => {
                for target in &mut block.embedded_blocks {
                    if let Some(recreated) = restored_ids.get(target) {
                        *target = *recreated;
                    }
                }
            }
            BlockKind::ChildPage { page } if workspace.parent(page) != Some(id) => {
                block.kind = BlockKind::PageLink { page: Some(page) };
            }
            BlockKind::DatabaseView { view }
                if !workspace
                    .collections
                    .values()
                    .any(|db| db.views.iter().any(|v| v.id == view)) =>
            {
                block.kind = BlockKind::Paragraph;
                block.text = RichText::from_plain("[Removed database view]");
            }
            _ => {}
        }
        for run in &mut block.text.runs {
            match &mut run.marks.link {
                Some(Link::Page(target)) if !workspace.pages.contains_key(target) => {
                    run.marks.link = None
                }
                Some(Link::Database(target)) if !workspace.collections.contains_key(target) => {
                    run.marks.link = None
                }
                Some(Link::Block(target)) => {
                    if let Some(new) = restored_ids.get(target) {
                        *target = *new;
                    } else if !taken.contains(target) {
                        run.marks.link = None;
                    }
                }
                _ => {}
            }
        }
    });
    crate::widgets::refresh_synced(&mut saved, workspace);
    Ok(saved)
}

// A text projection for comparison only. The saved data retains full rich
// content, attachments and widget state independent of this presentation.
pub(super) fn outline(workspace: &Workspace, page: &Page) -> String {
    use std::fmt::Write;
    let mut out = format!("# {}\n", page.display_title());
    page.visit_blocks(&mut |b| {
        let indent = "  ".repeat(usize::from(b.depth));
        out.push_str(&indent);
        match b.kind {
            BlockKind::Paragraph => {}
            BlockKind::ChildPage { page }
            | BlockKind::PageEmbed { page: Some(page) }
            | BlockKind::PageLink { page: Some(page) } => {
                let source = workspace
                    .pages
                    .get(&page)
                    .filter(|_| !workspace.is_hidden(page));
                let _ = write!(
                    out,
                    "↗ {}",
                    source.map_or("Removed page", Page::display_title)
                );
                if let Some(source) = source
                    && !b.embedded_blocks.is_empty()
                {
                    let mut pending = b.embedded_blocks.iter().copied().collect::<BTreeSet<_>>();
                    let mut positions = Vec::new();
                    let mut index = 0;
                    source.visit_blocks(&mut |source_block| {
                        index += 1;
                        if pending.remove(&source_block.id) {
                            positions.push(index.to_string());
                        }
                    });
                    if !positions.is_empty() {
                        let unit = if positions.len() == 1 {
                            "block"
                        } else {
                            "blocks"
                        };
                        let _ = write!(out, " · {unit} {}", positions.join(", "));
                    }
                    if !pending.is_empty() {
                        let _ = write!(out, " · {} unavailable", pending.len());
                    }
                }
            }
            BlockKind::DatabaseView { view } => {
                let title = workspace
                    .collections
                    .values()
                    .find(|db| db.views.iter().any(|v| v.id == view))
                    .map(database_title);
                let _ = write!(
                    out,
                    "[Database] {}",
                    title.as_deref().unwrap_or("Removed view")
                );
            }
            BlockKind::Widget(kind) => {
                let _ = write!(out, "[{}] ", kind.label());
                if let Some(widget) = &b.widget
                    && widget.panels().is_empty()
                {
                    out.push_str(&widget.search_text());
                }
            }
            BlockKind::Checklist { checked } => out.push_str(if checked { "[x] " } else { "[ ] " }),
            BlockKind::Heading1 => out.push_str("# "),
            BlockKind::Heading2 => out.push_str("## "),
            BlockKind::Heading3 => out.push_str("### "),
            BlockKind::Bullet => out.push_str("• "),
            BlockKind::Quote => out.push_str("> "),
            BlockKind::Divider => out.push_str("———"),
            BlockKind::Numbered => out.push_str("1. "),
            BlockKind::Toggle { .. } | BlockKind::ToggleHeading { .. } => out.push_str("▸ "),
            BlockKind::Code { language } => {
                let _ = write!(out, "[{}] ", language.label());
            }
            BlockKind::Callout { tone } => {
                let _ = write!(out, "[{tone:?}] ");
            }
            BlockKind::Image { .. } => out.push_str("[Image] "),
            BlockKind::File => out.push_str("[File] "),
            BlockKind::Bookmark => out.push_str("[Bookmark] "),
            BlockKind::Progress => out.push_str("[Progress] "),
            BlockKind::TableOfContents => out.push_str("[Table of contents]"),
            BlockKind::PageEmbed { page: None } => out.push_str("[Embedded page]"),
            BlockKind::PageLink { page: None } => out.push_str("[Page link]"),
        }
        for file in b.attachment.iter().chain(&b.secondary) {
            let _ = write!(out, "{} ({} bytes) ", file.name, file.bytes.len());
        }
        for run in &b.text.runs {
            let m = &run.marks;
            let mut tags = String::new();
            for (enabled, tag) in [
                (m.bold, "**"),
                (m.italic, "_"),
                (m.strike, "~~"),
                (m.underline, "__"),
                (m.code, "`"),
            ] {
                if enabled {
                    tags.push_str(tag);
                }
            }
            if let Some(color) = m.color {
                let _ = write!(out, "[{color:?}] ");
            }
            if let Some(color) = m.highlight {
                let _ = write!(out, "[{color:?} highlight] ");
            }
            out.push_str(&tags);
            out.push_str(&run.text);
            out.extend(tags.chars().rev());
            if let Some(link) = &m.link {
                let target = match link {
                    Link::Url(url) => url.as_str(),
                    Link::Page(id) | Link::Database(id) => workspace.item_name(*id),
                    Link::Block(id) => {
                        let _ = write!(out, " (parchment://block/{id})");
                        continue;
                    }
                };
                let _ = write!(out, " ({target})");
            }
        }
        out.push('\n');
    });
    out
}

struct Preview {
    id: i64,
    page: Page,
    text: String,
}

pub(super) struct History {
    id: Id,
    versions: Vec<Version>,
    preview: Option<Preview>,
    current: String,
    name: String,
    mode: Mode,
    confirm: bool,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Preview,
    Changes,
    Split,
}

impl History {
    fn select(&mut self, app: &Notebook, version: i64) -> Result<()> {
        self.confirm = false;
        self.preview = None;
        let page = app.store.read_version(self.id, version)?;
        self.preview = Some(Preview {
            id: version,
            text: outline(&app.workspace, &page),
            page,
        });
        Ok(())
    }

    fn save(&mut self, app: &mut Notebook) -> Result<()> {
        anyhow::ensure!(app.flush(), "Save the workspace before creating a version.");
        let page = app
            .workspace
            .pages
            .get(&self.id)
            .context("Page was removed")?;
        let saved = app.store.save_version(page, &self.name)?;
        self.name.clear();
        self.versions = app.store.versions(self.id)?;
        self.current = outline(&app.workspace, page);
        self.select(app, saved)?;
        self.mode = Mode::Preview;
        self.error = None;
        Ok(())
    }
}

impl Notebook {
    pub(super) fn open_history(&mut self, id: Id) {
        if !self.flush() {
            return;
        }
        let Some(page) = self.workspace.pages.get(&id) else {
            return;
        };
        let versions = match self.store.versions(id) {
            Ok(versions) => versions,
            Err(e) => {
                self.status = Some(Notice::error("Couldn’t load page history", e.to_string()));
                return;
            }
        };
        let mut history = History {
            id,
            versions,
            current: outline(&self.workspace, page),
            name: String::new(),
            preview: None,
            mode: Mode::Preview,
            confirm: false,
            error: None,
        };
        if let Some(version) = history.versions.first()
            && let Err(error) = history.select(self, version.id)
        {
            history.error = Some(error.to_string());
        }
        self.page_history = Some(history);
    }

    fn restore_version(&mut self, saved: Page) -> Result<()> {
        anyhow::ensure!(
            self.flush(),
            "Save the workspace before restoring a version."
        );
        let id = saved.id;
        let mut next = self.workspace.clone();
        next.pages.insert(id, restored(&self.workspace, saved)?);
        next.validate()?;
        self.store
            .save_version(&self.workspace.pages[&id], "Before restore")?;
        self.workspace = next;
        for tab in &mut self.tabs.items {
            if matches!(tab.route, Route::Page(p) | Route::Record { page: p, .. } if p == id) {
                tab.editor.close_find();
                tab.editor.restore_selection(None);
                tab.locked_preview = None;
            }
        }
        if !matches!(self.route(), Route::Page(p) | Route::Record { page: p, .. } if p == id) {
            self.navigate(Route::Page(id));
        }
        self.status = Some(Notice::success(
            "Page restored",
            "The previous version is in Page history.",
        ));
        self.last_typing = None;
        Ok(())
    }

    pub(super) fn history_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut history) = self.page_history.take() else {
            return;
        };
        let mut open = true;
        let modal = egui::Modal::new(egui::Id::unique("page-history"))
            .frame(dialog::frame())
            .backdrop_color(egui::Color32::from_black_alpha(148))
            .show(ctx, |ui| {
                if let Err(e) = history.draw(ui, self, &mut open) {
                    history.error = Some(format!("{e:#}"));
                    ui.colored_label(theme::palette().danger, history.error.as_deref().unwrap());
                }
            });
        if open && !modal.should_close() {
            self.page_history = Some(history);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Block;

    #[test]
    fn saving_a_named_version_selects_it_without_replacing_page_contents() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("versions.sqlite3"), None, false)?;
        let id = app.recent_page.unwrap();
        app.open_history(id);
        let mut history = app.page_history.take().unwrap();
        assert!(history.versions.is_empty());
        history.name = "First draft".into();
        history.save(&mut app)?;
        let first = history.versions[0].id;
        assert_eq!(history.versions[0].name.as_deref(), Some("First draft"));
        assert_eq!(history.preview.as_ref().unwrap().id, first);
        assert!(history.name.is_empty());
        app.workspace.pages.get_mut(&id).unwrap().title = "A new title".into();
        app.mark_dirty();
        history.save(&mut app)?;
        assert_eq!(history.versions[0].name.as_deref(), Some("Saved version"));
        assert_ne!(history.preview.as_ref().unwrap().id, first);
        history.confirm = true;
        history.select(&app, first)?;
        assert!(!history.confirm);
        assert_eq!(history.preview.as_ref().unwrap().page.title, "Home");
        assert_eq!(app.workspace.pages[&id].title, "A new title");
        Ok(())
    }

    #[test]
    fn history_stays_centered_and_sized_across_modes_at_compact_widths() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("layout.sqlite3"), None, false)?;
        let page = app.recent_page.unwrap();
        app.store
            .save_version(&app.workspace.pages[&page], "Original")?;
        app.workspace.pages.get_mut(&page).unwrap().title = "Long title ".repeat(80);
        app.mark_dirty();
        app.open_history(page);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        for size in [
            egui::vec2(1240., 760.),
            egui::vec2(520., 420.),
            egui::vec2(890., 340.),
        ] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut previous = None;
            for (mode, confirm) in [
                (Mode::Preview, false),
                (Mode::Changes, false),
                (Mode::Split, false),
                (Mode::Split, true),
            ] {
                let history = app.page_history.as_mut().unwrap();
                history.mode = mode;
                history.confirm = confirm;
                for _ in 0..3 {
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        },
                        |_| app.history_dialog(&ctx),
                    )
                    .drop_without_applying_deltas();
                }
                let area = ctx
                    .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
                    .unwrap();
                assert!(screen.contains_rect(area), "{screen:?} vs {area:?}");
                assert!(area.center().distance(screen.center()) <= 1.);
                assert_eq!(area, *previous.get_or_insert(area));
            }
        }
        Ok(())
    }

    #[test]
    fn restored_internal_links_follow_recreated_blocks() -> Result<()> {
        let mut w = Workspace::default();
        let owner = w.add_page("Source", None);
        let other = w.add_page("Other", None);
        let target = w.pages[&other].blocks[0].clone();
        let mut earlier = w.pages[&owner].clone();
        earlier.blocks[0].text = RichText::from_plain("See target");
        earlier.blocks[0].text.runs[0].marks.link = Some(Link::Block(target.id));
        earlier.blocks.push(target.clone());
        let result = restored(&w, earlier)?;
        assert_ne!(result.blocks[1].id, target.id);
        assert_eq!(
            result.blocks[0].text.runs[0].marks.link,
            Some(Link::Block(result.blocks[1].id))
        );
        Ok(())
    }

    #[test]
    fn restoring_selections_preserves_external_ids_and_drops_missing_pages() -> Result<()> {
        let mut w = Workspace::default();
        let owner = w.add_page("Board", None);
        let source = w.add_page("Plan", None);
        let moved = w.pages[&source].blocks[0].clone();
        let mut earlier = w.pages[&owner].clone();
        let mut embed = Block::of(BlockKind::PageEmbed { page: Some(source) });
        embed.embedded_blocks.push(moved.id);
        earlier.blocks = vec![embed.clone(), moved.clone()];
        let mut internal = embed;
        internal.kind = BlockKind::PageEmbed { page: Some(owner) };
        earlier.blocks.push(internal);
        let result = restored(&w, earlier.clone())?;
        assert_ne!(result.blocks[1].id, moved.id);
        assert_eq!(result.blocks[0].embedded_blocks, [moved.id]);
        assert_eq!(result.blocks[2].embedded_blocks, [result.blocks[1].id]);
        assert!(outline(&w, &result).contains("Plan · block 1"));
        w.pages.remove(&source);
        let result = restored(&w, earlier)?;
        assert_eq!(result.blocks[0].kind, BlockKind::Paragraph);
        assert!(result.blocks[0].embedded_blocks.is_empty());
        Ok(())
    }

    #[test]
    fn restore_does_not_move_children_or_take_back_transferred_blocks() -> Result<()> {
        let mut w = Workspace::default();
        let owner = w.add_page("Notes", None);
        let destination = w.add_page("Folder", None);
        let child = w.add_page("Linked", Some(owner));
        let mut earlier = w.pages[&owner].clone();
        earlier.blocks = vec![Block::in_layout(vec![Block::of(BlockKind::ChildPage {
            page: child,
        })])];
        w.pages.get_mut(&destination).unwrap().blocks = earlier.blocks.clone();
        w.pages.get_mut(&child).unwrap().parent = Some(destination);
        w.pages.get_mut(&owner).unwrap().position = 8;
        let result = restored(&w, earlier.clone())?;
        assert_eq!(result.position, 8);
        assert_ne!(result.blocks[0].id, earlier.blocks[0].id);
        assert!(
            result
                .find_block(|b| b.kind == BlockKind::PageLink { page: Some(child) })
                .is_some()
        );
        w.pages.insert(owner, result);
        w.validate()?;
        w.pages.get_mut(&owner).unwrap().locked = true;
        assert!(restored(&w, earlier).is_err());
        Ok(())
    }

    #[test]
    fn restore_preserves_the_displaced_content_and_can_be_undone() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("restore.sqlite3"), None, false)?;
        let id = app.recent_page.unwrap();
        let original = app.workspace.pages[&id].clone();
        app.workspace.pages.get_mut(&id).unwrap().title = "Recent".into();
        app.mark_dirty();
        app.open_history(id);
        assert!(app.page_history.is_some());
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        for mode in [Mode::Preview, Mode::Changes, Mode::Split] {
            app.page_history.as_mut().unwrap().mode = mode;
            ctx.run_ui(Default::default(), |_| app.history_dialog(&ctx))
                .drop_without_applying_deltas();
        }
        let before = app.snapshot();
        app.restore_version(original.clone())?;
        assert_eq!(app.workspace.pages[&id], original);
        let versions = app.store.versions(id)?;
        assert_eq!(versions[0].name.as_deref(), Some("Before restore"));
        assert_eq!(app.store.read_version(id, versions[0].id)?.title, "Recent");
        app.record_edit(before, false);
        app.history(false);
        assert_eq!(app.workspace.pages[&id].title, "Recent");
        Ok(())
    }
}
