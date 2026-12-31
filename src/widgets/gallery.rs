//! Image order, captions and layout belong to the document. Each open pane
//! keeps its own position and viewer so browsing never writes a page edit.
use super::{Event, FileSlot, Kind, block_header, tool};
use crate::gallery_media::Format;
mod motion;
mod player;
use crate::{
    dialog,
    editor::{block_field, gallery_texture, widget_dimensions},
    menu,
    model::Id,
    theme::{self, Icon},
};
use eframe::egui::{
    self, Align, CursorIcon, Key, Rect, RichText, Sense, Ui, UiBuilder, Vec2,
    cache::FramePublisher, pos2, vec2,
};
use motion::{EditMotion, Zoom};
use parchment_core::widgets::gallery::{Item, Layout, State};
use std::task::Poll;

#[cfg(test)]
mod tests;

pub(super) trait GalleryUi {
    fn show(&mut self, ui: &mut Ui, locked: bool) -> Option<Event>;
}

#[derive(Clone, Default)]
struct View {
    index: usize,
    editing: bool,
    expanded: Option<Zoom>,
    motion: EditMotion,
    last: Option<egui::TextureHandle>,
    local_layout: Option<Layout>,
}

impl GalleryUi for State {
    fn show(&mut self, ui: &mut Ui, locked: bool) -> Option<Event> {
        type Views = FramePublisher<egui::Id, View>;
        let id = ui.make_persistent_id("gallery");
        let mut view = ui.memory_mut(|m| {
            m.caches
                .cache::<Views>()
                .get(&id)
                .cloned()
                .unwrap_or_default()
        });
        view.motion.advance(ui, &self.images);
        if self.images.is_empty() {
            block_header(ui, Kind::Gallery, "", 0., |_| {});
            if locked {
                ui.weak("No media");
                return None;
            }
            if view.motion.empty(ui) {
                ui.memory_mut(|m| m.caches.cache::<Views>().set(id, view));
                return None;
            }
            return empty_target(ui).then_some(Event::Pick(FileSlot::Gallery));
        }
        view.index = view.index.min(self.images.len() - 1);
        if locked {
            view.editing = false;
        } else {
            view.local_layout = None;
        }
        let mut layout = view.local_layout.unwrap_or(self.layout);
        let mut action = header(ui, self.images.len(), &mut layout, &mut view, locked);
        if locked {
            view.local_layout = Some(layout);
        } else {
            self.layout = layout;
        }
        if !view.editing {
            view.motion = EditMotion::default();
        }
        if (layout != Layout::Carousel || view.editing) && view.expanded.is_none() {
            view.last = None;
        }
        if view.editing {
            edit(ui, &mut self.images, &mut view);
        } else if layout == Layout::Carousel {
            let item = &self.images[view.index];
            let width = ui.available_width().max(1.);
            let height = if icons_only(ui, &self.images) {
                156.
            } else {
                (width * 0.59).clamp(130., 416.)
            };
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            if ui.is_rect_visible(rect) {
                slide(ui, item, rect, &mut view.last, None);
                if view.expanded.is_none() {
                    neighbors(ui, &self.images, view.index);
                }
            } else {
                view.last = None;
            }
            if preview_button(response, item) {
                view.expanded = Some(Zoom::new(ui, item, rect, false));
            }
            navigation(ui, &mut view.index, &self.images);
        } else {
            tiles(ui, &self.images, layout, &mut view);
        }
        if let Some(zoom) = view.expanded
            && !self.images.is_empty()
            && !viewer(
                ui,
                id.with("viewer"),
                &self.images,
                &mut view,
                zoom,
                &mut action,
            )
        {
            view.expanded = None;
        }
        ui.memory_mut(|m| m.caches.cache::<Views>().set(id, view));
        action
    }
}

fn empty_target(ui: &mut Ui) -> bool {
    let width = ui.available_width().max(1.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, 86.), Sense::click());
    let response = response
        .accessible_name("Choose media…")
        .on_hover_cursor(CursorIcon::PointingHand);
    let (fill, stroke) = if response.hovered() || response.has_focus() {
        (theme::palette().tint, theme::palette().accent)
    } else {
        (theme::palette().paper, theme::palette().line)
    };
    ui.painter()
        .rect(rect, 8, fill, (1., stroke), egui::StrokeKind::Inside);
    let center = rect.center() - vec2(0., 12.);
    theme::icon(ui, Icon::Glyph("image-plus"), 22.)
        .tint(theme::palette().accent)
        .paint_at(ui, Rect::from_center_size(center, Vec2::splat(22.)));
    let label = if theme::touch(ui.ctx()) || width < 235. {
        "Choose media…"
    } else {
        "Drop images or videos here"
    };
    ui.painter().text(
        rect.center() + vec2(0., 14.),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(13.),
        theme::palette().nav_text,
    );
    response.clicked()
}

