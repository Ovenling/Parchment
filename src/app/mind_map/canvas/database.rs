//! A compact, read-only window into an existing view. The canvas owns dragging
//! and zooming. Title and record clicks navigate to the original editors.
use super::{Action, Icon, Id, Workspace, text::TextScale, theme};
use crate::{
    database::{Collection, Layout, Property, Value, View, computed::ComputedValues},
    database_ui::{self, DatabaseUi},
    page_icons,
};
use eframe::egui::{
    self, Color32, CursorIcon, FontId, Rect, Sense, Ui, Vec2, pos2, text::LayoutJob, vec2,
};

const ROW: f32 = 23.;
const HEADER: f32 = 26.;
const LABELS: f32 = 21.;

pub(in crate::app::mind_map) struct Database<'a> {
    workspace: &'a Workspace,
    db: &'a Collection,
    view: &'a View,
}

impl<'a> Database<'a> {
    pub(in crate::app::mind_map) fn resolve(workspace: &'a Workspace, view: Id) -> Option<Self> {
        let (db, view) = workspace
            .collections
            .values()
            .find_map(|db| db.views.iter().find(|v| v.id == view).map(|v| (db, v)))?;
        (!workspace.is_hidden(db.id)).then_some(Self {
            workspace,
            db,
            view,
        })
    }

    pub(super) fn name(&self) -> &str {
        self.workspace.item_name(self.db.id)
    }

    pub(super) fn width(&self) -> f32 {
        match self.view.layout {
            Layout::Board | Layout::Gallery => 416.,
            Layout::Form => 280.,
            _ => (220. + self.view.columns.len() as f32 * 60.).min(428.),
        }
    }

    pub(in crate::app::mind_map) fn height(&self) -> f32 {
        match self.view.layout {
            Layout::Board | Layout::Gallery | Layout::Chart => 198.,
            Layout::Form => 116.,
            _ => HEADER + LABELS + ROW * self.db.records.len().clamp(1, 6) as f32,
        }
    }

