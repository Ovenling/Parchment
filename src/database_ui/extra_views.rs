//! Alternative layouts over the same filtered rows and evaluated properties.
use std::sync::{Arc, OnceLock, Weak, mpsc};

use chrono::{Datelike, Days, Local, NaiveDate};
use egui::{
    Align2, CursorIcon, FontId, PointerButton, Rect, Response, Sense, StrokeKind, Vec2, pos2, vec2,
};

use super::*;
use crate::{images, page_icons};

pub(super) fn text(ui: &Ui, rect: Rect, label: &str, font: FontId, color: Color32) {
    if rect.width() <= 0.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    let position = rect.left_center() - vec2(0.0, galley.size().y * 0.5);
    ui.painter().galley(position, galley, color);
}

fn small(ui: &Ui, rect: Rect, label: &str) {
    text(
        ui,
        rect,
        label,
        FontId::proportional(12.5),
        theme::palette().muted,
    );
}

fn plus(ui: &Ui, rect: Rect, label: &str) {
    let center = rect.left_center() + vec2(9.0, 0.0);
    theme::icon(ui, Icon::Plus, 15.0)
        .tint(theme::palette().accent)
        .paint_at(ui, Rect::from_center_size(center, Vec2::splat(15.0)));
    let mut name = rect;
    name.min.x += 22.0;
    text(
        ui,
        name,
        label,
        FontId::proportional(14.0),
        theme::palette().accent,
    );
}

fn box_style(response: &Response, selected: bool) -> (Color32, Stroke) {
    let active = response.hovered() || response.has_focus();
    let fill = if selected {
        theme::palette().tint
    } else if active {
        theme::palette().hover
    } else {
        theme::palette().surface
    };
    let color = if response.has_focus() || selected {
        theme::palette().accent
    } else if active {
        theme::palette().control_outline
    } else {
        theme::palette().line
    };
    (fill, Stroke::new(1.0, color))
}

pub(super) struct Records<'a> {
    db: &'a Collection,
    pages: &'a SharedMap<Page>,
    computed: &'a ComputedValues,
    properties: Vec<&'a Property>,
    show_icon: bool,
}

impl<'a> Records<'a> {
    pub(super) fn new(
        db: &'a Collection,
        pages: &'a SharedMap<Page>,
        view: &View,
        computed: &'a ComputedValues,
    ) -> Self {
        Self {
            db,
            pages,
            computed,
            properties: visible_properties(db, view),
            show_icon: !view.hide_page_icons,
        }
    }

    fn value(&self, page: Id, property: &Property) -> Option<String> {
        if let Some(error) = self.computed.error(page, property.id) {
            return Some(format!("Error ({error})"));
        }
        let value = self
            .computed
            .value(&self.db.records[&page], page, property.id)?;
        let display = display_value(property, value, self.pages);
        (!display.trim().is_empty()).then_some(display)
    }

    fn title(&self, ui: &Ui, mut rect: Rect, page: Id, selected: bool) -> f32 {
        let page = &self.pages[&page];
        if self.show_icon {
            let center = rect.left_center() + vec2(8.0, 0.0);
            page_icons::image(
                ui,
                page.icon.as_deref(),
                Icon::FileText,
                16.0,
                if selected {
                    theme::palette().accent
                } else {
                    theme::palette().muted
                },
            )
            .paint_at(ui, Rect::from_center_size(center, Vec2::splat(16.0)));
            rect.min.x += 22.0;
        }
        text(
            ui,
            rect,
            page.display_title(),
            bold(14.0),
            theme::palette().ink,
        );
        rect.left()
    }