fn layout_picker(ui: &mut Ui, layout: &mut Layout, width: f32) {
    let details = |kind| match kind {
        Layout::Grid => (Icon::LayoutGrid, "Grid"),
        Layout::Carousel => (Icon::Glyph("gallery-horizontal"), "Carousel"),
        Layout::Masonry => (Icon::Glyph("layout-dashboard"), "Masonry"),
    };
    let (icon, name) = details(*layout);
    menu::combo("gallery-layout")
        .width(width)
        .truncate()
        .selected_text((
            theme::icon(ui, icon, 15.).tint(theme::palette().muted),
            RichText::new(name).size(13.5),
        ))
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            for choice in [Layout::Grid, Layout::Carousel, Layout::Masonry] {
                let (icon, label) = details(choice);
                let row = (
                    theme::icon(ui, icon, 16.).tint(theme::palette().muted),
                    label,
                );
                if menu::option(ui, *layout == choice, row, label).clicked() {
                    *layout = choice;
                }
            }
        })
        .response
        .accessible_name("Gallery layout")
        .on_hover_text("Gallery layout");
}

fn header(
    ui: &mut Ui,
    count: usize,
    layout: &mut Layout,
    view: &mut View,
    locked: bool,
) -> Option<Event> {
    let detail = if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    };
    let available = ui.available_width();
    let compact = available < 405.;
    let edit_width = if locked {
        0.
    } else if compact {
        60.
    } else {
        134.
    };
    let gap = if !locked && !view.editing { 4. } else { 0. };
    let picker_width = if view.editing {
        0.
    } else {
        (available - edit_width - gap).clamp(50., if compact { 110. } else { 126. })
    };
    let mut action = None;
    block_header(
        ui,
        Kind::Gallery,
        &detail,
        picker_width + edit_width + gap,
        |ui| {
            ui.spacing_mut().button_padding.x = 6.;
            if !view.editing {
                layout_picker(ui, layout, picker_width);
            }
            if locked {
                return;
            }
            let (icon, label, hint) = if view.editing {
                (Icon::Check, "Done", "Finish editing gallery")
            } else {
                (Icon::Pencil, "Edit", "Edit gallery")
            };
            let edit = if compact {
                tool(ui, icon, hint, view.editing, true)
            } else {
                let button = egui::Button::new((
                    theme::icon(ui, icon, 14.).tint(theme::palette().nav_text),
                    RichText::new(label).size(13.5),
                ))
                .gap(5.)
                .frame_when_inactive(false)
                .selected(view.editing);
                ui.add_sized([66., 28.], button).accessible_name(hint)
            };
            if edit.clicked() {
                view.editing = !view.editing;
            }
            let add = if compact {
                tool(ui, Icon::Glyph("image-plus"), "Add media", false, true)
            } else {
                let button = egui::Button::new((
                    theme::icon(ui, Icon::Plus, 15.).tint(theme::palette().accent),
                    RichText::new("Add")
                        .size(13.5)
                        .color(theme::palette().accent),
                ))
                .gap(4.)
                .fill(theme::palette().tint);
                ui.add_sized([64., 28.], button)
                    .accessible_name("Add media")
            };
            if add.clicked() {
                action = Some(Event::Pick(FileSlot::Gallery));
            }
        },
    );
    action
}

fn preview_button(response: egui::Response, item: &Item) -> bool {
    response
        .accessible_name(format!("Preview {}", item.image.name))
        .on_hover_cursor(CursorIcon::ZoomIn)
        .clicked()
}

fn media_format(ui: &Ui, item: &Item) -> Format {
    use std::sync::Arc;
    type Formats = FramePublisher<Id, (Arc<crate::model::Attachment>, Format)>;
    let cached = ui.memory_mut(|m| m.caches.cache::<Formats>().get(&item.id).cloned());
    let format = cached
        .filter(|(file, _)| Arc::ptr_eq(file, &item.image))
        .map_or_else(|| Format::of(&item.image), |(_, format)| format);
    ui.memory_mut(|m| {
        m.caches
            .cache::<Formats>()
            .set(item.id, (item.image.clone(), format))
    });
    format
}

