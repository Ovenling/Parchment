use super::*;
use egui::{DragAndDrop, Rect, Response, vec2};
use std::sync::Arc;

const LANE_INSET: i8 = 6;
const CARD_WIDTH: f32 = 184.0;
const LANE_WIDTH: f32 = CARD_WIDTH + 2.0 * (LANE_INSET as f32 + 1.0);
const LANE_RADIUS: u8 = 7;
const CARD_PADDING: i8 = 7;
const TITLE_HEIGHT: f32 = 18.0;
const VALUE_HEIGHT: f32 = 16.0;
const LINE_GAP: f32 = 2.0;

#[derive(Clone, Copy)]
pub(super) struct DraggedCard {
    source: egui::Id,
    pub(super) collection: Id,
    pub(super) page: Id,
    pub(super) grab_offset: egui::Vec2,
}

#[derive(Clone, Copy)]
struct DraggedColumn {
    source: egui::Id,
    grab_offset: egui::Vec2,
}

struct Column {
    choice: Option<Id>,
    header_id: egui::Id,
    rect: Rect,
    sections: Vec<Section>,
}

struct Section {
    choice: Option<Id>,
    header_bottom: f32,
    dragged: Option<egui::Id>,
    rect: Rect,
    cards: Arc<Vec<CardSlot>>,
    add: Response,
}

type Buckets = BTreeMap<Option<Id>, Arc<Vec<CardSlot>>>;

#[derive(Default)]
pub(super) struct Cache {
    gap: Option<f32>,
    columns: BTreeMap<Option<Id>, Buckets>,
}

struct CardSlot {
    page: Id,
    // Relative to the end of the section header, independent of scrolling.
    top: f32,
    bottom: f32,
}

fn push_card(bucket: &mut Vec<CardSlot>, page: Id, lines: usize, gap: f32) {
    let top = bucket.last().map_or(0.0, |last| last.bottom + gap);
    let height =
        2.0 * (CARD_PADDING as f32 + 1.0) + TITLE_HEIGHT + lines as f32 * (LINE_GAP + VALUE_HEIGHT);
    bucket.push(CardSlot {
        page,
        top,
        bottom: top + height,
    });
}

enum BoardDrop {
    Card {
        page: Id,
        destination: (Option<Id>, Option<Id>),
        before: Option<Id>,
    },
    Column {
        choice: Option<Id>,
        before: Option<Option<Id>>,
    },
}