    pub(super) fn record_row(
        &self,
        ui: &Ui,
        rect: Rect,
        id: Id,
        skip: Id,
        record: &mut RecordSelection,
    ) {
        let title = self.pages[&id].display_title();
        let summary = self
            .properties
            .iter()
            .filter(|property| property.id != skip)
            .filter_map(|property| {
                self.value(id, property)
                    .map(|value| format!("{} {value}", property.name))
            })
            .collect::<Vec<_>>()
            .join("  ·  ");
        let response = ui
            .interact(rect, ui.make_persistent_id(("open", id)), Sense::click())
            .accessible_name(format!("Open {title}"))
            .on_hover_cursor(CursorIcon::PointingHand);
        let selected = record.current == Some(id);
        if response.hovered() || selected || response.has_focus() {
            let (fill, stroke) = box_style(&response, selected);
            ui.painter()
                .rect(rect.shrink(1.0), 6, fill, stroke, StrokeKind::Inside);
        }
        let content = rect.shrink2(vec2(9.0, 0.0));
        if summary.is_empty() {
            self.title(ui, content, id, selected);
            response.clone().on_hover_text(title);
        } else {
            let x = self.title(ui, content.translate(vec2(0.0, -8.0)), id, selected);
            let mut detail = content.translate(vec2(0.0, 9.0));
            detail.min.x = x;
            small(ui, detail, &summary);
            response
                .clone()
                .on_hover_text(format!("{title}\n{summary}"));
        }
        record.activate(&response, id);
    }
}

fn add_row(ui: &mut Ui, label: &str) -> bool {
    ui.add(
        Button::new((
            theme::icon(ui, Icon::Plus, 15.0).tint(theme::palette().accent),
            RichText::new(label)
                .size(14.0)
                .color(theme::palette().accent),
        ))
        .frame_when_inactive(false)
        .truncate(),
    )
    .clicked()
}

fn missing_field(
    ui: &mut Ui,
    view: &View,
    db: &mut Collection,
    pages: &mut SharedMap<Page>,
    record: &mut RecordSelection,
    hint: &str,
) {
    ui.weak(hint);
    if add_row(ui, tools::NEW_RECORD) {
        record.open = Some(db.add_record_in_view(pages, view));
    }
}

// The texture cache follows visible cards. Holding the original Arc ensures
// undo and cover replacement invalidate only the affected thumbnails.
struct Cover {
    source: crate::model::Media,
    picture: OnceLock<Option<(egui::TextureHandle, bool)>>,
}

type Covers = egui::cache::FramePublisher<Id, Arc<Cover>>;
type CoverRequest = (egui::Context, Weak<Cover>);

// One decoder per app context bounds peak memory. Skip queued work for
// cards scrolled away or replaced while a previous image was decoding.
fn cover_worker() -> mpsc::Sender<CoverRequest> {
    let (send, receive) = mpsc::channel::<CoverRequest>();
    let _ = std::thread::Builder::new()
        .name("gallery".into())
        .spawn(move || {
            for (ctx, ticket) in receive {
                let Some(cover) = ticket.upgrade() else {
                    continue;
                };
                let picture = cover
                    .source
                    .load()
                    .and_then(|bytes| images::decode(&bytes, 16384))
                    .ok()
                    .map(|image| {
                        let rgba = image.thumbnail(512, 384).into_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let alpha = rgba.pixels().any(|pixel| pixel[3] < 255);
                        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                        (
                            ctx.load_texture("gallery-cover", pixels, egui::TextureOptions::LINEAR),
                            alpha,
                        )
                    });
                let _ = cover.picture.set(picture);
                ctx.request_repaint();
            }
        });
    send
}

pub(crate) fn cover(ui: &Ui, page: &Page, bytes: &crate::model::Media, rect: Rect) {
    thumbnail(ui, page.id, bytes, rect);
}

pub(crate) fn thumbnail(ui: &Ui, id: Id, bytes: &crate::model::Media, rect: Rect) {
    let corners = egui::CornerRadius {
        nw: 7,
        ne: 7,
        ..Default::default()
    };
    thumbnail_with_corners(ui, id, bytes, rect, corners);
}