fn poster(ui: &Ui, item: &Item, format: Format) -> Poll<Option<egui::TextureHandle>> {
    let video = match format {
        #[cfg(target_os = "linux")]
        Format::Video(demuxer) => Some(demuxer),
        #[cfg(not(target_os = "linux"))]
        Format::Video(_) => return Poll::Ready(None),
        _ => None,
    };
    gallery_texture(ui, &item.image.bytes, video)
}

// A bounded ring keeps both directions warm, including the wraparound.
// Only the poster is prefetched. Playback still belongs to the open item.
fn neighbors(ui: &Ui, images: &[Item], index: usize) {
    let len = images.len();
    if len > 1 {
        let next = &images[(index + 1) % len];
        let _ = poster(ui, next, media_format(ui, next));
    }
    if len > 2 {
        let prev = &images[(index + len - 1) % len];
        let _ = poster(ui, prev, media_format(ui, prev));
    }
}

fn slide(
    ui: &Ui,
    item: &Item,
    rect: Rect,
    last: &mut Option<egui::TextureHandle>,
    zoom: Option<(Zoom, f32)>,
) {
    let format = media_format(ui, item);
    // During rapid navigation a decode can lag behind the next click.
    // Keep the outgoing texture only until the requested one is ready.
    let result = poster(ui, item, format);
    if let Poll::Ready(texture) = result {
        *last = texture;
    }
    if let Some((zoom, t)) = zoom {
        zoom.paint(ui, rect, last.as_ref(), false, t);
    } else {
        paint(ui, rect, false, format, last.as_ref());
    }
}

fn photo(ui: &Ui, item: &Item, rect: Rect, crop: bool) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let format = media_format(ui, item);
    let texture = match poster(ui, item, format) {
        Poll::Ready(texture) => texture,
        Poll::Pending => None,
    };
    paint(ui, rect, crop, format, texture.as_ref());
}

fn paint(tile: &Ui, rect: Rect, crop: bool, format: Format, texture: Option<&egui::TextureHandle>) {
    tile.painter()
        .rect_filled(rect, 7, theme::palette().sidebar);
    if let Some(texture) = texture {
        let (target, uv) = placement(texture.size_vec2(), rect, crop);
        egui::Image::new(texture)
            .uv(uv)
            .corner_radius(7)
            .paint_at(tile, target);
    } else if !matches!(format, Format::Video(_)) {
        theme::icon(tile, Icon::Image, 17.)
            .tint(theme::palette().muted)
            .paint_at(
                tile,
                Rect::from_center_size(rect.center(), Vec2::splat(17.)),
            );
    }
    match format {
        Format::Video(_) => {
            let size = rect.size().min_elem().min(40.);
            tile.painter().circle_filled(
                rect.center(),
                size * 0.46,
                egui::Color32::from_black_alpha(170),
            );
            theme::icon(tile, Icon::Glyph("play"), size * 0.5)
                .tint(egui::Color32::WHITE)
                .paint_at(
                    tile,
                    Rect::from_center_size(rect.center(), Vec2::splat(size * 0.5)),
                );
        }
        Format::Animation(name) if rect.width() > 66. => {
            let badge = Rect::from_min_size(rect.min + vec2(6., 6.), vec2(43., 19.));
            tile.painter()
                .rect_filled(badge, 4, egui::Color32::from_black_alpha(185));
            tile.painter().text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                name,
                theme::bold(11.),
                egui::Color32::WHITE,
            );
        }
        _ => {}
    }
}

fn dimensions(ui: &Ui, item: &Item) -> Vec2 {
    if matches!(media_format(ui, item), Format::Video(_)) {
        vec2(320., 180.)
    } else {
        widget_dimensions(ui, &item.image.bytes, None)
    }
}

fn placement(size: Vec2, rect: Rect, crop: bool) -> (Rect, Rect) {
    let scale = rect.size() / size;
    let center = pos2(0.5, 0.5);
    // Never crop a small icon, even when the source is wider than an editor
    // thumbnail. Keep ordinary photos edge-to-edge at moderate zoom levels.
    if crop && !small_art(size) && scale.max_elem() <= 1.5 {
        let uv = Rect::from_center_size(center, scale / scale.max_elem());
        (rect, uv)
    } else {
        let max_zoom = if small_art(size) { 1. } else { 1.5 };
        let target = Rect::from_center_size(rect.center(), size * scale.min_elem().min(max_zoom));
        (target, Rect::from_center_size(center, Vec2::splat(1.)))
    }
}