impl Cache {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        view: &View,
        rows: WindowedRows<'_>,
        height: f32,
        record: &mut RecordSelection,
    ) {
        let db = rows
            .workspace
            .collections
            .get_mut(&rows.collection)
            .unwrap();
        let pages = &mut rows.workspace.pages;
        let Some(group) = view.group_by.and_then(|id| db.property(id)) else {
            ui.weak("Choose a select property under View settings to group these records.");
            return;
        };
        let subgroup = view.subgroup_by.and_then(|id| db.property(id));
        let properties = visible_properties(db, view);
        let gap = ui.spacing().item_spacing.y;
        if self.gap != Some(gap) {
            self.gap = Some(gap);
            self.columns.clear();
            for &id in rows.ids {
                let cells = &db.records[&id];
                let (column, section) = view.board_slot(cells);
                let bucket = self
                    .columns
                    .entry(column)
                    .or_default()
                    .entry(section)
                    .or_default();
                // Only occupied lines affect geometry. Defer formatting values,
                // resolving relation titles and building widgets until a card is visible.
                let lines = properties
                    .iter()
                    .filter(|property| {
                        rows.computed.value(cells, id, property.id).is_some()
                            || rows.computed.error(id, property.id).is_some()
                    })
                    .count();
                push_card(
                    Arc::get_mut(bucket).expect("new board geometry"),
                    id,
                    lines,
                    gap,
                );
            }
        }
        let mut add_to = None;
        let board_width =
            LANE_WIDTH + group.options.len() as f32 * (LANE_WIDTH + ui.spacing().item_spacing.x);
        let target = ScrollArea::new([board_width > ui.available_width().ceil(), true])
            .scroll_source(scroll_source(ui))
            .id_salt("board")
            .max_height(height)
            .animated(false)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut columns = Vec::with_capacity(group.options.len() + 1);
                ui.horizontal_top(|ui| {
                    for choice in view.board_groups(&group.options) {
                        let option =
                            choice.and_then(|id| group.options.iter().find(|c| c.id == id));
                        let cards = self.columns.get(&choice).cloned().unwrap_or_default();
                        let column = column(ui, option, subgroup, cards, |ui, id| {
                            let response = board_card(
                                ui,
                                db.id,
                                &pages[&id],
                                record.current == Some(id),
                                !view.hide_page_icons,
                                |ui| {
                                    for property in &properties {
                                        let text = if let Some(error) =
                                            rows.computed.error(id, property.id)
                                        {
                                            format!("{}  Error ({error})", property.name)
                                        } else if let Some(value) =
                                            rows.computed.value(&db.records[&id], id, property.id)
                                        {
                                            format!(
                                                "{}  {}",
                                                property.name,
                                                display_value(property, value, pages)
                                            )
                                        } else {
                                            continue;
                                        };
                                        let (line, response) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), VALUE_HEIGHT),
                                            egui::Sense::hover(),
                                        );
                                        extra_views::text(
                                            ui,
                                            line,
                                            &text,
                                            egui::FontId::proportional(12.5),
                                            theme::palette().muted,
                                        );
                                        response.on_hover_text(text);
                                    }
                                },
                            );
                            record.activate(&response, id);
                            response
                        });
                        if let Some(section) = column.sections.iter().find(|s| s.add.clicked()) {
                            add_to = Some((choice, section.choice));
                        }
                        columns.push(column);
                    }
                });
                drop_target(ui, &columns, db.id)
            })
            .inner;
        if let Some(slot) = add_to {
            // An explicit column or subgroup takes priority over a filter default.
            let id = db.add_record_in_view(pages, view);
            view.set_board_slot(db.records.get_mut(&id).unwrap(), slot);
            record.open = Some(id);
        }
        match target {
            Some(BoardDrop::Card {
                page,
                destination,
                before,
            }) => {
                db.move_board_card_to(view.id, rows.ids, page, destination, before);
            }
            Some(BoardDrop::Column { choice, before }) => {
                db.move_board_group(view.id, choice, before);
            }
            None => {}
        }
    }
}

