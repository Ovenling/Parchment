//! A history snapshot is read-only. Use document typography and genuine block
//! icons without instantiating editors or running actions from an old version.
use super::*;
use crate::model::{Block, HeadingLevel};
use crate::{editor::TextColorUi as _, widgets::WidgetIcon as _};
use egui::{
    FontId, Label, Stroke,
    text::{LayoutJob, TextFormat},
};

fn rich_text(block: &Block) -> LayoutJob {
    let heading = block.kind.heading_level();
    let size = match heading {
        Some(HeadingLevel::One) => 20.,
        Some(HeadingLevel::Two) => 18.,
        Some(HeadingLevel::Three) => 16.,
        None => 15.,
    };
    let done = matches!(block.kind, BlockKind::Checklist { checked: true });
    let mut job = LayoutJob::default();
    for run in &block.text.runs {
        let marks = &run.marks;
        let link = marks.link.is_some() || marks.footnote.is_some();
        let code = marks.code || matches!(block.kind, BlockKind::Code { .. });
        let font_id = if code {
            FontId::monospace(14.)
        } else if heading.is_some() || marks.bold {
            bold(size)
        } else {
            FontId::proportional(size)
        };
        let color = if let Some(color) = marks.color {
            color.foreground()
        } else if link {
            theme::palette().accent
        } else if done {
            theme::palette().muted
        } else if heading.is_some() {
            theme::palette().ink
        } else {
            theme::palette().nav_text
        };
        let stroke = Stroke::new(1., color);
        job.append(
            &run.text,
            0.,
            TextFormat {
                color,
                font_id,
                italics: marks.italic || block.kind == BlockKind::Quote,
                background: marks
                    .highlight
                    .or(block.background)
                    .map(|c| c.background())
                    .unwrap_or(if code {
                        theme::palette().control
                    } else {
                        egui::Color32::TRANSPARENT
                    }),
                underline: if link || marks.underline {
                    stroke
                } else {
                    Stroke::NONE
                },
                strikethrough: if done || marks.strike {
                    stroke
                } else {
                    Stroke::NONE
                },
                ..Default::default()
            },
        );
    }
    job
}

fn icon(kind: BlockKind) -> Option<Icon> {
    Some(match kind {
        BlockKind::Checklist { checked: true } => Icon::CheckSquare,
        BlockKind::Checklist { checked: false } => Icon::Glyph("square"),
        BlockKind::Bullet => Icon::Glyph("dot"),
        BlockKind::Callout { .. } => Icon::Glyph("info"),
        BlockKind::Quote => Icon::Quote,
        BlockKind::Toggle { .. } | BlockKind::ToggleHeading { .. } => Icon::ChevronDown,
        BlockKind::ChildPage { .. } | BlockKind::PageEmbed { .. } | BlockKind::PageLink { .. } => {
            Icon::FileSymlink
        }
        BlockKind::DatabaseView { .. } => Icon::Table,
        BlockKind::Bookmark => Icon::Bookmark,
        BlockKind::TableOfContents => Icon::List,
        BlockKind::Image { .. } => Icon::Image,
        BlockKind::File => Icon::Glyph("paperclip"),
        BlockKind::Widget(k) => k.icon(),
        BlockKind::Progress => Icon::Glyph("list-checks"),
        BlockKind::Code { .. } => Icon::SquareCode,
        _ => return None,
    })
}

fn description(w: &Workspace, block: &Block) -> Option<String> {
    let label = match block.kind {
        BlockKind::PageEmbed { page: Some(page) }
        | BlockKind::PageLink { page: Some(page) }
        | BlockKind::ChildPage { page } => {
            return Some(
                w.pages
                    .get(&page)
                    .map_or("Removed page", Page::display_title)
                    .to_owned(),
            );
        }
        BlockKind::PageEmbed { page: None } => "Embedded page",
        BlockKind::PageLink { page: None } => "Page link",
        BlockKind::DatabaseView { view } => {
            return Some(
                w.collections
                    .values()
                    .find(|db| db.views.iter().any(|v| v.id == view))
                    .map_or_else(|| "Removed database view".into(), database_title),
            );
        }
        BlockKind::Bookmark => return block.bookmark.as_ref().and_then(|b| b.title.clone()),
        BlockKind::TableOfContents => "Table of contents",
        BlockKind::Widget(kind) => kind.label(),
        BlockKind::Code { language } => language.label(),
        BlockKind::File => "File",
        BlockKind::Image { .. } => "Image",
        _ => return None,
    };
    let mut parts = vec![label.to_owned()];
    for f in block.attachment.iter().chain(&block.secondary) {
        parts.push(f.name.clone());
    }
    if let Some(widget) = block.widget.as_ref().filter(|w| w.panels().is_empty()) {
        let detail = widget.search_text();
        if !detail.trim().is_empty() {
            parts.push(detail);
        }
    }
    Some(parts.join(" · "))
}