fn small_art(size: Vec2) -> bool {
    size.max_elem() <= 128.
}

fn icons_only(ui: &Ui, images: &[Item]) -> bool {
    images.iter().all(|item| small_art(dimensions(ui, item)))
}

fn description(item: &Item) -> &str {
    if item.caption.trim().is_empty() {
        &item.image.name
    } else {
        &item.caption
    }
}

fn caption(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(13.)
                .color(theme::palette().nav_text),
        )
        .truncate(),
    )
    .on_hover_text(text);
}

fn tiles(ui: &mut Ui, images: &[Item], layout: Layout, view: &mut View) {
    const GAP: f32 = 8.;
    let width = ui.available_width().max(1.);
    let columns = ((width / 170.).round() as usize)
        .clamp(1, 5)
        .min(images.len());
    let tile_width = (width - (columns - 1) as f32 * GAP) / columns as f32;
    let grid_limit = if layout == Layout::Grid && icons_only(ui, images) {
        132.
    } else {
        380.
    };
    let mut tops = vec![0.0_f32; columns];
    let start = ui.next_widget_position();
    for (i, item) in images.iter().enumerate() {
        let (column, height) = if layout == Layout::Masonry {
            let col = (0..columns)
                .min_by(|&a, &b| tops[a].total_cmp(&tops[b]))
                .unwrap();
            let size = dimensions(ui, item);
            let limit = if small_art(size) {
                (size.y + 36.).clamp(100., 156.)
            } else {
                580.
            };
            (col, (tile_width * size.y / size.x).clamp(56., limit))
        } else {
            let col = i % columns;
            if col == 0 {
                let next = tops.iter().copied().fold(0., f32::max);
                tops.fill(next);
            }
            (col, (tile_width * 0.75).clamp(64., grid_limit))
        };
        let origin = start + vec2(column as f32 * (tile_width + GAP), tops[column]);
        let rect = Rect::from_min_size(origin, vec2(tile_width, height));
        tops[column] += height + GAP;
        if ui.is_rect_visible(rect) {
            photo(ui, item, rect, layout == Layout::Grid);
            let button = ui.interact(
                rect,
                ui.make_persistent_id(("photo", item.id)),
                Sense::click(),
            );
            if preview_button(button, item) {
                view.index = i;
                view.expanded = Some(Zoom::new(ui, item, rect, layout == Layout::Grid));
            }
        }
        if !item.caption.trim().is_empty() || matches!(media_format(ui, item), Format::Video(_)) {
            let label = Rect::from_min_size(
                rect.left_bottom() + vec2(2., 5.),
                vec2((tile_width - 2.).max(1.), 20.),
            );
            if ui.is_rect_visible(label) {
                let mut text_ui = ui.new_child(UiBuilder::new().max_rect(label));
                caption(&mut text_ui, description(item));
            }
            tops[column] += label.height() + 5.;
        }
    }
    ui.allocate_space(vec2(width, tops.into_iter().fold(0., f32::max) - GAP));
}

fn navigation(ui: &mut Ui, index: &mut usize, images: &[Item]) {
    let height = if theme::touch(ui.ctx()) {
        dialog::TOUCH_SIZE
    } else {
        dialog::ICON_BUTTON_SIZE
    };
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            if images.len() > 1 {
                if dialog::touch_icon_button(ui, Icon::ChevronLeft, "Previous image", true)
                    .clicked()
                {
                    *index = (*index + images.len() - 1) % images.len();
                }
                if dialog::touch_icon_button(ui, Icon::ChevronRight, "Next image", true).clicked() {
                    *index = (*index + 1) % images.len();
                }
                ui.weak(format!("{} / {}", *index + 1, images.len()));
                ui.add_space(3.);
            }
            caption(ui, description(&images[*index]));
        },
    );
}