fn column(
    ui: &mut Ui,
    option: Option<&Choice>,
    subgroup: Option<&Property>,
    mut buckets: Buckets,
    mut draw_card: impl FnMut(&mut Ui, Id) -> Response,
) -> Column {
    let choice = option.map(|o| o.id);
    let name = option.map_or("No value", |o| o.name.as_str());
    let header_id = ui.make_persistent_id(("board-column", choice));
    let dragging = dragging::<DraggedColumn>(ui, header_id);
    let mut surface = surface(ui, header_id, dragging);
    if dragging
        && let Some(payload) = DragAndDrop::payload::<DraggedColumn>(ui.ctx())
        && let Some(pointer) = ui.ctx().pointer_interact_pos()
    {
        // A floating lane can extend far below the screen. Cull against the
        // screen in the preview's original coordinates before translating it.
        let delta = pointer - surface.next_widget_position() - payload.grab_offset;
        surface.set_clip_rect(ui.ctx().content_rect().translate(-delta));
    }
    let (dot, tint) = choice_colors(option);
    let colored = choice.is_some() && dot != theme::palette().muted;
    let fill = if colored {
        tint
    } else {
        theme::palette().control
    };
    let mut lane = Frame::new()
        .inner_margin(LANE_INSET)
        .corner_radius(LANE_RADIUS)
        .fill(fill)
        .stroke(Stroke::new(
            1.0,
            if dragging {
                theme::palette().accent
            } else {
                Color32::TRANSPARENT
            },
        ))
        .begin(&mut surface);
    let count: usize = buckets.values().map(|cards| cards.len()).sum();
    let mut sections = Vec::new();
    let header = lane
        .content_ui
        .vertical(|ui| {
            ui.set_width(CARD_WIDTH);
            let header = ui.horizontal(|ui| {
                ui.add_space(2.0);
                if colored {
                    let (slot, _) = ui.allocate_exact_size(vec2(9.0, 9.0), egui::Sense::hover());
                    ui.painter().circle_filled(slot.center(), 4.0, dot);
                }
                let label = RichText::new(name)
                    .font(bold(14.0))
                    .color(theme::palette().ink);
                ui.allocate_ui(vec2(ui.available_width() - 36.0, 23.0), |ui| {
                    ui.add(Label::new(label).selectable(false).truncate());
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(3.0);
                    ui.add(
                        Label::new(
                            RichText::new(count.to_string())
                                .size(13.0)
                                .color(theme::palette().muted),
                        )
                        .selectable(false),
                    );
                });
            });
            let options = subgroup.map_or(&[][..], |property| property.options.as_slice());
            for option in options.iter().map(Some).chain([None]) {
                let key = option.map(|o| o.id);
                let cards = buckets.remove(&key).unwrap_or_default();
                let section = ui
                    .push_id(("section", key), |ui| {
                        section(ui, name, subgroup, option, cards, &mut draw_card)
                    })
                    .inner;
                sections.push(section);
            }
            header.response.rect
        })
        .inner;
    let rect = lane.allocate_space(&mut surface).rect;
    ui.advance_cursor_after_rect(rect);
    let header_bottom = header.bottom() + ui.spacing().item_spacing.y * 0.5;
    let header = Rect::from_min_max(rect.min, egui::pos2(rect.right(), header_bottom));
    let response = if can_arrange(ui) {
        ui.interact(header, header_id, egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(format!("{name} · Drag to move column"))
    } else {
        ui.interact(header, header_id, egui::Sense::hover())
    };
    if response.drag_started_by(egui::PointerButton::Primary) {
        response.dnd_set_drag_payload(DraggedColumn {
            source: header_id,
            grab_offset: grab_offset(ui, rect),
        });
    }
    if response.hovered() {
        lane.frame.stroke.color = if colored { dot } else { theme::palette().line };
    }
    lane.paint(&surface);
    if dragging && let Some(payload) = DragAndDrop::payload::<DraggedColumn>(ui.ctx()) {
        ui.painter()
            .rect_filled(rect, LANE_RADIUS, theme::palette().tint);
        move_preview(ui, header_id, rect, payload.grab_offset);
    }
    Column {
        choice,
        header_id,
        rect,
        sections,
    }
}

fn section(
    ui: &mut Ui,
    column: &str,
    subgroup: Option<&Property>,
    option: Option<&Choice>,
    cards: Arc<Vec<CardSlot>>,
    draw_card: &mut impl FnMut(&mut Ui, Id) -> Response,
) -> Section {
    let key = option.map(|choice| choice.id);
    let mut new_label = format!("{} in {column}", tools::NEW_RECORD);
    let add = subgroup.map(|property| {
        let label = option.map_or_else(|| format!("No {}", property.name), |o| o.name.clone());
        let (color, _) = choice_colors(option);
        new_label.push_str(&format!(" · {label}"));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (slot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(slot.center(), 3.5, color);
            ui.add_sized(
                vec2(
                    ui.available_width() - if theme::touch(ui.ctx()) { 77. } else { 63. },
                    24.0,
                ),
                Label::new(
                    RichText::new(&label)
                        .color(theme::palette().ink)
                        .font(bold(13.0)),
                )
                .selectable(false)
                .truncate(),
            )
            .on_hover_text(format!("{} · {label}", property.name));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let add = crate::dialog::touch_icon_button(ui, Icon::Plus, &new_label, true);
                ui.add(
                    Label::new(
                        RichText::new(cards.len().to_string())
                            .size(12.5)
                            .color(theme::palette().muted),
                    )
                    .selectable(false),
                );
                add
            })
            .inner
        })
        .inner
    });
    let origin = ui.next_widget_position();
    let mut dragged = None;
    if let Some(last) = cards.last() {
        let bounds = Rect::from_min_size(origin, vec2(CARD_WIDTH, last.bottom));
        let clip = ui.clip_rect().translate(-origin.to_vec2());
        let first = cards.partition_point(|c| c.bottom < clip.top());
        let end = cards.partition_point(|c| c.top <= clip.bottom());
        let visible = if ui.is_rect_visible(bounds) {
            first..end
        } else {
            0..0
        };
        // Keep the dragged card alive when auto-scrolling takes its slot
        // outside the viewport. Its persistent ID belongs to this section.
        let active = DragAndDrop::payload::<DraggedCard>(ui.ctx());
        let floating = active
            .as_ref()
            .and_then(|drag| cards.iter().position(|c| c.page == drag.page))
            .filter(|i| !visible.contains(i));
        for i in visible.chain(floating) {
            let slot = &cards[i];
            let rect = Rect::from_min_size(
                origin + vec2(0., slot.top),
                vec2(CARD_WIDTH, slot.bottom - slot.top),
            );
            let mut item = ui.new_child(egui::UiBuilder::new().id_salt(slot.page).max_rect(rect));
            let response = draw_card(&mut item, slot.page);
            if response.drag_started()
                || active
                    .as_ref()
                    .is_some_and(|drag| drag.source == response.id)
            {
                dragged = Some(response.id);
            }
        }
        ui.advance_cursor_after_rect(bounds);
    } else {
        // Preserve an insertion target for unassigned and empty sections.
        ui.add_space(if subgroup.is_some() { 9.0 } else { 32.0 });
    }
    let add = add.unwrap_or_else(|| {
        ui.add(
            Button::new((
                theme::icon(ui, Icon::Plus, 15.0).tint(theme::palette().muted),
                RichText::new(tools::NEW_RECORD)
                    .size(14.0)
                    .color(theme::palette().muted),
                Atom::grow(),
            ))
            .min_size(vec2(
                CARD_WIDTH,
                if theme::touch(ui.ctx()) {
                    TOUCH_TARGET
                } else {
                    28.
                },
            ))
            .frame_when_inactive(false)
            .gap(6.0)
            .truncate(),
        )
        .accessible_name(new_label)
    });
    Section {
        choice: key,
        header_bottom: origin.y,
        dragged,
        rect: ui.min_rect(),
        cards,
        add,
    }
}