    pub(in crate::app::mind_map) fn paint(
        &self,
        ui: &mut Ui,
        id: egui::Id,
        rect: Rect,
        zoom: f32,
        databases: &mut DatabaseUi,
    ) -> Option<Action> {
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt((id, self.view.id))
                .max_rect(rect),
        );
        ui.shrink_clip_rect(rect);
        let pane = Pane { ui: &ui, zoom };
        let open = Action::OpenView(self.db.id, self.view.id);
        let header = rect.with_max_y((rect.top() + HEADER * zoom).min(rect.bottom()));
        let response = ui
            .interact(header, ui.make_persistent_id("view"), Sense::click())
            .accessible_name(format!("Open {} · {}", self.name(), self.view.name))
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Open database view");
        let colors = theme::palette();
        let color = if response.hovered() {
            colors.accent
        } else {
            colors.ink
        };
        pane.icon(
            header.left_center() + vec2(8. * zoom, 0.),
            database_ui::view_icon(self.view.layout),
            colors.accent,
        );
        let label = if header.width() >= 212. * zoom {
            format!("{}  ·  {}", self.name(), self.view.name)
        } else {
            self.name().to_owned()
        };
        pane.label(header.shrink2(vec2(21. * zoom, 0.)), &label, color, true);
        pane.icon(
            header.right_center() - vec2(8. * zoom, 0.),
            Icon::ExternalLink,
            color,
        );
        let body = rect.with_min_y(header.bottom());
        if body.height() < 18. * zoom {
            return response.clicked().then_some(open);
        }
        pane.line(body);
        let selected = if self.view.layout == Layout::Form {
            // A form is for submission. Do not expose the responses.
            let labels = std::iter::once(database_ui::title_label(self.view))
                .chain(
                    database_ui::visible_properties(self.db, self.view)
                        .iter()
                        .map(|p| p.name.as_str()),
                )
                .take(4)
                .collect::<Vec<_>>()
                .join("  ·  ");
            pane.label(body.shrink(4. * zoom), &labels, colors.muted, false);
            None
        } else {
            databases.with_view_rows(
                self.workspace,
                self.db.id,
                self.view,
                |ids, computed, hidden| {
                    let pane = Pane { ui: &ui, zoom };
                    if ids.is_empty() {
                        pane.label(body, "No matching records", colors.muted, false);
                        return None;
                    }
                    match self.view.layout {
                        Layout::Board if self.view.group_by.is_some() => {
                            self.board(&pane, body, ids)
                        }
                        Layout::Gallery => self.gallery(&pane, body, ids),
                        Layout::Chart if body.width() > 180. && body.height() > 96. => {
                            let mut chart =
                                ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt("plot"));
                            chart.shrink_clip_rect(body);
                            database_ui::preview_chart(
                                &mut chart,
                                self.view,
                                self.db,
                                &self.workspace.pages,
                                ids,
                                computed,
                                body.height(),
                            )
                        }
                        _ => self.table(&pane, body, ids, computed, hidden),
                    }
                },
            )
        };
        selected
            .map(Action::Open)
            .or_else(|| response.clicked().then_some(open))
    }

    fn table(
        &self,
        pane: &Pane<'_>,
        rect: Rect,
        ids: &[Id],
        computed: &mut ComputedValues,
        hidden: &std::collections::BTreeSet<Id>,
    ) -> Option<Id> {
        let z = pane.zoom;
        let colors = theme::palette();
        let w = rect.width() / z;
        let mut props = database_ui::visible_properties(self.db, self.view);
        if matches!(
            self.view.layout,
            Layout::Calendar | Layout::Timeline | Layout::Heatmap
        ) && let Some(date) = self
            .view
            .calendar_by
            .or(self.view.visual.axis_date)
            .and_then(|id| self.db.property(id))
            && !date.archived
        {
            props.retain(|p| p.id != date.id);
            props.insert(0, date);
        }
        // Drop trailing properties before squeezing the name out. Growing
        // the card exposes more of the saved view, in its original order.
        let mut widths = Vec::new();
        let mut title = w;
        for p in &props {
            let width = if p.kind.is_numeric() { 62. } else { 102. };
            if title - width < 104. {
                break;
            }
            title -= width;
            widths.push(width);
        }
        let n = widths.len();
        props.truncate(n);
        if n > 0 && title > 172. {
            let extra = (title - 172.) / n as f32;
            for width in &mut widths {
                *width += extra;
            }
            title = 172.;
        }
        let name_rect = |r: Rect| r.with_max_x(r.left() + title * z);
        let cells = |r: Rect| {
            let mut x = r.left() + title * z;
            widths.iter().map(move |width| {
                let cell = r.with_min_x(x).with_max_x(x + width * z);
                x = cell.right();
                cell.shrink2(vec2(4. * z, 0.))
            })
        };
        let mut top = rect.top();
        let list = matches!(self.view.layout, Layout::List);
        if !list && rect.height() >= (LABELS + ROW - 0.1) * z {
            let labels = rect.with_max_y(top + LABELS * z);
            pane.label(
                name_rect(labels),
                database_ui::title_label(self.view),
                colors.muted,
                false,
            );
            for (cell, p) in cells(labels).zip(&props) {
                pane.label(cell, &p.name, colors.muted, false);
            }
            top = labels.bottom();
        }
        let remaining = rect.with_min_y(top);
        let slots = ((remaining.height() / z + 0.1) / ROW).floor().max(1.) as usize;
        let count = if ids.len() > slots && slots >= 2 {
            slots - 1
        } else {
            slots
        };
        let offset = if ids.len() > count && slots >= 2 {
            pane.pager(
                remaining.with_min_y(top + count as f32 * ROW * z),
                count,
                ids.len(),
            )
        } else {
            0
        };
        let visible = ids.iter().skip(offset).take(count).copied();
        computed.populate(self.workspace, self.db, hidden, visible.clone(), |p| {
            props.iter().any(|shown| shown.id == p.id)
        });
        let mut open = None;
        for id in visible {
            let r = rect
                .with_min_y(top)
                .with_max_y((top + ROW * z).min(rect.bottom()));
            if !list {
                pane.line(r);
            }
            let name = name_rect(r);
            if self.record(pane, id, r, name) {
                open = Some(id);
            }
            for (cell, p) in cells(r).zip(&props) {
                self.value(pane, cell, id, p, computed);
            }
            top = r.bottom();
        }
        open
    }

    fn value(&self, pane: &Pane<'_>, cell: Rect, id: Id, p: &Property, computed: &ComputedValues) {
        let v = computed.value(&self.db.records[&id], id, p.id);
        let colors = theme::palette();
        let text = if computed.error(id, p.id).is_some() {
            "Error".into()
        } else if let Some(Value::Relation(related)) = v {
            related
                .iter()
                .filter(|&&r| !self.workspace.is_hidden(r))
                .map(|&r| self.workspace.item_name(r))
                .take(4)
                .collect::<Vec<_>>()
                .join(", ")
        } else if let Some(value) = v {
            database_ui::display_value(p, value, &self.workspace.pages)
        } else {
            "—".into()
        };
        if let Some(Value::Select(choice)) = v {
            let (fg, bg) = database_ui::choice_colors(p.options.iter().find(|o| o.id == *choice));
            let chip = cell.shrink2(vec2(0., 3. * pane.zoom));
            pane.ui.painter().rect_filled(chip, 4., bg);
            pane.ui.painter().circle_filled(
                cell.left_center() + vec2(7. * pane.zoom, 0.),
                3. * pane.zoom,
                fg,
            );
            pane.label(
                cell.with_min_x(cell.left() + 14. * pane.zoom),
                &text,
                colors.ink,
                false,
            );
        } else {
            pane.label(cell, &text, colors.nav_text, false);
        }
    }

    fn record(&self, pane: &Pane<'_>, id: Id, hit: Rect, mut name: Rect) -> bool {
        let page = &self.workspace.pages[&id];
        let response = pane
            .ui
            .interact(hit, pane.ui.make_persistent_id(("row", id)), Sense::click())
            .accessible_name(format!("Open {}", page.display_title()))
            .on_hover_cursor(CursorIcon::PointingHand);
        if response.hovered() {
            pane.ui
                .painter()
                .rect_filled(hit, 4., theme::palette().accent.gamma_multiply(0.13));
        }
        let z = pane.zoom;
        if !self.view.hide_page_icons && name.width() > 85. * z {
            page_icons::image(
                pane.ui,
                page.icon.as_deref(),
                Icon::FileText,
                13. * z,
                theme::palette().muted,
            )
            .paint_at(
                pane.ui,
                Rect::from_center_size(name.left_center() + vec2(8. * z, 0.), Vec2::splat(13. * z)),
            );
            name.min.x += 19. * z;
        }
        pane.label(name, page.display_title(), theme::palette().ink, false);
        response.clicked()
    }

    fn board(&self, pane: &Pane<'_>, rect: Rect, ids: &[Id]) -> Option<Id> {
        let group = self.view.group_by.and_then(|id| self.db.property(id))?;
        let mut lanes = std::collections::BTreeMap::<_, Vec<Id>>::new();
        for &id in ids {
            lanes
                .entry(self.view.board_slot(&self.db.records[&id]).0)
                .or_default()
                .push(id);
        }
        let order = self
            .view
            .board_groups(&group.options)
            .into_iter()
            .filter(|g| lanes.contains_key(g))
            .collect::<Vec<_>>();
        let z = pane.zoom;
        let columns = ((rect.width() / z / 110.).floor() as usize)
            .min(order.len())
            .max(1);
        let mut area = rect;
        let offset = if columns < order.len() && area.height() > 66. * z {
            area.max.y -= ROW * z;
            pane.pager(rect.with_min_y(area.bottom()), columns, order.len())
        } else {
            0
        };
        let mut open = None;
        for (i, key) in order.iter().skip(offset).take(columns).enumerate() {
            let pages = &lanes[key];
            let choice = key.and_then(|id| group.options.iter().find(|o| o.id == id));
            let (fg, bg) = database_ui::choice_colors(choice);
            let width = area.width() / columns as f32;
            let lane = Rect::from_min_size(
                area.min + vec2(i as f32 * width, 0.),
                vec2(width, area.height()),
            )
            .shrink(2. * z);
            pane.ui.painter().rect_filled(lane, 5., bg);
            let header = lane.with_max_y((lane.top() + ROW * z).min(lane.bottom()));
            pane.ui
                .painter()
                .circle_filled(header.left_center() + vec2(8. * z, 0.), 3. * z, fg);
            pane.label(
                header.with_min_x(header.left() + 15. * z),
                &format!(
                    "{} · {}",
                    choice.map_or("No value", |o| &o.name),
                    pages.len()
                ),
                theme::palette().ink,
                true,
            );
            let mut top = header.bottom();
            for &id in pages {
                if top + ROW * z > lane.bottom() {
                    break;
                }
                let card = lane
                    .with_min_y(top)
                    .with_max_y(top + ROW * z)
                    .shrink2(vec2(4. * z, 1.5 * z));
                pane.ui
                    .painter()
                    .rect_filled(card, 4., theme::palette().surface);
                if self.record(pane, id, card, card.shrink2(vec2(4. * z, 0.))) {
                    open = Some(id);
                }
                top += ROW * z;
            }
        }
        open
    }

    fn gallery(&self, pane: &Pane<'_>, rect: Rect, ids: &[Id]) -> Option<Id> {
        let z = pane.zoom;
        let cols = ((rect.width() / z / 119.).floor() as usize).max(1);
        let rows = ((rect.height() / z / 72.).floor() as usize).max(1);
        let count = cols * rows;
        let mut area = rect;
        let start = if ids.len() > count && rect.height() > 75. * z {
            area.max.y -= ROW * z;
            pane.pager(rect.with_min_y(area.bottom()), count, ids.len())
        } else {
            0
        };
        let size = area.size() / vec2(cols as f32, rows as f32);
        let mut open = None;
        for (i, &id) in ids.iter().skip(start).take(count).enumerate() {
            let cell = Rect::from_min_size(
                area.min + vec2((i % cols) as f32, (i / cols) as f32) * size,
                size,
            )
            .shrink(2. * z);
            pane.ui
                .painter()
                .rect_filled(cell, 5., theme::palette().control);
            let name = cell.with_min_y((cell.bottom() - ROW * z).max(cell.top()));
            if let Some(cover) = &self.workspace.pages[&id].cover
                && cell.height() > 42. * z
            {
                database_ui::preview_cover(
                    pane.ui,
                    &self.workspace.pages[&id],
                    cover,
                    cell.with_max_y(name.top()),
                );
            }
            if self.record(pane, id, cell, name.shrink2(vec2(4. * z, 0.))) {
                open = Some(id);
            }
        }
        open
    }
}