pub(crate) fn thumbnail_with_corners(
    ui: &Ui,
    id: Id,
    bytes: &crate::model::Media,
    rect: Rect,
    corners: egui::CornerRadius,
) {
    let cached = ui.memory_mut(|m| m.caches.cache::<Covers>().get(&id).cloned());
    let cover = cached
        .filter(|item| item.source.identity() == bytes.identity())
        .unwrap_or_else(|| {
            let cover = Arc::new(Cover {
                source: bytes.clone(),
                picture: OnceLock::new(),
            });
            let task = (ui.ctx().clone(), Arc::downgrade(&cover));
            let id = egui::Id::unique("gallery-worker");
            if ui
                .data_mut(|d| d.get_temp_mut_or_insert_with(id, cover_worker).send(task))
                .is_err()
            {
                let _ = cover.picture.set(None);
            }
            cover
        });
    ui.painter()
        .rect_filled(rect, corners, theme::palette().control);
    let picture = cover.picture.get();
    if let Some(Some((handle, alpha))) = picture {
        let size = handle.size_vec2();
        let scale = rect.size() / size;
        let image = egui::Image::new(handle);
        if *alpha {
            let fit = (rect.shrink(5.0).size() / size).min_elem();
            image.paint_at(ui, Rect::from_center_size(rect.center(), size * fit));
        } else {
            let uv = Rect::from_center_size(pos2(0.5, 0.5), scale / scale.max_elem());
            image.uv(uv).corner_radius(corners).paint_at(ui, rect);
        }
    } else if picture.is_some() {
        small(ui, rect.shrink(12.0), "Cover unavailable");
    }
    ui.memory_mut(|m| m.caches.cache::<Covers>().set(id, cover));
}

const PROPERTY_HEIGHT: f32 = 22.0;