fn viewer(
    ui: &Ui,
    id: egui::Id,
    images: &[Item],
    view: &mut View,
    zoom: Zoom,
    action: &mut Option<Event>,
) -> bool {
    let mut open = true;
    let index = &mut view.index;
    let progress = zoom.progress(ui, &images[*index]);
    let size = ui.ctx().content_rect().shrink(12.).size();
    let modal = egui::Modal::new(id)
        .area(egui::Modal::default_area(id).fade_in(false))
        .backdrop_color(egui::Color32::TRANSPARENT)
        .frame(
            egui::Frame::new()
                .fill(
                    theme::palette()
                        .paper
                        .gamma_multiply(1. - (1. - progress).powi(2)),
                )
                .inner_margin(12),
        )
        .show(ui.ctx(), |ui| {
            ui.set_width(size.x);
            ui.set_height(size.y);
            if ui.memory(|m| m.top_modal_layer() == Some(ui.layer_id())) {
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft)) {
                    *index = (*index + images.len() - 1) % images.len();
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowRight)) {
                    *index = (*index + 1) % images.len();
                }
            }
            let height = if theme::touch(ui.ctx()) {
                dialog::TOUCH_SIZE
            } else {
                dialog::ICON_BUTTON_SIZE
            };
            ui.allocate_ui_with_layout(
                vec2(size.x, height),
                egui::Layout::right_to_left(Align::Center),
                |ui| {
                    ui.multiply_opacity(egui::remap_clamp(progress, 0.6..=1., 0.0..=1.));
                    if dialog::touch_icon_button(ui, Icon::X, "Close gallery preview", true)
                        .clicked()
                    {
                        open = false;
                    }
                    navigation(ui, index, images);
                },
            );
            let item = &images[*index];
            let format = media_format(ui, item);
            let opening = (progress < 1. && item.id == zoom.item).then_some((zoom, progress));
            if format != Format::Still {
                *action = player::show(ui, item, format, opening);
                neighbors(ui, images, *index);
                return;
            }
            let rect = ui.available_rect_before_wrap();
            slide(ui, item, rect, &mut view.last, opening);
            neighbors(ui, images, *index);
            if ui
                .interact(rect, id.with("photo"), Sense::click())
                .on_hover_cursor(CursorIcon::ZoomOut)
                .clicked()
            {
                open = false;
            }
        });
    let open = open && !modal.should_close();
    if !open {
        // Expire the transient frame receiver even when closing a paused item.
        ui.ctx().request_repaint();
    }
    open
}

#[derive(Clone, Copy)]
struct Drag {
    gallery: egui::Id,
    image: Id,
    from: usize,
    started: f64,
}

