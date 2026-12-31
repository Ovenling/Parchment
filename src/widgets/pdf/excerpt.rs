//! Linked PDF clippings retain a block ID and a page-relative rectangle.
//! The image, the reading position and any crop draft stay out of the workspace.
use super::*;
use crate::{
    dialog,
    model::{Block, BlockKind, Id as BlockId, Workspace},
    widgets::{Kind, Widget, block_header},
};
use parchment_core::widgets::pdf::Excerpt;
mod output;
pub(crate) use output::{label, png};

#[cfg(test)]
mod tests;

fn imported_id(block: BlockId, file: &Attachment) -> Id {
    Id::unique(("new-pdf-excerpt", block, file.bytes.identity()))
}

/// Only start a crop after the file picker successfully attaches a new PDF.
/// Reopening the workspace or undoing a change never opens the dialog.
pub(crate) fn imported(ctx: &egui::Context, block: &Block) {
    if let Some(file) = &block.attachment {
        ctx.data_mut(|d| d.insert_temp(imported_id(block.id, file), true));
    }
}

pub(crate) fn source(w: &Workspace, id: BlockId) -> Option<&Block> {
    let owner = w.block_owner(id)?;
    let block = w.pages[&owner].find_block(|b| b.id == id)?;
    source_file(block).map(|_| block)
}

// Only PDF owners can be linked. A clipping that already points to another
// block has no attachment, so following the link always takes one step.
fn source_file(block: &Block) -> Option<&Attachment> {
    match block.kind {
        BlockKind::Widget(Kind::Pdf | Kind::PdfExcerpt) | BlockKind::File => {
            block.attachment.as_deref().filter(|file| is_pdf(file))
        }
        _ => None,
    }
}

fn choose(ui: &mut Ui, w: &Workspace, current: BlockId, compact: bool) -> Option<BlockId> {
    let response = if compact {
        tool(ui, Icon::Link, "Link another PDF", false, true)
    } else {
        ui.button("Link a PDF…")
    };
    crate::editor::searchable(
        &response,
        "Find a PDF",
        |q| {
            let hidden = w.hidden_pages();
            let mut options = Vec::new();
            for p in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
                p.visit_blocks(&mut |b| {
                    if b.id != current
                        && let Some(file) = source_file(b)
                        && (q.is_empty()
                            || p.display_title().to_lowercase().contains(q)
                            || file.name.to_lowercase().contains(q))
                    {
                        options.push((b.id, file.name.as_str(), p.display_title()));
                    }
                });
            }
            options.sort_by_key(|&(_, file, page)| (file, page));
            options
        },
        |ui, (_, file, page)| {
            let label = format!("{file} · {page}");
            menu::action(ui, Icon::FileText, &label).on_hover_text(label)
        },
    )
    .map(|(id, ..)| id)
}

fn image_rect(ui: &mut Ui, image: &TextureHandle, crop: [u16; 4], limit: f32, outset: f32) -> Rect {
    let uv = region(
        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
        crop,
    );
    let natural = image.size_vec2() * uv.size();
    let width = ui.available_width().max(1.);
    let scale =
        (vec2(width + 2. * outset, limit) / natural.max(egui::Vec2::splat(0.01))).min_elem();
    let size = (natural * scale).max(egui::Vec2::splat(1.));
    let (area, _) = ui.allocate_exact_size(vec2(width, size.y), Sense::hover());
    let rect = Rect::from_center_size(area.center(), size);
    egui::Image::new(image).uv(uv).paint_at(ui, rect);
    rect
}