fn gallery_card(
    ui: &Ui,
    records: &Records<'_>,
    id: Id,
    rect: Rect,
    photo: f32,
    record: &mut RecordSelection,
) {
    let page = &records.pages[&id];
    let response = ui
        .interact(rect, ui.make_persistent_id(("gallery", id)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .accessible_name(format!("Open {}", page.display_title()));
    let selected = record.current == Some(id);
    let (fill, stroke) = box_style(&response, selected);
    ui.painter().rect_filled(rect, 8, fill);
    if let Some(bytes) = &page.cover {
        cover(
            ui,
            page,
            bytes,
            Rect::from_min_size(rect.min, vec2(rect.width(), photo)),
        );
    }
    let mut line = rect.shrink2(vec2(12.0, 0.0));
    line.min.y += photo + 7.0;
    line.set_height(24.0);
    records.title(ui, line, id, selected);
    line.min.y += 28.0;
    line.set_height(PROPERTY_HEIGHT);
    let mut tip = page.display_title().to_owned();
    for property in &records.properties {
        let mut label = line;
        label.set_width((line.width() * 0.39).min(110.0));
        small(ui, label, &property.name);
        let mut value = line;
        value.min.x = label.right() + 6.0;
        let display = records
            .value(id, property)
            .unwrap_or_else(|| "—".to_owned());
        tip.push_str(&format!("\n{}  {display}", property.name));
        if let Some(choice) = selected_choice(property, records.db.records[&id].get(&property.id)) {
            let (dot, tint) = choice_colors(Some(choice));
            let font = FontId::proportional(12.5);
            let width = ui
                .painter()
                .layout_no_wrap(display.clone(), font.clone(), theme::palette().ink)
                .size()
                .x
                + 26.0;
            let mut chip = value.shrink2(vec2(0.0, 1.5));
            chip.set_width(width.min(value.width()));
            ui.painter().rect_filled(chip, 6, tint);
            ui.painter()
                .circle_filled(chip.left_center() + vec2(9.0, 0.0), 3.5, dot);
            value.min.x += 17.0;
            value.max.x -= 5.0;
            text(ui, value, &display, font, theme::palette().ink);
        } else {
            text(
                ui,
                value,
                &display,
                FontId::proportional(13.0),
                theme::palette().nav_text,
            );
        }
        line = line.translate(vec2(0.0, PROPERTY_HEIGHT));
    }
    ui.painter()
        .rect_stroke(rect, 8, stroke, StrokeKind::Inside);
    record.activate(&response.on_hover_text(tip), id);
}

const GALLERY_GAP: f32 = 10.0;

#[derive(Clone, Copy, PartialEq)]
struct GallerySize {
    columns: usize,
    width: f32,
    base: f32,
}

struct GalleryTile {
    rect: Rect,
    photo: f32,
}

struct GalleryLayout {
    size: GallerySize,
    tiles: Vec<GalleryTile>,
    height: f32,
}

impl GalleryLayout {
    fn new(size: GallerySize, covers: impl Iterator<Item = bool>) -> Self {
        let mut tops = vec![0.0f32; size.columns];
        // Source order is also sorted by top edge because each tile goes
        // into the shortest lane. The last tile creates a new record.
        let tiles = covers
            .map(Some)
            .chain([None])
            .map(|cover| {
                let (index, top) = tops
                    .iter_mut()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| a.total_cmp(b))
                    .unwrap();
                let photo = if cover == Some(true) {
                    (size.width * 0.52).clamp(92.0, 164.0)
                } else {
                    0.0
                };
                let height = if cover.is_some() {
                    size.base + photo
                } else {
                    44.0
                };
                let rect = Rect::from_min_size(
                    pos2(index as f32 * (size.width + GALLERY_GAP), *top),
                    vec2(size.width, height),
                );
                *top = rect.bottom() + GALLERY_GAP;
                GalleryTile { rect, photo }
            })
            .collect();
        Self {
            size,
            tiles,
            height: tops.into_iter().fold(0.0, f32::max),
        }
    }

    fn visible(&self, clip: Rect) -> std::ops::Range<usize> {
        // Bottom edges are not sorted: a short card can follow a tall cover.
        // Include at most one maximum card height above the viewport.
        let first = self
            .tiles
            .partition_point(|tile| tile.rect.top() < clip.top() - self.size.base - 164.0);
        let end = self
            .tiles
            .partition_point(|tile| tile.rect.top() <= clip.bottom());
        first.min(end)..end
    }

    fn for_rows(ui: &Ui, size: GallerySize, ids: &[Id], pages: &SharedMap<Page>) -> Arc<Self> {
        type Layouts = egui::cache::FramePublisher<egui::Id, Arc<GalleryLayout>>;
        let key = ui.make_persistent_id("gallery-layout");
        let cached = ui.memory_mut(|m| m.caches.cache::<Layouts>().get(&key).cloned());
        // Only cover presence affects placement. Titles, icons and property
        // values come directly from the visible pages, even after reordering.
        let covers = ids.iter().map(|id| pages[id].cover.is_some());
        let layout = cached
            .filter(|layout| {
                layout.size == size
                    && layout.tiles.len() == ids.len() + 1
                    && covers
                        .clone()
                        .zip(&layout.tiles)
                        .all(|(cover, tile)| cover == (tile.photo > 0.0))
            })
            .unwrap_or_else(|| Arc::new(Self::new(size, covers)));
        ui.memory_mut(|m| m.caches.cache::<Layouts>().set(key, layout.clone()));
        layout
    }
}

pub(super) fn gallery(
    ui: &mut Ui,
    view: &View,
    rows: WindowedRows<'_>,
    height: f32,
    record: &mut RecordSelection,
) {
    let db = &rows.workspace.collections[&rows.collection];
    let pages = &rows.workspace.pages;
    let properties = visible_properties(db, view);
    let add = ScrollArea::vertical()
        .id_salt("gallery")
        .content_margin(egui::Margin {
            right: 10,
            ..egui::Margin::ZERO
        })
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let available = ui.available_width();
            let columns =
                (((available + GALLERY_GAP) / (218.0 + GALLERY_GAP)).floor() as usize).max(1);
            let size = GallerySize {
                columns,
                width: ((available + GALLERY_GAP) / columns as f32).floor() - GALLERY_GAP,
                base: 44.0 + properties.len() as f32 * PROPERTY_HEIGHT,
            };
            let layout = GalleryLayout::for_rows(ui, size, rows.ids, pages);
            let start = ui.next_widget_position();
            let mut add = false;
            let visible = layout.visible(ui.clip_rect().translate(-start.to_vec2()));
            let ids = visible
                .clone()
                .filter(|&i| ui.is_rect_visible(layout.tiles[i].rect.translate(start.to_vec2())))
                .filter_map(|i| rows.ids.get(i).copied());
            rows.computed
                .populate(rows.workspace, db, rows.hidden, ids, |p| {
                    properties.iter().any(|field| field.id == p.id)
                });
            let records = Records {
                db,
                pages,
                properties,
                computed: rows.computed,
                show_icon: !view.hide_page_icons,
            };
            for i in visible {
                let tile = &layout.tiles[i];
                let rect = tile.rect.translate(start.to_vec2());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                if let Some(&id) = rows.ids.get(i) {
                    gallery_card(ui, &records, id, rect, tile.photo, record);
                } else {
                    let label = tools::NEW_RECORD;
                    let response = ui
                        .interact(rect, ui.make_persistent_id("new-tile"), Sense::click())
                        .accessible_name(label)
                        .on_hover_cursor(CursorIcon::PointingHand);
                    let (fill, stroke) = box_style(&response, false);
                    ui.painter().rect(rect, 8, fill, stroke, StrokeKind::Inside);
                    plus(ui, rect.shrink(10.0), label);
                    add = response.clicked();
                }
            }
            ui.set_min_height(layout.height);
            add
        })
        .inner;
    if add {
        let db = rows
            .workspace
            .collections
            .get_mut(&rows.collection)
            .unwrap();
        record.open = Some(db.add_record_in_view(&mut rows.workspace.pages, view));
    }
}