fn dragging<T: 'static + Send + Sync>(ui: &Ui, id: egui::Id) -> bool {
    ui.ctx().is_being_dragged(id)
        && (ui.ctx().drag_started_id() == Some(id)
            || DragAndDrop::has_payload_of_type::<T>(ui.ctx()))
}

fn surface(ui: &mut Ui, id: egui::Id, dragging: bool) -> Ui {
    let mut builder = egui::UiBuilder::new().id_salt(id);
    if dragging {
        builder = builder.layer_id(egui::LayerId::new(egui::Order::Tooltip, id));
    }
    let mut surface = ui.new_child(builder);
    if dragging {
        // The source may scroll out of view while its preview is still under the cursor.
        surface.set_clip_rect(Rect::EVERYTHING);
    }
    surface
}

fn grab_offset(ui: &Ui, rect: Rect) -> egui::Vec2 {
    ui.input(|input| input.pointer.press_origin())
        .unwrap_or(rect.center())
        - rect.min
}

fn move_preview(ui: &Ui, id: egui::Id, rect: Rect, grab_offset: egui::Vec2) {
    if let Some(pointer) = ui.ctx().pointer_interact_pos() {
        // Keep the original slot in flow and move only the preview.
        let layer = egui::LayerId::new(egui::Order::Tooltip, id);
        let delta = pointer - rect.min - grab_offset;
        ui.ctx()
            .transform_layer_shapes(layer, egui::emath::TSTransform::from_translation(delta));
    }
}