fn crop_sheet(ui: &mut Ui, rect: Rect, bounds: &mut [u16; 4]) {
    let hit = ui
        .interact(
            rect,
            ui.scope_id().with("crop-area"),
            Sense::click_and_drag(),
        )
        .accessible_name("Select PDF excerpt")
        .on_hover_cursor(CursorIcon::Crosshair);
    if let (Some(delta), Some(end)) = (hit.total_drag_delta(), hit.interact_pointer_pos())
        && let Some(selection) = normalize(rect, Rect::from_two_pos(end - delta, end))
    {
        *bounds = selection;
    }
    let selected = region(rect, *bounds);
    let shade = Color32::from_black_alpha(145);
    for band in [
        Rect::from_min_max(rect.min, egui::pos2(rect.right(), selected.top())),
        Rect::from_min_max(egui::pos2(rect.left(), selected.bottom()), rect.max),
        Rect::from_x_y_ranges(rect.left()..=selected.left(), selected.y_range()),
        Rect::from_x_y_ranges(selected.right()..=rect.right(), selected.y_range()),
    ] {
        ui.painter().rect_filled(band, 0, shade);
    }
    ui.painter().rect_stroke(
        selected,
        0,
        (2., theme::palette().accent),
        egui::StrokeKind::Inside,
    );
}

#[derive(Clone)]
struct Crop {
    position: Position,
    region: [u16; 4],
}

pub(super) enum Edit {
    Closed,
    Pending,
    Apply(usize, [u16; 4]),
}

/// The same selection dialog serves newly inserted excerpts, edits to a
/// clipping and the “Create excerpt” action on the full viewer.
pub(super) fn crop(ui: &Ui, file: &Attachment, page: usize, bounds: [u16; 4], open: bool) -> Edit {
    type Drafts = FramePublisher<Id, Crop>;
    let id = ui.make_persistent_id(("crop-pdf", file.bytes.identity()));
    let mut draft = if open {
        Crop {
            position: Position {
                page,
                ..Default::default()
            },
            region: bounds,
        }
    } else if let Some(current) = ui.memory_mut(|m| m.caches.cache::<Drafts>().get(&id).cloned()) {
        current
    } else {
        return Edit::Closed;
    };
    let mut visible = true;
    let mut apply = false;
    let modal = egui::Modal::new(id)
        .frame(dialog::adaptive_frame(ui.ctx()))
        .show(ui.ctx(), |ui| {
            dialog::adaptive_form_style(ui);
            let available = dialog::adaptive_available(ui.ctx());
            ui.set_width(available.x.clamp(170., 825.));
            dialog::heading(
                ui,
                "Adjust crop",
                theme::icon(ui, Icon::Glyph("crop"), 18.).tint(theme::palette().accent),
                &mut visible,
            );
            let previous = draft.position.page;
            ui.horizontal_wrapped(|ui| {
                draft.position.navigation(ui);
                if ui.button("Whole page").clicked() {
                    draft.region = Excerpt::FULL;
                }
            });
            if draft.position.page != previous {
                draft.region = Excerpt::FULL;
            }
            // Keep navigation and Apply in place while the asynchronous
            // renderer catches up, including changes in page orientation.
            let width = ui.available_width();
            let height = (available.y - ui.min_rect().height() - 98.)
                .clamp(70., 860.)
                .min(width * 1.45);
            let (sheet, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            ui.painter().rect_filled(sheet, 6, theme::palette().sidebar);
            let mut ready = false;
            match preview_page(ui, file, draft.position.page) {
                Ok(Some((count, image))) => {
                    draft.position.count = Some(count);
                    let size = image.size_vec2();
                    let scale = (sheet.size() / size).min_elem();
                    let paper = Rect::from_center_size(sheet.center(), size * scale);
                    egui::Image::new(&image).paint_at(ui, paper);
                    crop_sheet(ui, paper, &mut draft.region);
                    ready = true;
                }
                Ok(None) => {
                    egui::Spinner::new()
                        .paint_at(ui, Rect::from_center_size(sheet.center(), vec2(24., 24.)));
                }
                Err(error) => {
                    let mut message = ui.new_child(UiBuilder::new().max_rect(sheet.shrink(8.)));
                    message.set_clip_rect(sheet.intersect(ui.clip_rect()));
                    message.vertical_centered(|ui| {
                        if draft.position.page != 1 && ui.button("Go to first page").clicked() {
                            draft.position.page = 1;
                            draft.region = Excerpt::FULL;
                        }
                        ui.colored_label(theme::palette().danger, error.to_string());
                    });
                }
            }
            ui.weak("Drag across the page to select an excerpt.");
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    apply = ui
                        .add_enabled_ui(ready, |ui| dialog::primary(ui, "Apply"))
                        .inner
                        .clicked();
                    if ui.button("Cancel").clicked() {
                        visible = false;
                    }
                });
            });
        });
    if apply {
        return Edit::Apply(draft.position.page, draft.region);
    }
    if visible && !modal.should_close() {
        ui.memory_mut(|m| m.caches.cache::<Drafts>().set(id, draft));
        return Edit::Pending;
    }
    Edit::Closed
}

