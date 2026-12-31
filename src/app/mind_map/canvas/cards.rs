//! Small, read-only projections of a node's real blocks. Resolve page references
//! on every frame, but never render a referenced editor or follow an embed chain.
use eframe::egui::{self, Color32, FontId, Rect, Ui, Vec2, pos2, text::LayoutJob, vec2};

use super::{Action, database::Database, text::TextScale};
use crate::{
    database_ui::thumbnail,
    editor::TextColorUi as _,
    model::{Block, BlockKind, CalloutTone, Id, Page, Workspace},
    page_icons,
    theme::{self, Icon},
    widgets::WidgetIcon as _,
};

pub(super) const WIDTH: f32 = 210.;
const COVER: f32 = 64.;
const ROW: f32 = 24.;
const PREVIEW: f32 = 240.;

#[derive(Default)]
pub(super) struct Card<'a> {
    rows: Vec<Row<'a>>,
    more: usize,
    cover: Option<(Id, &'a crate::model::Media)>,
    excerpt: bool,
    expanded: Option<(usize, &'a Workspace)>,
}

enum Row<'a> {
    Text(&'a str),
    Database(Database<'a>),
    Block(&'a Block),
    Link(&'a Page, bool),
    Snippet(&'a Page),
}

impl<'a> Card<'a> {
    pub fn push(&mut self, block: &'a Block, workspace: &'a Workspace) {
        if let BlockKind::PageEmbed { page: Some(id) } = block.kind
            && !block.embedded_blocks.is_empty()
            && self.rows.len() < 32
            && let Some(source) = workspace
                .pages
                .get(&id)
                .filter(|_| !workspace.is_hidden(id))
        {
            self.excerpt = true;
            // Keep a link to the source, but do not include its cover, automatic
            // excerpt, or contents of nested embeds.
            self.rows.push(Row::Link(source, false));
            let blocks = source.selected_blocks(&block.embedded_blocks);
            let missing = blocks.len() < block.embedded_blocks.len();
            for b in blocks {
                self.push_one(b, workspace, true);
            }
            if missing {
                if self.rows.len() < 32 {
                    self.rows.push(Row::Text("Selected block unavailable"));
                } else {
                    self.more += 1;
                }
            }
            return;
        }
        self.push_one(block, workspace, false);
    }

    fn push_one(&mut self, block: &'a Block, workspace: &'a Workspace, nested: bool) {
        if matches!(block.kind, BlockKind::Paragraph) && block.text.is_empty() {
            return;
        }
        // Even a fully expanded card fits fewer than 32 rows. Don't resolve
        // every page reference in a long note while panning the canvas.
        if self.rows.len() == 32 {
            self.more += 1;
            return;
        }
        if self.cover.is_none()
            && self.rows.len() < 3
            && matches!(block.kind, BlockKind::Image { .. })
            && let Some(file) = &block.attachment
        {
            self.cover = Some((block.id, &file.bytes));
        }
        self.rows.push(match block.kind {
            BlockKind::PageEmbed { page: Some(id) }
            | BlockKind::PageLink { page: Some(id) }
            | BlockKind::ChildPage { page: id } => {
                match workspace
                    .pages
                    .get(&id)
                    .filter(|_| !workspace.is_hidden(id))
                {
                    Some(page) => Row::Link(
                        page,
                        !nested && matches!(block.kind, BlockKind::PageEmbed { .. }),
                    ),
                    None => Row::Text("Page unavailable"),
                }
            }
            BlockKind::PageEmbed { page: None } | BlockKind::PageLink { page: None } => {
                Row::Text("Choose a page")
            }
            BlockKind::DatabaseView { view } => Database::resolve(workspace, view)
                .map_or(Row::Text("Database unavailable"), Row::Database),
            _ => Row::Block(block),
        });
    }

    pub fn finish(&mut self, page: &'a Page, root: bool) {
        if self.rows.is_empty() {
            self.rows.push(Row::Text(if root {
                page.display_title()
            } else {
                "Empty node"
            }));
        }
        if let Row::Link(link, true) = self.rows[0] {
            if let Some(cover) = &link.cover {
                self.cover = Some((link.id, cover));
            }
            if self.rows.len() == 1 {
                self.rows.push(Row::Snippet(link));
            }
        }
    }

    pub fn expand(&mut self, source: Id, workspace: &'a Workspace) {
        if let Some(i) = self
            .rows
            .iter()
            .position(|row| matches!(row,Row::Link(p,true) if p.id==source))
        {
            if matches!(self.rows.get(i + 1), Some(Row::Snippet(_))) {
                self.rows.remove(i + 1);
            }
            self.expanded = Some((i, workspace));
        }
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded.is_some()
    }

    pub fn size(&self) -> Vec2 {
        let count = self.rows.len().min(if self.excerpt { 7 } else { 4 });
        let mut size = vec2(
            WIDTH,
            (ROW * count as f32 + 20.).max(60.) + if self.cover.is_some() { COVER } else { 0. },
        );
        for row in &self.rows {
            if let Row::Database(db) = row {
                size.x = size.x.max(db.width());
                size.y = (size.y + db.height() - ROW).min(690.);
            }
        }
        if let Some((i, _)) = self.expanded {
            size.x = size.x.max(360.);
            // Leave room for the overflow hint when following rows are hidden.
            let required = i + 1 + usize::from(i + 1 < self.rows.len() + self.more);
            size.y += PREVIEW + ROW * required.saturating_sub(count) as f32;
        }
        size
    }

    pub fn title(&self) -> String {
        self.rows[0].describe(1).1
    }

    pub fn link(&self) -> Option<&Page> {
        self.rows.iter().find_map(|r| {
            if let Row::Link(page, _) = r {
                Some(*page)
            } else {
                None
            }
        })
    }

    pub fn paint(
        &self,
        ui: &mut Ui,
        id: egui::Id,
        rect: Rect,
        accent: Color32,
        zoom: f32,
        databases: &mut crate::database_ui::DatabaseUi,
    ) -> Option<Action> {
        if zoom < 0.32 {
            return None;
        }
        let colors = theme::palette();
        let mut body = rect;
        if let Some((source, cover)) = self.cover {
            // A collapsed card still needs room for its label. In a taller
            // card give the artwork some of the additional vertical space.
            let available = rect.height() / zoom;
            let height =
                (available - (self.size().y - COVER)).min((available * 0.45).clamp(COVER, 160.));
            if height >= 24. && height * zoom >= 12. {
                body.min.y += height * zoom;
                thumbnail(
                    ui,
                    source,
                    cover,
                    Rect::from_min_max(rect.min, body.right_top()),
                );
            }
        }

        // Reserve one line for each visible block before wrapping a long one.
        // Only the camera zoom scales the type, icons and interaction targets.
        let preview = if self.is_expanded() { PREVIEW } else { 0. };
        let capacity = ((body.height() / zoom - preview - 12. + 0.01) / ROW).floor() as usize;
        let count = self.rows.len() + self.more;
        let visible = if count > capacity {
            capacity.saturating_sub(1).max(1)
        } else {
            count
        };
        let visible = visible.min(self.rows.len());
        let hidden = count - visible;
        let lines = visible + usize::from(hidden > 0);
        let spare = (body.height() / zoom - preview - ROW * lines as f32).max(0.);
        let inset = (spare * 0.5).min(10.);
        let mut extra = spare - 2. * inset;
        let db_extra_needed: f32 = self
            .rows
            .iter()
            .take(visible)
            .map(|r| {
                if let Row::Database(db) = r {
                    db.height() - ROW
                } else {
                    0.
                }
            })
            .sum();
        let db_scale = if db_extra_needed > 0. {
            (extra / db_extra_needed).min(1.)
        } else {
            0.
        };
        extra = (extra - db_extra_needed * db_scale).max(0.);
        let mut y = body.top() + (inset + ROW * 0.5) * zoom;
        let left = body.left() + 15. * zoom;
        let p = ui.painter().with_clip_rect(body);
        let text_scale = TextScale::new(&p, zoom);
        let mut opened = None;
        for (i, row) in self.rows.iter().take(visible).enumerate() {
            if let Row::Database(db) = row {
                let height = (ROW + (db.height() - ROW) * db_scale) * zoom;
                let rect = Rect::from_min_size(
                    pos2(left, y - ROW * zoom / 2.),
                    vec2((body.right() - left - 12. * zoom).max(0.), height),
                );
                opened = db
                    .paint(ui, id.with(("db", i)), rect, zoom, databases)
                    .or(opened);
                y += height;
                continue;
            }
            let kind = match row {
                Row::Block(b) => Some(b.kind),
                _ => None,
            };
            let heading = i == 0 || kind.is_some_and(BlockKind::regular_heading);
            let code = matches!(kind, Some(BlockKind::Code { .. }));
            let font = if code {
                FontId::monospace(13.)
            } else if heading {
                theme::bold(15.)
            } else {
                FontId::proportional(13.)
            };
            let line = if heading { 20. } else { 18. };
            let max_rows = if count == 1 && !self.is_expanded() {
                ((body.height() / zoom - 12.) / line).floor().max(1.) as usize
            } else {
                1 + (extra / line).floor() as usize
            };
            let (icon, text) = row.describe(max_rows);
            let color = match kind {
                Some(BlockKind::Checklist { checked: true }) => colors.muted,
                _ if heading => colors.ink,
                _ => colors.nav_text,
            };
            let x = left + if icon.is_some() { 22. * zoom } else { 0. };
            let right = body.right()
                - if matches!(row, Row::Link(_, true)) {
                    68.
                } else if matches!(row, Row::Link(..)) {
                    38.
                } else {
                    15.
                } * zoom;
            let mut job = LayoutJob::simple(text, font, color, (right - x).max(1.));
            job.wrap.max_rows = max_rows;
            job.wrap.break_anywhere = max_rows == 1;
            job.sections[0].format.line_height = Some(line);
            job.sections[0].format.italics = kind == Some(BlockKind::Quote);
            let galley = text_scale.layout(&p, job);
            let wrap = galley.rows.len().saturating_sub(1) as f32 * line;
            if count == 1 && !self.is_expanded() {
                y = body.center().y - wrap * zoom * 0.5;
            }
            if let Some(icon) = icon {
                let size = 16. * zoom;
                let icon_box =
                    Rect::from_center_size(pos2(left + size * 0.5, y), Vec2::splat(size));
                if let Row::Link(page, _) = row {
                    page_icons::image(ui, page.icon.as_deref(), icon, size, accent)
                        .paint_at(ui, icon_box);
                } else {
                    let tint = match kind {
                        Some(
                            BlockKind::Callout {
                                tone: CalloutTone::Tip,
                            }
                            | BlockKind::Checklist { checked: true },
                        ) => colors.success,
                        Some(BlockKind::Callout {
                            tone: CalloutTone::Warning,
                        }) => colors.warning,
                        _ => accent,
                    };
                    if let Row::Block(block) = row
                        && matches!(block.kind, BlockKind::Callout { .. })
                    {
                        let tint = block.background.map_or(tint, |c| c.foreground());
                        page_icons::image(ui, block.callout_icon.as_deref(), icon, size, tint)
                            .paint_at(ui, icon_box);
                    } else {
                        theme::icon(ui, icon, size)
                            .tint(tint)
                            .paint_at(ui, icon_box);
                    }
                }
            }
            if let Row::Link(page, embed) = row {
                if *embed {
                    let expanded = self.expanded.is_some_and(|(index, _)| index == i);
                    let center = pos2(right + 14. * zoom, y);
                    let hit = Rect::from_center_size(center, vec2(26., ROW) * zoom).intersect(body);
                    let label = if expanded {
                        "Collapse page"
                    } else {
                        "Show full page"
                    };
                    let button = ui
                        .interact(hit, id.with(("expand", i)), egui::Sense::click())
                        .accessible_name(label)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(label);
                    if button.clicked() {
                        ui.data_mut(|data| {
                            let key = id.with("expanded-source");
                            if expanded {
                                data.remove::<Id>(key);
                            } else {
                                data.insert_temp(key, page.id);
                            }
                        });
                        ui.ctx().request_repaint();
                    }
                    let icon = if expanded {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    };
                    theme::icon(ui, icon, 16. * zoom)
                        .tint(accent)
                        .paint_at(ui, Rect::from_center_size(center, Vec2::splat(16. * zoom)));
                }
                let center = pos2(body.right() - 21. * zoom, y);
                let hit_height = if count == 1 && !self.is_expanded() {
                    40.
                } else {
                    ROW
                };
                let hit =
                    Rect::from_center_size(center, vec2(36., hit_height) * zoom).intersect(body);
                let response = ui
                    .interact(hit, id.with(("open", i)), egui::Sense::click())
                    .accessible_name(format!("Open {}", page.display_title()))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Open linked page");
                if response.hovered() || response.has_focus() {
                    p.rect_filled(hit.shrink(1.), 5., colors.accent.gamma_multiply(0.15));
                }
                if response.clicked() {
                    opened = Some(Action::Open(page.id));
                }
                let icon_box = Rect::from_center_size(center, Vec2::splat(14. * zoom));
                theme::icon(ui, Icon::ExternalLink, 14. * zoom)
                    .tint(accent)
                    .paint_at(ui, icon_box);
            }
            text_scale.draw(
                &p,
                pos2(x, y + wrap * zoom * 0.5),
                egui::Align2::LEFT_CENTER,
                galley,
                color,
            );
            y += (ROW + wrap) * zoom;
            extra = (extra - wrap).max(0.);
            if let Some((index, w)) = self.expanded
                && i == index
                && let Row::Link(page, _) = row
            {
                let area = Rect::from_min_size(
                    pos2(left, y - ROW * zoom / 2.),
                    vec2(body.width() - 30. * zoom, PREVIEW * zoom),
                );
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(id.with(("page", page.id)))
                        .max_rect(area),
                );
                child.shrink_clip_rect(area);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(&mut child, |ui| {
                        opened =
                            super::super::read_only_page(ui, page, w, Some(databases)).or(opened);
                    });
                y += PREVIEW * zoom;
            }
        }
        if hidden > 0 {
            let job = LayoutJob::simple(
                format!("+{hidden} more"),
                FontId::proportional(12.),
                colors.muted,
                f32::INFINITY,
            );
            text_scale.draw(
                &p,
                pos2(left, y),
                egui::Align2::LEFT_CENTER,
                text_scale.layout(&p, job),
                colors.muted,
            );
        }
        opened
    }
}

impl Row<'_> {
    fn describe(&self, lines: usize) -> (Option<Icon>, String) {
        let limit = 256 * lines;
        match self {
            Self::Text(s) => (None, s.chars().take(limit).collect()),
            Self::Database(db) => (Some(Icon::Table), db.name().chars().take(limit).collect()),
            Self::Block(block) => describe(block, limit),
            Self::Link(page, _) => (
                Some(if page.mind_map.is_some() {
                    super::super::ICON
                } else {
                    Icon::FileText
                }),
                page.display_title().chars().take(limit).collect(),
            ),
            Self::Snippet(page) => {
                if let Some(map) = &page.mind_map {
                    let n = map.nodes.len();
                    return (
                        None,
                        if n == 1 {
                            "1 node".into()
                        } else {
                            format!("{n} nodes")
                        },
                    );
                }
                let mut summary = String::new();
                for block in page
                    .blocks
                    .iter()
                    .filter(|b| !b.text.is_empty())
                    .take(lines)
                {
                    if !summary.is_empty() {
                        summary.push('\n');
                    }
                    summary.push_str(&describe(block, limit).1);
                    if summary.len() >= limit {
                        break;
                    }
                }
                if summary.is_empty() {
                    summary = match page.blocks.as_slice() {
                        [] => "Empty page".into(),
                        [block] if block.kind == BlockKind::Paragraph => "Empty page".into(),
                        [block] => describe(block, limit).1,
                        blocks => format!("{} blocks", blocks.len()),
                    };
                }
                (None, summary)
            }
        }
    }
}

fn describe(block: &Block, limit: usize) -> (Option<Icon>, String) {
    use BlockKind::*;
    let (icon, fallback) = match block.kind {
        Widget(kind) => (kind.icon(), kind.label()),
        Checklist { checked } => (
            if checked {
                Icon::CheckSquare
            } else {
                Icon::Glyph("square")
            },
            "To-do",
        ),
        Bullet => (Icon::Glyph("dot"), "List"),
        Numbered => (Icon::ListOrdered, "List"),
        Quote => (Icon::Quote, "Quote"),
        Code { .. } => (Icon::SquareCode, "Code"),
        Callout { tone } => (
            Icon::Glyph(match tone {
                CalloutTone::Note => "info",
                CalloutTone::Tip => "lightbulb",
                CalloutTone::Warning => "triangle-exclamation-point",
            }),
            "Callout",
        ),
        Toggle { .. } | ToggleHeading { .. } => (Icon::ChevronRight, "Toggle"),
        Progress => (Icon::Chart, "Progress"),
        Bookmark => {
            if let Some(title) = block.bookmark.as_ref().and_then(|b| b.title.as_deref()) {
                return (Some(Icon::Bookmark), title.chars().take(limit).collect());
            }
            (Icon::Bookmark, "Bookmark")
        }
        Image { .. } => (Icon::Image, "Image"),
        File => (Icon::FileText, "File"),
        Divider => (Icon::Minus, "Divider"),
        TableOfContents => (Icon::List, "Table of contents"),
        DatabaseView { .. } => (Icon::Table, "Database"),
        ChildPage { .. } | PageLink { .. } | PageEmbed { .. } => (Icon::Link, "Page"),
        Paragraph => (Icon::Pilcrow, "Empty node"),
        Heading1 | Heading2 | Heading3 => (Icon::Pilcrow, "Heading"),
    };
    let icon = (!matches!(block.kind, Paragraph | Heading1 | Heading2 | Heading3)).then_some(icon);
    let text: String = block
        .text
        .runs
        .iter()
        .flat_map(|run| run.text.chars())
        .take(limit)
        .map(|c| {
            if c.is_whitespace() && c != '\n' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let text = if text.trim().is_empty() {
        block
            .attachment
            .as_ref()
            .map_or(fallback, |f| f.name.as_str())
            .chars()
            .take(limit)
            .collect()
    } else {
        text
    };
    (icon, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RichText;

    #[test]
    fn growing_a_card_wraps_text_and_reveals_blocks_without_magnifying_them() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let workspace = Workspace::default();
        let mut page = Page::new("Plan");
        let title = "A long title that wraps onto several lines in a narrow node";
        page.blocks = [title, "One", "Two", "Three", "Four", "Five"]
            .into_iter()
            .map(|text| {
                let mut b = Block::of(BlockKind::Paragraph);
                b.text = RichText::from_plain(text);
                b
            })
            .collect();
        let mut card = Card::default();
        for block in &page.blocks {
            card.push(block, &workspace);
        }
        card.finish(&page, true);

        for (size, zoom, hidden, wrapped) in [
            (vec2(144., 60.), 1., true, false),
            (card.size(), 1., true, false),
            (vec2(260., 300.), 1., false, true),
            (vec2(260., 300.), 0.75, false, true),
            (vec2(700., 300.), 1., false, false),
        ] {
            let rect = Rect::from_min_size(pos2(20., 20.), size * zoom);
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                card.paint(
                    ui,
                    egui::Id::unique("card"),
                    rect,
                    theme::palette().accent,
                    zoom,
                    &mut Default::default(),
                );
            });
            let mut labels = Vec::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(t) = &shape.shape {
                    let galley = &t.galley;
                    assert!(rect.expand(1.).contains_rect(
                        shape.transform_after_tessellation
                            * Rect::from_min_size(t.pos, galley.size())
                    ));
                    labels.push(galley.job.text.as_str());
                    if galley.job.text == title {
                        assert_eq!(
                            galley.job.sections[0].format.font_id.size
                                * shape.transform_after_tessellation.scaling,
                            15. * zoom
                        );
                        assert_eq!(galley.rows.len() > 1, wrapped);
                    }
                }
            }
            assert_eq!(labels.first(), Some(&title));
            assert_eq!(labels.contains(&"Five"), !hidden);
            assert_eq!(labels.iter().any(|s| s.ends_with(" more")), hidden);
            output.drop_without_applying_deltas();
        }
    }
}