// The preview can cover the entire insertion line. Keep its endpoints visible
// without drawing across the text on the floating card.
fn insertion_line(ui: &Ui, source: egui::Id, points: [egui::Pos2; 2]) {
    ui.painter()
        .line_segment(points, Stroke::new(3.0, theme::palette().accent));
    let layer = egui::LayerId::new(egui::Order::Tooltip, source);
    let painter = ui.ctx().layer_painter(layer).with_clip_rect(ui.clip_rect());
    for point in points {
        painter.circle(
            point,
            3.5,
            theme::palette().accent,
            Stroke::new(1.0, theme::palette().paper),
        );
    }
}

/// Use the same geometry for the preview and the eventual drop. Only a source
/// widget rendered by this board can commit a move, even for embedded views.
fn drop_target(ui: &mut Ui, columns: &[Column], collection: Id) -> Option<BoardDrop> {
    if !DragAndDrop::has_any_payload(ui.ctx()) || !ui.rect_contains_pointer(ui.min_rect()) {
        return None;
    }
    let pointer = ui.ctx().pointer_interact_pos()?;
    let target = if let Some(card) = DragAndDrop::payload::<DraggedCard>(ui.ctx()) {
        if card.collection != collection
            || !columns
                .iter()
                .flat_map(|col| &col.sections)
                .any(|section| section.dragged == Some(card.source))
        {
            return None;
        }
        let gutter = ui.spacing().item_spacing.x * 0.5;
        let column = columns.iter().find(|col| {
            pointer.x >= col.rect.left() - gutter && pointer.x <= col.rect.right() + gutter
        })?;
        let spacing = ui.spacing().item_spacing.y * 0.5;
        // The blank area below a shorter column belongs to its last section.
        let section = column
            .sections
            .iter()
            .find(|section| pointer.y <= section.rect.bottom() + spacing)
            .or_else(|| column.sections.last())?;
        let slot = section.cards.partition_point(|card| {
            pointer.y - section.header_bottom >= (card.top + card.bottom) * 0.5
        });
        let next = section.cards.get(slot);
        let y = if let Some(next) = next {
            section.header_bottom + next.top - spacing
        } else if let Some(last) = section.cards.last() {
            section.header_bottom + last.bottom + spacing
        } else {
            section.header_bottom
        };
        let target = if column.sections.len() > 1 {
            section.rect.expand2(vec2(4.0, spacing))
        } else {
            column.rect
        };
        #[cfg(any(target_os = "linux", windows))]
        ovenling_ui::drop_target(ui, target, 1, true);
        #[cfg(not(any(target_os = "linux", windows)))]
        ui.painter().rect_stroke(
            target,
            LANE_RADIUS,
            Stroke::new(1.0, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
        let ends = column.rect.shrink(5.0);
        insertion_line(
            ui,
            card.source,
            [egui::pos2(ends.left(), y), egui::pos2(ends.right(), y)],
        );
        BoardDrop::Card {
            page: card.page,
            destination: (column.choice, section.choice),
            before: next.map(|slot| slot.page),
        }
    } else {
        let column = DragAndDrop::payload::<DraggedColumn>(ui.ctx())?;
        let source = columns.iter().find(|col| col.header_id == column.source)?;
        let slot = columns.partition_point(|col| pointer.x >= col.rect.center().x);
        let next = columns.get(slot);
        let x = match (slot, next) {
            (0, Some(first)) => first.rect.left() + 5.0,
            (_, Some(right)) => (columns[slot - 1].rect.right() + right.rect.left()) * 0.5,
            (_, None) => columns.last()?.rect.right() - 5.0,
        };
        let ends = ui.min_rect().intersect(ui.clip_rect()).shrink(5.0);
        insertion_line(
            ui,
            column.source,
            [egui::pos2(x, ends.top()), egui::pos2(x, ends.bottom())],
        );
        BoardDrop::Column {
            choice: source.choice,
            before: next.map(|col| col.choice),
        }
    };
    if ui.input(|input| input.pointer.primary_released()) {
        DragAndDrop::clear_payload(ui.ctx());
        return Some(target);
    }
    // Scroll towards offscreen columns and cards without moving the grab point.
    let viewport = ui.clip_rect();
    let content = ui.min_rect();
    let mut direction = egui::Vec2::ZERO;
    for axis in 0..2 {
        if content.min[axis] < viewport.min[axis] && pointer[axis] < viewport.min[axis] + 28.0 {
            direction[axis] = 1.0;
        } else if content.max[axis] > viewport.max[axis]
            && pointer[axis] > viewport.max[axis] - 28.0
        {
            direction[axis] = -1.0;
        }
    }
    let distance = ui.input(|input| input.stable_dt.min(0.05)) * 420.0;
    ui.scroll_with_delta(direction * distance);
    None
}

pub(super) fn board_card(
    ui: &mut Ui,
    collection: Id,
    page: &Page,
    selected: bool,
    show_icon: bool,
    properties: impl FnOnce(&mut Ui),
) -> egui::Response {
    let id = ui.make_persistent_id(("board-card", page.id));
    let dragging = dragging::<DraggedCard>(ui, id);
    let mut surface = surface(ui, id, dragging);
    let mut card = Frame::new()
        .inner_margin(CARD_PADDING)
        .corner_radius(6)
        .fill(if selected {
            theme::palette().tint
        } else {
            theme::palette().surface
        })
        .stroke(Stroke::new(
            1.0,
            if selected {
                theme::palette().accent
            } else {
                theme::palette().line
            },
        ))
        .begin(&mut surface);
    let body = &mut card.content_ui;
    body.set_width(body.available_width());
    body.spacing_mut().item_spacing.y = LINE_GAP;
    let (mut title, _) = body.allocate_exact_size(
        vec2(body.available_width(), TITLE_HEIGHT),
        egui::Sense::hover(),
    );
    if show_icon {
        let icon = Rect::from_center_size(title.left_center() + vec2(7.5, 0.0), vec2(15.0, 15.0));
        crate::page_icons::image(
            body,
            page.icon.as_deref(),
            theme::Icon::FileText,
            15.0,
            theme::palette().muted,
        )
        .paint_at(body, icon);
        title.min.x += icon.width() + body.spacing().item_spacing.x;
    }
    extra_views::text(
        body,
        title,
        page.display_title(),
        egui::FontId::proportional(14.5),
        theme::palette().ink,
    );
    properties(body);

    // A single hit target keeps clicks and drags consistent across text, values and padding.
    let rect = card.allocate_space(&mut surface).rect;
    ui.advance_cursor_after_rect(rect);
    let response = if can_arrange(ui) {
        ui.interact(rect, id, egui::Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab)
    } else {
        ui.interact(rect, id, egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            selected,
            page.display_title(),
        )
    });
    if response.drag_started_by(egui::PointerButton::Primary) {
        response.dnd_set_drag_payload(DraggedCard {
            source: id,
            collection,
            page: page.id,
            grab_offset: grab_offset(ui, rect),
        });
    }
    if response.hovered() || response.has_focus() || dragging {
        card.frame.stroke.color = theme::palette().accent;
    }
    card.paint(&surface);
    if dragging && let Some(payload) = egui::DragAndDrop::payload::<DraggedCard>(ui.ctx()) {
        move_preview(ui, id, rect, payload.grab_offset);
    }
    response
}

#[cfg(test)]
fn test_bucket(ui: &Ui, key: Option<Id>, pages: &[Id]) -> Buckets {
    let mut slots = Vec::new();
    for &id in pages {
        push_card(&mut slots, id, 0, ui.spacing().item_spacing.y);
    }
    Buckets::from([(key, Arc::new(slots))])
}

#[cfg(test)]
fn slot_rect(section: &Section, index: usize) -> Rect {
    let slot = &section.cards[index];
    Rect::from_min_size(
        egui::pos2(section.rect.left(), section.header_bottom + slot.top),
        vec2(CARD_WIDTH, slot.bottom - slot.top),
    )
}

#[test]
fn cached_board_reuses_slots_until_group_membership_changes() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut w = Workspace::default();
    let mut db = Collection::new("Tasks");
    let page = db.add_record(&mut w.pages, "Task");
    let status = db.properties[0].id;
    let done = db.properties[0].options[2].id;
    let id = db.id;
    let mut pane = DatabaseUi::default();
    pane.invalidate_queries();
    pane.select_view(id, db.views[1].id);
    w.collections.insert(id, db);
    let frame = |pane: &mut DatabaseUi, w: &mut Workspace, group| {
        ctx.run_ui(Default::default(), |ui| {
            pane.show(ui, w, id, None, None);
        })
        .drop_without_applying_deltas();
        pane.queries.as_ref().unwrap()[0].geometry.board.columns[&group][&None].clone()
    };
    let first = frame(&mut pane, &mut w, None);
    let second = frame(&mut pane, &mut w, None);
    assert!(Arc::ptr_eq(&first, &second));
    let before = w.clone();
    w.collections
        .get_mut(&id)
        .unwrap()
        .records
        .get_mut(&page)
        .unwrap()
        .insert(status, Value::Select(done));
    pane.refresh_rows(&w, &BTreeSet::from([(id, page)]), Some(&before));
    let moved = frame(&mut pane, &mut w, Some(done));
    assert_eq!(moved[0].page, page);
    assert!(!Arc::ptr_eq(&first, &moved));
}