struct Pane<'a> {
    ui: &'a Ui,
    zoom: f32,
}
impl Pane<'_> {
    fn line(&self, r: Rect) {
        self.ui
            .painter()
            .hline(r.x_range(), r.top(), (1., theme::palette().line));
    }

    fn icon(&self, at: egui::Pos2, icon: Icon, color: Color32) {
        let size = 14. * self.zoom;
        theme::icon(self.ui, icon, size)
            .tint(color)
            .paint_at(self.ui, Rect::from_center_size(at, Vec2::splat(size)));
    }

    fn label(&self, rect: Rect, text: &str, color: Color32, strong: bool) {
        if rect.width() < 1. {
            return;
        }
        let size = if strong { 13. } else { 12. };
        let font = if strong {
            theme::bold(size)
        } else {
            FontId::proportional(size)
        };
        let mut job =
            LayoutJob::simple(text.chars().take(180).collect(), font, color, rect.width());
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let p = self.ui.painter();
        let scale = TextScale::new(p, self.zoom);
        scale.draw(
            p,
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            scale.layout(p, job),
            color,
        );
    }

    fn pager(&self, r: Rect, count: usize, total: usize) -> usize {
        let width = (128. * self.zoom).min(r.width());
        let r = Rect::from_center_size(r.center(), vec2(width, r.height()));
        let key = self.ui.make_persistent_id("offset");
        let mut offset = self
            .ui
            .data(|d| d.get_temp::<usize>(key))
            .unwrap_or_default();
        offset = (offset.min(total - 1) / count) * count;
        let width = 24. * self.zoom;
        let step = |dir: bool, enabled: bool| {
            let x = if dir { r.right() - width } else { r.left() };
            let rect = Rect::from_min_size(pos2(x, r.top()), vec2(width, r.height()));
            let resp = self
                .ui
                .interact(rect, key.with(dir), Sense::click())
                .accessible_name(if dir {
                    "Next results"
                } else {
                    "Previous results"
                });
            let colors = theme::palette();
            self.icon(
                rect.center(),
                if dir {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronLeft
                },
                if enabled { colors.accent } else { colors.line },
            );
            enabled && resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
        };
        if step(false, offset > 0) {
            offset = offset.saturating_sub(count);
        }
        if step(true, offset + count < total) {
            offset += count;
        }
        self.ui.data_mut(|d| d.insert_temp(key, offset));
        let range = format!("{}–{} of {total}", offset + 1, (offset + count).min(total));
        let p = self.ui.painter();
        let scale = TextScale::new(p, self.zoom);
        let color = theme::palette().muted;
        let job = LayoutJob::simple(range, FontId::proportional(12.), color, f32::INFINITY);
        scale.draw(
            p,
            r.center(),
            egui::Align2::CENTER_CENTER,
            scale.layout(p, job),
            color,
        );
        offset
    }
}