mod chart;
mod timeline;

pub(super) use chart::chart;
pub(crate) use chart::preview_chart;
pub(super) use timeline::timeline;
#[cfg(test)]
use timeline::timeline_dates;

fn groups(db: &Collection, property: &Property, rows: &[Id]) -> BTreeMap<Option<Id>, Vec<Id>> {
    let mut groups: BTreeMap<Option<Id>, Vec<Id>> = property
        .options
        .iter()
        .map(|option| (Some(option.id), Vec::new()))
        .collect();
    for &id in rows {
        let group = match db.records[&id].get(&property.id) {
            Some(Value::Select(choice)) if groups.contains_key(&Some(*choice)) => Some(*choice),
            _ => None,
        };
        groups.entry(group).or_default().push(id);
    }
    if groups.is_empty() {
        groups.insert(None, Vec::new());
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Pos2, RawInput};

    #[test]
    fn gallery_slices_match_full_masonry_including_tall_covers_and_add_tile() {
        let size = GallerySize {
            columns: 4,
            width: 244.0,
            base: 66.0,
        };
        let layout = GalleryLayout::new(size, (0..10_000).map(|i| i % 3 == 0));
        assert_eq!(layout.tiles.len(), 10_001);
        assert_eq!(layout.tiles.last().unwrap().rect.height(), 44.0);
        for y in [0.0, 125.0, layout.height * 0.5, layout.height - 300.0] {
            let clip = Rect::from_min_size(pos2(0.0, y), vec2(1020.0, 300.0));
            let visible = layout.visible(clip);
            assert!(visible.len() < 40);
            let hit = |i: &usize| layout.tiles[*i].rect.intersects(clip);
            assert_eq!(
                visible.filter(hit).collect::<Vec<_>>(),
                (0..layout.tiles.len()).filter(hit).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn gallery_reuses_geometry_until_cover_presence_or_dimensions_change() {
        let ctx = egui::Context::default();
        let size = GallerySize {
            columns: 1,
            width: 250.0,
            base: 44.0,
        };
        ctx.run_ui(Default::default(), |ui| {
            let page = Page::new("Before");
            let id = page.id;
            let mut pages = SharedMap::from_iter([(id, page)]);
            let initial = GalleryLayout::for_rows(ui, size, &[id], &pages);
            pages.get_mut(&id).unwrap().title = "After".into();
            assert!(Arc::ptr_eq(
                &initial,
                &GalleryLayout::for_rows(ui, size, &[id], &pages)
            ));
            pages.get_mut(&id).unwrap().cover = Some(vec![1u8].into());
            let changed = GalleryLayout::for_rows(ui, size, &[id], &pages);
            assert!(changed.height > initial.height);
            let size = GallerySize {
                width: 315.0,
                ..size
            };
            let wider = GalleryLayout::for_rows(ui, size, &[id], &pages);
            assert!(wider.height > changed.height);
            let empty = GalleryLayout::for_rows(ui, size, &[], &pages);
            assert_eq!(empty.tiles.len(), 1);
        })
        .drop_without_applying_deltas();
    }

    fn pointer(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            pressed,
            button,
            modifiers: Default::default(),
        }
    }

    #[test]
    fn chart_uses_filtered_order_and_assigns_new_records_in_the_expanded_group() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut db = Collection::new("Projects");
        let mut pages = SharedMap::default();
        let view = db.views[0].clone();
        let field = view.group_by.unwrap();
        let option = db.properties[0].options[0].id;
        let [a, b, hidden, empty] =
            ["Alpha", "Beta", "Hidden", "Unassigned"].map(|title| db.add_record(&mut pages, title));
        for page in [a, b, hidden] {
            db.records
                .get_mut(&page)
                .unwrap()
                .insert(field, Value::Select(option));
        }
        let visible = [b, empty, a];
        let stats = groups(&db, &db.properties[0], &visible);
        assert_eq!(stats[&Some(option)], [b, a]);
        assert_eq!(stats[&None], [empty]);

        let mut frame = |events| {
            let mut selection = RecordSelection::default();
            let output = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(340.0);
                    chart(
                        ui,
                        &view,
                        &mut db,
                        &mut pages,
                        ViewRows {
                            ids: &visible,
                            computed: &ComputedValues::default(),
                        },
                        620.0,
                        &mut selection,
                    );
                },
            );
            let mut positions = BTreeMap::new();
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    positions.insert(
                        text.galley.job.text.clone(),
                        text.pos + text.galley.size() * 0.5,
                    );
                }
            }
            output.drop_without_applying_deltas();
            (selection, positions)
        };
        let group = frame(vec![]).1["To do"];
        frame(vec![
            Event::PointerMoved(group),
            pointer(group, PointerButton::Primary, true),
        ]);
        frame(vec![pointer(group, PointerButton::Primary, false)]);
        let (_, positions) = frame(vec![]);
        assert!(positions["Beta"].y < positions["Alpha"].y);
        let beta = positions["Beta"];
        frame(vec![
            Event::PointerMoved(beta),
            pointer(beta, PointerButton::Middle, true),
        ]);
        let opened = frame(vec![pointer(beta, PointerButton::Middle, false)]).0;
        assert_eq!(opened.page_open, Some((b, menu::PageOpen::NewTab)));
        assert_eq!(opened.open, None);
        let new = positions[tools::NEW_RECORD];
        frame(vec![
            Event::PointerMoved(new),
            pointer(new, PointerButton::Primary, true),
        ]);
        let added = frame(vec![pointer(new, PointerButton::Primary, false)])
            .0
            .open
            .unwrap();
        assert_eq!(db.records[&added][&field], Value::Select(option));
    }

    #[test]
    fn timeline_date_header_creates_on_that_day_even_at_narrow_widths() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut db = Collection::new("Projects");
        let field = db.add_property("Due", PropertyKind::Date);
        let view = db.views[0].clone();
        let mut pages = SharedMap::default();
        let date = NaiveDate::from_ymd_opt(2026, 2, 28).unwrap();
        assert_eq!(timeline_dates(date, 2)[1], date.succ_opt().unwrap());
        let mut frame = |events| {
            let mut pos = Pos2::ZERO;
            let mut selected = RecordSelection::default();
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(300.0);
                    let key = ui.make_persistent_id(("timeline", field));
                    ui.data_mut(|d| d.insert_temp(key, date));
                    timeline(
                        ui,
                        &view,
                        &mut db,
                        &mut pages,
                        ViewRows {
                            ids: &[],
                            computed: &ComputedValues::default(),
                        },
                        300.0,
                        &mut selected,
                    );
                    pos = ctx
                        .read_response(ui.make_persistent_id(("new-on", date)))
                        .unwrap()
                        .rect
                        .center();
                },
            )
            .drop_without_applying_deltas();
            (pos, selected.open)
        };
        let pos = frame(vec![]).0;
        frame(vec![
            Event::PointerMoved(pos),
            pointer(pos, PointerButton::Primary, true),
        ]);
        let added = frame(vec![pointer(pos, PointerButton::Primary, false)])
            .1
            .unwrap();
        assert_eq!(db.records[&added][&field], Value::Date(date));
    }
}