pub(in crate::widgets) fn show(
    ui: &mut Ui,
    state: &mut Excerpt,
    w: &Workspace,
    block: BlockId,
    own: &mut Option<Arc<Attachment>>,
    locked: bool,
) -> Option<Event> {
    let mut event = None;
    let mut adjust = false;
    let mut link = None;
    let mut zoom = false;
    let compact = ui.available_width() < 430.;
    let selected = state.source.is_some() || own.is_some();
    let tools = if !selected {
        0.
    } else if locked {
        28.
    } else if compact {
        92.
    } else {
        176.
    };
    block_header(ui, Kind::PdfExcerpt, "", tools, |ui| {
        if selected {
            if !locked {
                link = choose(ui, w, block, true);
                adjust = if compact {
                    tool(ui, Icon::Glyph("crop"), "Adjust crop", false, true)
                } else {
                    ui.add(
                        Button::new((
                            theme::icon(ui, Icon::Glyph("crop"), 15.),
                            RichText::new("Adjust crop").size(13.5),
                        ))
                        .frame_when_inactive(false),
                    )
                }
                .clicked();
            }
            zoom = tool(ui, Icon::Glyph("expand"), "Expand excerpt", false, true).clicked();
        }
    });
    if !selected && !locked {
        ui.horizontal_wrapped(|ui| {
            link = choose(ui, w, block, false);
            if ui.button("Choose file…").clicked() {
                event = Some(Event::Pick(FileSlot::Pdf));
            }
        });
    }
    // Keep the previous attachment and its clip until Apply. Cancelling a
    // source change must not discard a PDF imported into this block.
    type PendingLinks = FramePublisher<Id, BlockId>;
    let pending = ui.make_persistent_id("excerpt-source");
    let picked =
        link.or_else(|| ui.memory_mut(|m| m.caches.cache::<PendingLinks>().get(&pending).copied()));
    if !locked
        && let Some(id) = picked
        && let Some(file) = source(w, id).and_then(|b| b.attachment.as_deref())
    {
        match crop(ui, file, 1, Excerpt::FULL, link.is_some()) {
            Edit::Pending => ui.memory_mut(|m| m.caches.cache::<PendingLinks>().set(pending, id)),
            Edit::Apply(page, region) => {
                *state = Excerpt {
                    source: Some(id),
                    page,
                    region,
                };
                *own = None;
            }
            Edit::Closed => {}
        }
    }
    let original = state.source.and_then(|id| source(w, id));
    let file = if state.source.is_some() {
        original.and_then(|b| b.attachment.as_ref())
    } else {
        own.as_ref()
    };
    let Some(file) = file else {
        if selected {
            ui.weak("PDF unavailable. Restore the original or link another PDF.");
            if !locked && ui.button("Choose file…").clicked() {
                event = Some(Event::Pick(FileSlot::Pdf));
            }
        } else if locked {
            ui.weak("No PDF selected.");
        }
        return event;
    };
    let imported = own.as_ref().is_some_and(|file| {
        ui.data_mut(|d| d.remove_temp::<bool>(imported_id(block, file)))
            .is_some()
    });
    if !locked
        && picked.is_none()
        && let Edit::Apply(page, bounds) =
            crop(ui, file, state.page, state.region, adjust || imported)
    {
        state.page = page;
        state.region = bounds;
    }
    match preview_page(ui, file, state.page) {
        Ok(Some((_, image))) => {
            let draw = |ui: &mut Ui, limit: f32, outset: f32| {
                let rect = image_rect(ui, &image, state.region, limit, outset);
                if let Some(Widget::Pdf(pdf)) = original.and_then(|b| b.widget.as_deref()) {
                    let [x, y, r, b] = state.region.map(f32::from);
                    let full = Rect::from_min_size(
                        rect.min - rect.size() * vec2(x / (r - x), y / (b - y)),
                        rect.size() * vec2(10000. / (r - x), 10000. / (b - y)),
                    );
                    for bounds in pdf
                        .notes
                        .iter()
                        .filter(|n| n.page == state.page)
                        .filter_map(|n| n.region)
                    {
                        let mark = region(full, bounds).intersect(rect);
                        if mark.is_positive() {
                            ui.painter().rect_filled(
                                mark,
                                2,
                                Color32::from_rgba_unmultiplied(246, 185, 16, 99),
                            );
                        }
                    }
                }
                rect
            };
            // Let the clipping nearly meet the card edges, while preserving
            // the text gutters of the controls above and below it.
            let rect = draw(
                ui,
                450.,
                if ui.available_width() >= 368. {
                    12.
                } else {
                    8.
                },
            );
            let id = ui.make_persistent_id("expanded-clip");
            zoom |= ui
                .interact(rect, id.with("image"), Sense::click())
                .on_hover_cursor(CursorIcon::ZoomIn)
                .clicked();
            if zoom || ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false)) {
                let mut open = true;
                let modal = egui::Modal::new(id)
                    .frame(dialog::adaptive_frame(ui.ctx()))
                    .show(ui.ctx(), |ui| {
                        let size = dialog::adaptive_available(ui.ctx());
                        ui.set_width(size.x.max(1.));
                        dialog::heading(
                            ui,
                            &file.name,
                            theme::icon(ui, Icon::FileText, 16.),
                            &mut open,
                        );
                        draw(ui, (size.y - 52.).max(1.), 0.);
                    });
                let keep = open && !modal.should_close();
                ui.data_mut(|d| d.insert_temp(id, keep));
            }
        }
        Ok(None) => {
            ui.spinner();
        }
        Err(error) => {
            ui.colored_label(theme::palette().danger, error.to_string());
            if !locked && ui.button("Choose another file…").clicked() {
                event = Some(Event::Pick(FileSlot::Pdf));
            }
        }
    }
    let width = ui.available_width();
    let icon_only = width < 386.;
    let button = if icon_only { 28. } else { 112. };
    let source = state.source.unwrap_or(block);
    let open = Event::OpenPdf {
        source,
        number: state.page,
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        if width > 250. {
            ui.add(theme::icon(ui, Icon::FileText, 15.).tint(theme::palette().muted));
        }
        let label = format!("Page {}", state.page);
        let room = (ui.available_width() - button - 6.).max(1.);
        let link = ui
            .allocate_ui_with_layout(
                vec2(room, 26.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(room);
                    let width = (ui.available_width() - if room > 150. { 82. } else { 0. }).max(1.);
                    let response = ui
                        .scope(|ui| {
                            ui.set_max_width(width);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&file.name)
                                        .font(theme::bold(13.5))
                                        .color(theme::palette().accent)
                                        .underline(),
                                )
                                .truncate()
                                .sense(Sense::click()),
                            )
                            .on_hover_text(format!("{} · {label}", file.name))
                            .on_hover_cursor(CursorIcon::PointingHand)
                        })
                        .inner;
                    if room > 150. {
                        ui.label(
                            RichText::new(format!("· {label}"))
                                .size(13.)
                                .color(theme::palette().muted),
                        );
                    }
                    response
                },
            )
            .inner;
        let button = if icon_only {
            tool(
                ui,
                Icon::Glyph("arrow-up-right"),
                "Open in PDF",
                false,
                true,
            )
        } else {
            ui.add(
                Button::new((
                    RichText::new("Open in PDF").size(13.5),
                    theme::icon(ui, Icon::Glyph("arrow-up-right"), 15.),
                ))
                .frame_when_inactive(false),
            )
        };
        menu::context(&link).show(|ui| {
            if menu::action(ui, Icon::Download, "Save original PDF…").clicked() {
                event = Some(Event::Save(file.clone()));
                ui.close();
            }
        });
        if link.clicked() || button.clicked() {
            event = Some(open);
        }
    });
    event
}