#[test]
fn scrolled_board_only_builds_visible_cards_and_keeps_full_drop_geometry() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let ids: Vec<_> = (0..10_000).map(|_| new_id()).collect();
    let collection = new_id();
    let mut rendered = Vec::new();
    ctx.run_ui(Default::default(), |ui| {
        rendered.clear();
        let mut slots = Vec::new();
        for (i, &id) in ids.iter().enumerate() {
            push_card(&mut slots, id, i % 3, ui.spacing().item_spacing.y);
        }
        let origin = ui.next_widget_position();
        let top = slots[5_000].top;
        let bottom = slots[5_002].bottom;
        let end = slots.last().unwrap().bottom;
        ui.set_clip_rect(Rect::from_min_max(
            origin + vec2(0.0, top + 1.0),
            origin + vec2(CARD_WIDTH, bottom - 1.0),
        ));
        ui.set_width(CARD_WIDTH);
        let section = section(ui, "Lane", None, None, Arc::new(slots), &mut |ui, id| {
            let mut page = Page::new("Visible");
            page.id = id;
            let i = 5_000 + rendered.len();
            let response = board_card(ui, collection, &page, false, true, |ui| {
                for _ in 0..i % 3 {
                    ui.allocate_exact_size(
                        vec2(ui.available_width(), VALUE_HEIGHT),
                        egui::Sense::hover(),
                    );
                }
            });
            rendered.push((id, response.rect));
            response
        });
        assert_eq!(rendered.len(), 3);
        for (n, (id, rect)) in rendered.iter().enumerate() {
            assert_eq!(*id, ids[5_000 + n]);
            assert_eq!(*rect, slot_rect(&section, 5_000 + n));
        }
        assert_eq!(section.cards.len(), ids.len());
        assert!(section.add.rect.top() >= origin.y + end);
    })
    .drop_without_applying_deltas();
}