pub(in crate::app) fn document(ui: &mut Ui, w: &Workspace, page: &Page) {
    let mut numbers = [0; 256];
    let mut any = false;
    page.visit_blocks(&mut |block| {
        any |= render_block(ui, w, block, &mut numbers);
    });
    if !any {
        ui.weak("No content yet.");
    }
}

// Render exactly one source block. In particular, a selected layout does not
// imply permission to walk into all its panels.
pub(in crate::app) fn render_block(
    ui: &mut Ui,
    w: &Workspace,
    block: &Block,
    numbers: &mut [usize; 256],
) -> bool {
    ui.spacing_mut().item_spacing.y = 7.;
    ui.spacing_mut().interact_size.y = 18.;
    let depth = usize::from(block.depth);
    numbers[depth + 1..].fill(0);
    numbers[depth] = if block.kind == BlockKind::Numbered {
        numbers[depth] + 1
    } else {
        0
    };
    if block.kind == BlockKind::Paragraph && block.text.is_empty() {
        ui.add_space(9.);
        return false;
    }
    if block.kind == BlockKind::Divider {
        ui.separator();
        return true;
    }
    if block.kind.heading_level().is_some() {
        ui.add_space(8.);
    }
    ui.horizontal_top(|ui| {
        ui.add_space((depth as f32 * 16.).min((ui.available_width() - 150.).max(0.)));
        if let Some(marker) = icon(block.kind) {
            let tint = if matches!(
                block.kind,
                BlockKind::Checklist { checked: true }
                    | BlockKind::PageEmbed { .. }
                    | BlockKind::PageLink { .. }
                    | BlockKind::ChildPage { .. }
            ) {
                theme::palette().accent
            } else {
                theme::palette().muted
            };
            let tint = block.background.map_or(tint, |color| color.foreground());
            ui.add(crate::page_icons::image(
                ui,
                block.callout_icon.as_deref(),
                marker,
                17.,
                tint,
            ));
        } else if numbers[depth] != 0 {
            ui.label(
                egui::RichText::new(format!("{}.", numbers[depth])).color(theme::palette().muted),
            );
        }
        ui.vertical(|ui| {
            if let Some(info) = description(w, block) {
                ui.add(
                    Label::new(
                        egui::RichText::new(&info)
                            .color(theme::palette().muted)
                            .size(14.),
                    )
                    .truncate()
                    .selectable(true),
                )
                .on_hover_text(info);
            }
            if !block.text.is_empty() {
                ui.add(Label::new(rich_text(block)).wrap().selectable(true));
            }
        });
    });
    true
}

pub(super) fn differences(old: &Page, now: &Page) -> Vec<&'static str> {
    let mut changes = Vec::new();
    let mut add = |item| {
        if !changes.contains(&item) {
            changes.push(item)
        }
    };
    if old.icon != now.icon {
        add("Page icon");
    }
    if old.mind_map != now.mind_map {
        add("Mind map layout");
    }
    if old.cover != now.cover {
        add("Page cover");
    }
    if old.blocks.len() != now.blocks.len() {
        add("Block structure");
    }
    for (a, b) in old.blocks.iter().zip(&now.blocks) {
        if a.embedded_blocks != b.embedded_blocks {
            add("Embedded blocks");
        }
        if a.reminder != b.reminder {
            add("Reminders");
        }
        if a.background != b.background || a.text != b.text || a.callout_icon != b.callout_icon {
            add("Formatting");
        }
        if a.attachment != b.attachment || a.secondary != b.secondary {
            add("Attachments");
        }
        if a.bookmark != b.bookmark || a.previous_bookmark != b.previous_bookmark {
            add("Bookmark preview");
        }
        if a.folded != b.folded || a.kind.is_collapsed() != b.kind.is_collapsed() {
            add("Folded sections");
        }
        if a.widget != b.widget
            || a.progress != b.progress
            || (a.kind != b.kind && a.kind.is_collapsed() == b.kind.is_collapsed())
        {
            add("Block settings");
        }
    }
    if changes.is_empty() && old.blocks != now.blocks {
        changes.push("Block structure");
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_has_readable_headings_and_static_checklists() {
        let mut h = Block::of(BlockKind::Heading2);
        h.text = RichText::from_plain("Priorities");
        let mut task = Block::of(BlockKind::Checklist { checked: true });
        task.text = RichText::from_plain("Plan winter trip");
        let heading = rich_text(&h);
        let body = rich_text(&task);
        assert_eq!(heading.text, "Priorities");
        assert_eq!(body.text, "Plan winter trip");
        assert!(heading.sections[0].format.font_id.size > body.sections[0].format.font_id.size);
        assert!(body.sections[0].format.strikethrough.width > 0.);
        assert!(matches!(icon(task.kind), Some(Icon::CheckSquare)));
    }

    #[test]
    fn comparison_identifies_non_text_changes() {
        let original = Page::new("Notes");
        let mut next = original.clone();
        assert!(differences(&original, &next).is_empty());
        next.icon = Some("calendar".into());
        next.blocks[0].folded = true;
        assert_eq!(
            differences(&original, &next),
            ["Page icon", "Folded sections"]
        );
    }
}