fn edit(ui: &mut Ui, images: &mut Vec<Item>, view: &mut View) {
    let count = images.len();
    let current = images[view.index].id;
    let mut remove = None;
    let mut reorder = None;
    let mut stride = 0.;
    let gallery = ui.make_persistent_id("gallery-edit");
    egui::ScrollArea::vertical()
        .max_height(384.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 9.;
            let origin = ui.next_widget_position();
            let now = ui.input(|i| i.time);
            let mut target = None;
            let mut active =
                egui::DragAndDrop::payload::<Drag>(ui.ctx()).filter(|d| d.gallery == gallery);
            let mut thumb_size = Vec2::ZERO;
            for (i, item) in images.iter_mut().enumerate() {
                view.motion.gap(ui, i);
                let mut thumb_rect = Rect::NOTHING;
                let row = view.motion.row(ui, i, item.id, |ui| {
                    let narrow = ui.available_width() < 310.;
                    ui.spacing_mut().item_spacing = vec2(4., 6.);
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 42.),
                        egui::Layout::left_to_right(Align::Center),
                        |ui| {
                            let drag = Drag {
                                gallery,
                                image: item.id,
                                from: i,
                                started: now,
                            };
                            if count > 1 {
                                let (grip, handle) =
                                    ui.allocate_exact_size(vec2(18., 40.), Sense::drag());
                                let color = if handle.hovered() || handle.dragged() {
                                    theme::palette().accent
                                } else {
                                    theme::palette().muted
                                };
                                theme::icon(ui, Icon::GripVertical, 15.)
                                    .tint(color)
                                    .paint_at(
                                        ui,
                                        Rect::from_center_size(grip.center(), Vec2::splat(15.)),
                                    );
                                if handle.drag_started() {
                                    handle.dnd_set_drag_payload(drag);
                                    active = egui::DragAndDrop::payload::<Drag>(ui.ctx());
                                }
                                handle
                                    .on_hover_cursor(CursorIcon::Grab)
                                    .on_hover_text("Drag to reorder");
                            }
                            let size = if narrow {
                                vec2(40., 40.)
                            } else {
                                vec2(56., 42.)
                            };
                            let (rect, thumb) =
                                ui.allocate_exact_size(size, Sense::click_and_drag());
                            thumb_rect = rect;
                            thumb_size = size;
                            if thumb.drag_started() {
                                thumb.dnd_set_drag_payload(drag);
                                active = egui::DragAndDrop::payload::<Drag>(ui.ctx());
                            }
                            view.motion.thumbnail(
                                ui,
                                item,
                                i,
                                rect,
                                active.as_ref().is_some_and(|d| d.image == item.id),
                            );
                            if thumb
                                .on_hover_text(&item.image.name)
                                .on_hover_cursor(CursorIcon::ZoomIn)
                                .clicked()
                            {
                                view.index = i;
                                view.expanded = Some(Zoom::new(ui, item, rect, true));
                            }
                            let controls = if count > 1 { 92. } else { 28. };
                            if !narrow {
                                ui.add_space(5.);
                                let width = ui.available_width() - controls - 9.;
                                edit_caption(ui, item, width);
                                ui.add_space(5.);
                            } else {
                                ui.add_space((ui.available_width() - controls).max(0.));
                            }
                            if count > 1
                                && tool(ui, Icon::ArrowUp, "Move earlier", false, i > 0)
                                    .accessible_name(format!("Move {} earlier", item.image.name))
                                    .clicked()
                            {
                                reorder = Some((item.id, i - 1, None));
                            }
                            if count > 1
                                && tool(ui, Icon::ArrowDown, "Move later", false, i + 1 < count)
                                    .accessible_name(format!("Move {} later", item.image.name))
                                    .clicked()
                            {
                                reorder = Some((item.id, i + 1, None));
                            }
                            if tool(ui, Icon::X, "Remove item", false, true)
                                .accessible_name(format!("Remove {}", item.image.name))
                                .clicked()
                            {
                                remove = Some((i, rect));
                            }
                        },
                    );
                    if narrow {
                        edit_caption(ui, item, ui.available_width());
                    }
                });
                stride = row.height() + ui.spacing().item_spacing.y;
                if let Some((index, rect)) = &mut remove
                    && *index == i
                {
                    *rect = rect.translate(-row.min.to_vec2());
                }
                if ui
                    .rect_contains_pointer(row.expand2(vec2(0., ui.spacing().item_spacing.y * 0.5)))
                {
                    target = Some((i, row, thumb_rect));
                }
            }
            view.motion.gap(ui, count);
            let Some(drag) = active else {
                view.motion.fade_guide(ui, origin);
                return;
            };
            let Some(pos) = ui.ctx().pointer_interact_pos() else {
                return;
            };
            let Some(source) = images.iter().find(|item| item.id == drag.image) else {
                return;
            };
            motion::dragging(ui, &drag, source, pos, thumb_size);
            if let Some((i, row, thumb)) = target
                && images[i].id != drag.image
            {
                let y = if drag.from < i {
                    row.bottom() + 3.
                } else {
                    row.top() - 3.
                };
                let line = Rect::from_x_y_ranges(row.x_range(), y..=y).translate(-origin.to_vec2());
                theme::reorder::line(&mut view.motion.guide, ui, origin, line, 1.);
                if ui.input(|i| i.pointer.primary_released()) {
                    egui::DragAndDrop::clear_payload(ui.ctx());
                    reorder = Some((drag.image, i, Some(pos - thumb.center())));
                }
            } else {
                view.motion.guide = None;
            }
        });
    if let Some((i, thumb)) = remove {
        view.motion.remove(ui, images.remove(i), i, stride, thumb);
    } else if let Some((image, to, release)) = reorder
        && let Some(from) = images.iter().position(|item| item.id == image)
    {
        let item = images.remove(from);
        images.insert(to, item);
        view.motion.land(ui, from, to, stride, release);
    }
    if remove.is_some() || reorder.is_some() {
        view.index = images
            .iter()
            .position(|item| item.id == current)
            .unwrap_or_else(|| view.index.min(images.len().saturating_sub(1)));
    }
}

fn edit_caption(ui: &mut Ui, item: &mut Item, width: f32) {
    let field = ui
        .add(
            theme::search_field_size(&mut item.caption, "Add a caption…", 13.5)
                .margin(egui::Margin::symmetric(8, 5))
                .desired_width(width),
        )
        .accessible_name(format!("Caption for {}", item.image.name));
    block_field(&field);
}