#[test]
fn subgroup_headers_add_and_receive_cards_in_empty_buckets() {
    use egui::{Event, PointerButton, RawInput};
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let mut db = Collection::new("Projects");
    let priority = db.add_property("Priority", PropertyKind::Select);
    db.properties[1].options = vec![Choice::new("High"), Choice::new("Low")];
    let subgroup = db.property(priority).unwrap();
    let high = Some(subgroup.options[0].id);
    let low = Some(subgroup.options[1].id);
    let page = Page::new("Card");
    let option = &db.properties[0].options[2];
    let frame = |events| {
        let mut columns = Vec::new();
        let mut target = None;
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                columns.clear();
                ui.horizontal_top(|ui| {
                    columns.push(column(
                        ui,
                        None,
                        Some(subgroup),
                        test_bucket(ui, high, &[page.id]),
                        |ui, _| board_card(ui, db.id, &page, false, true, |_| {}),
                    ));
                    columns.push(column(
                        ui,
                        Some(option),
                        Some(subgroup),
                        Buckets::new(),
                        |_, _| unreachable!(),
                    ));
                });
                target = drop_target(ui, &columns, db.id);
            },
        )
        .drop_without_applying_deltas();
        (columns, target)
    };
    let pointer = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    let columns = frame(vec![]).0;
    let from = slot_rect(&columns[0].sections[0], 0).center();
    let empty = &columns[1].sections[1];
    assert_eq!(empty.choice, low);
    assert!(empty.cards.is_empty());
    let add = empty.add.rect.center();
    frame(vec![Event::PointerMoved(add), pointer(add, true)]);
    assert!(
        frame(vec![pointer(add, false)]).0[1].sections[1]
            .add
            .clicked()
    );
    for section in &columns[1].sections {
        let to = section.rect.center();
        frame(vec![Event::PointerMoved(from), pointer(from, true)]);
        frame(vec![Event::PointerMoved(to)]);
        assert!(
            matches!(frame(vec![pointer(to,false)]).1,Some(BoardDrop::Card {
            destination,before:None,..
        }) if destination == (Some(option.id),section.choice))
        );
    }
}

#[test]
fn drops_follow_card_and_column_slots_and_escape_cancels() {
    use egui::{Event, PointerButton, RawInput};

    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let collection = new_id();
    let option = Choice::new("Done");
    let done = Some(option.id);
    let pages = [Page::new("First"), Page::new("Second")];
    let ids = pages.each_ref().map(|page| page.id);
    let frame = |events| {
        let mut columns = Vec::new();
        let mut target = None;
        let input = RawInput {
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            columns.clear();
            ui.horizontal_top(|ui| {
                columns.push(column(
                    ui,
                    Some(&option),
                    None,
                    test_bucket(ui, None, &ids),
                    |ui, id| {
                        let page = pages.iter().find(|p| p.id == id).unwrap();
                        board_card(ui, collection, page, false, true, |_| {})
                    },
                ));
                columns.push(column(
                    ui,
                    None,
                    None,
                    Buckets::new(),
                    |_, _| unreachable!(),
                ));
            });
            target = drop_target(ui, &columns, collection);
        })
        .drop_without_applying_deltas();
        (columns, target)
    };
    let columns = frame(vec![]).0;
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    let drag = |from, to, cancel| {
        frame(vec![Event::PointerMoved(from), button(from, true)]);
        assert!(frame(vec![Event::PointerMoved(to)]).1.is_none());
        assert!(DragAndDrop::has_any_payload(&ctx));
        if cancel {
            frame(vec![Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
        frame(vec![button(to, false)]).1
    };
    let first = slot_rect(&columns[0].sections[0], 0).center_top() + vec2(0.0, 5.0);
    let second = slot_rect(&columns[0].sections[0], 1).center();
    let left = columns[0].rect.min + vec2(20.0, 14.0);
    let right = columns[1].rect.min + vec2(20.0, 14.0);
    let footer = columns[0].sections[0].add.rect.center();
    assert!(matches!(
        drag(first, footer, false),
        Some(BoardDrop::Card { destination, before: None, .. }) if destination == (done,None)
    ));
    assert!(matches!(
        drag(second, first, false),
        Some(BoardDrop::Card { page, destination, before: Some(next) })
            if page == ids[1] && destination == (done,None) && next == ids[0]
    ));
    assert!(matches!(
        drag(first, right, false),
        Some(BoardDrop::Card {
            destination: (None, None),
            before: None,
            ..
        })
    ));
    assert!(matches!(
        drag(right, left, false),
        Some(BoardDrop::Column { choice: None, before: Some(next) }) if next == done
    ));
    assert!(drag(second, first, true).is_none());
    assert!(drag(right, left, true).is_none());
}
