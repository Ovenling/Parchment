//! Spreadsheet gestures share the existing table. Ordinary clicks still go
//! to the inline editors. A range owns input only after a selection gesture.
use super::*;
use crate::{database::sheet::Sheet, dialog};
use egui::{CursorIcon, Event, Key, Pos2, Rect, Sense, StrokeKind, pos2, vec2};
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

pub(super) const SELECT_WIDTH: f32 = 30.0;
type Cache = egui::cache::FramePublisher<egui::Id, State>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Cell {
    row: Id,
    field: Field,
}

#[derive(Clone)]
struct Range {
    anchor: Cell,
    head: Cell,
    rows: Vec<Id>,
    fields: Vec<Field>,
}

fn between<T: PartialEq>(items: &[T], a: T, b: T) -> Option<&[T]> {
    let i = items.iter().position(|item| *item == a)?;
    let j = items.iter().position(|item| *item == b)?;
    Some(&items[i.min(j)..=i.max(j)])
}

impl Range {
    fn new(anchor: Cell, head: Cell, rows: &[Id], fields: &[Field]) -> Option<Self> {
        Some(Self {
            anchor,
            head,
            rows: between(rows, anchor.row, head.row)?.to_vec(),
            fields: between(fields, anchor.field, head.field)?.to_vec(),
        })
    }

    // Never let a live sort, search or change in column visibility silently
    // retarget a selected rectangle to unrelated records.
    fn current(&self, rows: &[Id], fields: &[Field]) -> bool {
        between(rows, self.anchor.row, self.head.row) == Some(&self.rows)
            && between(fields, self.anchor.field, self.head.field) == Some(&self.fields)
    }
}

#[derive(Default, Clone)]
enum Pick {
    #[default]
    None,
    Rows {
        ids: BTreeSet<Id>,
        anchor: Id,
    },
    Cells(Range),
}

#[derive(Default, Clone)]
struct State {
    pick: Pick,
    last: Option<Cell>,
    press: Option<Cell>,
    confirming: bool,
    append: bool,
    scroll_to_head: bool,
    error: Option<String>,
}

impl State {
    fn reconcile(&mut self, rows: &[Id], fields: &[Field]) {
        match &mut self.pick {
            Pick::Rows { ids, anchor } => {
                let before = ids.len();
                *ids = rows.iter().filter(|id| ids.contains(id)).copied().collect();
                if ids.len() != before {
                    self.confirming = false;
                }
                if ids.is_empty() {
                    self.pick = Pick::None;
                } else if !rows.contains(anchor) {
                    *anchor = *ids.first().unwrap();
                }
            }
            Pick::Cells(range) if !range.current(rows, fields) => self.pick = Pick::None,
            _ => {}
        }
    }

    fn toggle(&mut self, target: Option<Id>, rows: &[Id], shift: bool) {
        let Some(&first) = rows.first() else { return };
        let all = matches!(&self.pick, Pick::Rows { ids, .. } if ids.len() == rows.len());
        let Some(id) = target else {
            self.pick = if all {
                Pick::None
            } else {
                Pick::Rows {
                    ids: rows.iter().copied().collect(),
                    anchor: first,
                }
            };
            return;
        };
        if let Pick::Rows { ids, anchor } = &mut self.pick {
            if shift && let Some(range) = between(rows, *anchor, id) {
                ids.extend(range);
            } else {
                *anchor = id;
                if !ids.insert(id) {
                    ids.remove(&id);
                }
            }
            if ids.is_empty() {
                self.pick = Pick::None;
            }
        } else {
            self.pick = Pick::Rows {
                ids: BTreeSet::from([id]),
                anchor: id,
            };
        }
    }
}

enum Command {
    Copy,
    Cut,
    Clear,
    Fill,
    Paste(String),
    Edit(Field, Option<Value>),
    Duplicate,
    Trash,
}

pub(super) struct Grid {
    key: egui::Id,
    fields: Vec<Field>,
    state: State,
    command: Option<Command>,
    highlight: Vec<(Rect, Rect)>,
}

impl Grid {
    pub(super) fn new(
        ui: &mut Ui,
        rows: &[Id],
        fields: Vec<Field>,
        editing: Option<(Id, Field, bool)>,
    ) -> Self {
        let key = ui.make_persistent_id("grid");
        let mut state = ui
            .memory_mut(|m| m.caches.cache::<Cache>().get(&key).cloned())
            .unwrap_or_default();
        state.reconcile(rows, &fields);
        let mut grid = Self {
            key,
            state,
            fields,
            command: None,
            highlight: Vec::new(),
        };
        let target = ui.interact(
            Rect::from_min_size(ui.next_widget_position(), egui::Vec2::ZERO),
            key,
            Sense::focusable_noninteractive(),
        );
        if !target.has_focus() || ui.input(|i| i.pointer.any_pressed()) {
            grid.state.append = false;
        }
        if ui.is_enabled() && !grid.state.confirming && !egui::Popup::is_any_open(ui.ctx()) {
            if let Some((row, field, multiline)) = editing
                && rows.contains(&row)
                && let Some(text) = ui.input_mut(|input| {
                    let i = input.events.iter().position(|e| matches!(e, Event::Paste(s)
                        if s.contains('\t') || (!multiline && s.trim_end_matches(['\r', '\n']).contains(['\r', '\n']))))?;
                    let Event::Paste(text) = input.events.remove(i) else { unreachable!() };
                    Some(text)
                })
            {
                let point = Cell { row, field };
                grid.select(ui, point, point, rows);
                grid.command = Some(Command::Paste(text));
            } else if target.has_focus() && (grid.state.append || !matches!(grid.state.pick, Pick::None)) {
                grid.focus(ui);
                grid.keyboard(ui, rows);
            } else if ui.memory(|m| m.had_focus_last_frame(key) && m.focused().is_none())
                && ui.input(|i| i.key_pressed(Key::Escape))
            {
                // A focus lock only takes effect on the second focused frame.
                grid.cancel(ui);
            }
        }
        grid
    }

    fn focus(&self, ui: &Ui) {
        ui.memory_mut(|m| {
            // A redundant request resets egui's filter for the next key.
            if !m.has_focus(self.key) {
                m.request_focus(self.key);
            }
            m.set_focus_lock_filter(
                self.key,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }

    fn select(&mut self, ui: &Ui, anchor: Cell, head: Cell, rows: &[Id]) {
        if let Some(range) = Range::new(anchor, head, rows, &self.fields) {
            self.state.pick = Pick::Cells(range);
            self.state.error = None;
            self.focus(ui);
            ui.ctx().request_repaint();
        }
    }

    fn keyboard(&mut self, ui: &Ui, rows: &[Id]) {
        let mut events = Vec::new();
        ui.input_mut(|i| {
            i.events.retain(|e| {
                let take = match e {
                    Event::Paste(_) | Event::Copy | Event::Cut => true,
                    Event::Key {
                        key,
                        modifiers,
                        pressed: true,
                        ..
                    } => match key {
                        Key::A | Key::D => modifiers.command,
                        Key::Escape | Key::Delete | Key::Backspace => true,
                        Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowDown
                        | Key::ArrowUp
                        | Key::Tab
                        | Key::Enter => {
                            !modifiers.command && matches!(self.state.pick, Pick::Cells(_))
                        }
                        _ => false,
                    },
                    _ => false,
                };
                if take {
                    events.push(e.clone());
                }
                !take
            })
        });
        for event in events {
            let cells = matches!(self.state.pick, Pick::Cells(_));
            let action = match event {
                Event::Paste(text) if self.state.append || cells => Command::Paste(text),
                Event::Paste(_) => {
                    self.state.error = Some("Select a starting cell to paste values.".into());
                    return;
                }
                Event::Copy => Command::Copy,
                Event::Cut if cells => Command::Cut,
                Event::Key {
                    key: Key::Escape, ..
                } => {
                    self.cancel(ui);
                    return;
                }
                Event::Key { key: Key::A, .. } if !rows.is_empty() => {
                    if cells {
                        self.select(
                            ui,
                            Cell {
                                row: rows[0],
                                field: self.fields[0],
                            },
                            Cell {
                                row: *rows.last().unwrap(),
                                field: *self.fields.last().unwrap(),
                            },
                            rows,
                        );
                    } else {
                        self.state.pick = Pick::Rows {
                            ids: rows.iter().copied().collect(),
                            anchor: rows[0],
                        };
                    }
                    continue;
                }
                Event::Key {
                    key: Key::D,
                    repeat: false,
                    ..
                } => {
                    if cells {
                        Command::Fill
                    } else {
                        Command::Duplicate
                    }
                }
                Event::Key {
                    key: Key::Backspace | Key::Delete,
                    repeat: false,
                    ..
                } => {
                    if !cells {
                        self.state.confirming = true;
                        return;
                    }
                    Command::Clear
                }
                Event::Key { key, modifiers, .. } if cells => {
                    let Pick::Cells(range) = &self.state.pick else {
                        unreachable!()
                    };
                    let row = rows.iter().position(|&r| r == range.head.row).unwrap();
                    let col = self
                        .fields
                        .iter()
                        .position(|&f| f == range.head.field)
                        .unwrap();
                    let step = if modifiers.shift { -1 } else { 1 };
                    let (x, y) = match key {
                        Key::ArrowUp => (0, -1),
                        Key::ArrowDown => (0, 1),
                        Key::ArrowLeft => (-1, 0),
                        Key::ArrowRight => (1, 0),
                        Key::Enter => (0, step),
                        Key::Tab => (step, 0),
                        _ => continue,
                    };
                    let head = Cell {
                        row: rows[row.saturating_add_signed(y).min(rows.len() - 1)],
                        field: self.fields[col.saturating_add_signed(x).min(self.fields.len() - 1)],
                    };
                    let extend = modifiers.shift && !matches!(key, Key::Enter | Key::Tab);
                    let anchor = if extend { range.anchor } else { head };
                    self.select(ui, anchor, head, rows);
                    self.state.scroll_to_head = true;
                    ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    continue;
                }
                _ => continue,
            };
            self.command = Some(action);
            return;
        }
    }

    pub(super) fn row_selected(&self, id: Id) -> bool {
        matches!(&self.state.pick, Pick::Rows { ids, .. } if ids.contains(&id))
    }

    pub(super) fn selecting_cells(&self) -> bool {
        matches!(self.state.pick, Pick::Cells(_))
    }

    pub(super) fn selector(&mut self, ui: &mut Ui, mut rect: Rect, id: Option<Id>, rows: &[Id]) {
        rect.set_width(SELECT_WIDTH);
        let response = ui.interact(rect, self.key.with(("select-row", id)), Sense::click());
        let label = if id.is_some() {
            "Select record · Shift-click to select a range"
        } else {
            "Select all visible records"
        };
        let response = response.accessible_name(label).on_hover_text(label);
        // A focused editor can temporarily keep a filtered row on screen.
        // Check membership only for a selector the user is interacting with.
        let enabled = (response.hovered() || response.clicked())
            && !rows.is_empty()
            && id.is_none_or(|id| rows.contains(&id));
        if enabled && response.clicked() {
            self.state.toggle(id, rows, ui.input(|i| i.modifiers.shift));
            self.state.error = None;
            self.state.last = None;
            self.state.press = None;
            self.focus(ui);
            ui.ctx().request_repaint();
        }
        let (checked, some) = match &self.state.pick {
            Pick::Rows { ids, .. } => (
                id.map_or(ids.len() == rows.len(), |id| ids.contains(&id)),
                id.is_none() && ids.len() != rows.len(),
            ),
            _ => (false, false),
        };
        let hover = enabled && response.hovered();
        if hover {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let box_rect = Rect::from_center_size(rect.center(), egui::Vec2::splat(15.0));
        let fill = if checked || some {
            theme::palette().checkbox
        } else {
            theme::palette().paper
        };
        let edge = if hover || response.has_focus() {
            theme::palette().accent
        } else if checked || some {
            theme::palette().checkbox
        } else if id.is_none() {
            theme::palette().control_outline
        } else {
            theme::palette().line
        };
        ui.painter().rect(
            box_rect,
            4,
            fill,
            Stroke::new(1.0, edge),
            StrokeKind::Inside,
        );
        if checked || some {
            theme::icon(ui, if some { Icon::Minus } else { Icon::Check }, 13.0)
                .tint(theme::palette().on_checkbox)
                .paint_at(ui, box_rect.shrink(1.0));
        }
    }

    /// Resolve a pointer against the same geometry as the virtualized cells.
    /// This also reaches cells beyond the initial viewport during a drag.
    pub(super) fn body(
        &mut self,
        ui: &mut Ui,
        origin: Pos2,
        rows: &[Id],
        widths: impl Iterator<Item = f32>,
        groups: Option<&grouping::Groups>,
        heights: &wrapping::Rows,
    ) {
        if rows.is_empty() {
            return;
        }
        let mut edges = vec![origin.x];
        for width in widths {
            edges.push(edges.last().unwrap() + width);
        }
        let lines = groups.map_or(rows.len(), |g| g.lines.len());
        let body = Rect::from_min_max(
            origin,
            pos2(*edges.last().unwrap(), origin.y + heights.top(lines)),
        );
        let clip = body.intersect(ui.clip_rect());
        let (press, down, shift, pointer) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.modifiers.shift,
                i.pointer.interact_pos(),
            )
        });
        let over = ui.is_enabled() && ui.rect_contains_pointer(body);
        if self.selecting_cells() {
            ui.interact(body, self.key.with("cells"), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::Crosshair);
        }
        if press {
            self.state.press = None;
        }
        if let Some(pos) = pointer
            && clip.is_positive()
            && ui.is_enabled()
            && !self.state.confirming
        {
            let target = clip.clamp(pos);
            let line = heights.at(target.y - origin.y);
            let row = groups.map_or(Some(line), |g| g.lines[line]);
            let col = edges[1..]
                .partition_point(|&x| x <= target.x)
                .min(self.fields.len() - 1);
            let cell = Cell {
                row: rows[row.unwrap_or(0)],
                field: self.fields[col],
            };
            // Wait for a completed tap before clearing a row selection.
            // A swipe may be taking the user to the next row to select.
            let pan = theme::touch(ui.ctx()) && !shift && !self.selecting_cells();
            let pick = if pan {
                ui.input(|i| i.pointer.primary_clicked())
            } else {
                press
            };
            if pick && over && row.is_some() {
                let anchor = match &self.state.pick {
                    Pick::Cells(range) if shift => range.anchor,
                    _ if shift => self
                        .state
                        .last
                        .filter(|c| rows.contains(&c.row) && self.fields.contains(&c.field))
                        .unwrap_or(cell),
                    _ => cell,
                };
                // On a phone a normal swipe must never select or edit
                // records. Select cells explicitly to arm range drags.
                self.state.press = (!pan).then_some(anchor);
                self.state.last = Some(cell);
                if shift || self.selecting_cells() {
                    self.select(ui, anchor, cell, rows);
                } else {
                    self.state.pick = Pick::None;
                    self.state.error = None;
                }
            }
            if let Some(start) = self.state.press
                && row.is_some()
                && (down || ui.input(|i| i.pointer.primary_released()))
                && (cell != start || self.selecting_cells())
            {
                self.select(ui, start, cell, rows);
                if down {
                    let speed = ui.input(|i| i.stable_dt.min(0.05)) * 460.0;
                    let pan = |v: f32, min: f32, max: f32| {
                        if v < min + 12.0 {
                            speed
                        } else if v > max - 12.0 {
                            -speed
                        } else {
                            0.0
                        }
                    };
                    ui.scroll_with_delta(vec2(
                        pan(pos.x, clip.left(), clip.right()),
                        pan(pos.y, clip.top(), clip.bottom()),
                    ));
                }
            }
        }
        if !down {
            self.state.press = None;
        }
        if let Pick::Cells(range) = &self.state.pick {
            let rect = |cell: Cell| {
                let i = rows.iter().position(|&r| r == cell.row)?;
                let i = groups.map_or(i, |g| g.offsets[i]);
                let col = self.fields.iter().position(|&f| f == cell.field)?;
                Some(Rect::from_min_size(
                    pos2(edges[col], origin.y + heights.top(i)),
                    vec2(edges[col + 1] - edges[col], heights.height(i)),
                ))
            };
            if let (Some(a), Some(b)) = (rect(range.anchor), rect(range.head)) {
                let mut span = a.union(b);
                if let Some(g) = groups {
                    // No header is a data cell, even when a range spans groups.
                    for line in g.header_lines() {
                        let top = origin.y + heights.top(line);
                        if top >= span.top() && top < span.bottom() {
                            let mut part = span;
                            part.max.y = top;
                            if part.is_positive() {
                                self.highlight.push((part, b));
                            }
                            span.min.y = top + heights.height(line);
                        }
                    }
                }
                self.highlight.push((span, b));
                if std::mem::take(&mut self.state.scroll_to_head) {
                    ui.scroll_to_rect(b, None);
                }
            }
        }
    }

    pub(super) fn paint_range(&self, ui: &Ui) {
        for &(rect, head) in &self.highlight {
            ui.painter().rect(
                rect,
                3,
                theme::palette().primary.linear_multiply(0.19),
                Stroke::new(1.5, theme::palette().accent),
                StrokeKind::Inside,
            );
            if rect != head && rect.contains(head.center()) {
                ui.painter().rect_stroke(
                    head,
                    2,
                    Stroke::new(1.0, theme::palette().accent),
                    StrokeKind::Inside,
                );
            }
        }
    }

    fn cancel(&mut self, ui: &Ui) {
        self.state = State::default();
        ui.memory_mut(|m| m.surrender_focus(self.key));
        ui.ctx().request_repaint();
    }

    fn request_paste(&mut self, ui: &Ui, append: bool) {
        self.state.append = append;
        self.focus(ui);
        #[cfg(target_os = "android")]
        let _ = crate::android::call("paste", "");
        #[cfg(not(target_os = "android"))]
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }

    pub(super) fn finish(
        mut self,
        ui: &mut Ui,
        w: &mut Workspace,
        db: Id,
        view: &View,
        rows: &[Id],
        targets: &RelationTargets,
    ) -> bool {
        let (ids, fields) = match &self.state.pick {
            Pick::None => (vec![], vec![]),
            Pick::Rows { ids, .. } => (
                rows.iter().filter(|r| ids.contains(r)).copied().collect(),
                self.fields.clone(),
            ),
            Pick::Cells(range) => (range.rows.clone(), range.fields.clone()),
        };
        let sheet = Sheet {
            db,
            view,
            rows: &ids,
            fields: &fields,
        };
        let mut create = false;
        if ids.is_empty() {
            create = tools::footer(ui, rows.len(), |ui| {
                let wide = ui.available_width() > 360.0;
                ui.spacing_mut().item_spacing.x = 3.0;
                if !rows.is_empty()
                    && button(
                        ui,
                        Icon::Glyph("square-dashed-mouse-pointer"),
                        "Select cells",
                        if theme::touch(ui.ctx()) {
                            "Select cells · Drag across values"
                        } else {
                            "Select cells · Drag across values or Shift-click"
                        },
                        wide,
                    )
                    .clicked()
                {
                    let first = Cell {
                        row: rows[0],
                        field: self.fields[0],
                    };
                    self.select(ui, first, first, rows);
                    self.state.scroll_to_head = true;
                }
                if button(
                    ui,
                    Icon::Glyph("clipboard-plus"),
                    "Paste records",
                    "Paste clipboard rows as new records in visible column order",
                    wide,
                )
                .clicked()
                {
                    self.request_paste(ui, true);
                }
            });
        } else {
            self.actions(ui, &sheet, w, targets);
            if self.state.confirming
                && confirm_trash(ui, self.key, ids.len(), &mut self.state.confirming)
            {
                self.command = Some(Command::Trash);
            }
        }
        if let Some(command) = self.command.take() {
            self.state.append = false;
            self.state.error = None;
            if let Err(err) = self.apply(ui, command, &sheet, w, rows) {
                self.state.error = Some(format!("{err:#}"));
            }
            if !matches!(self.state.pick, Pick::None) {
                self.focus(ui);
            }
            ui.ctx().request_repaint();
        }
        if let Some(error) = &self.state.error {
            let dismissed = ui
                .horizontal_wrapped(|ui| {
                    let close = dialog::icon_button(ui, Icon::X, "Dismiss", true).clicked();
                    ui.colored_label(theme::palette().danger, error);
                    close
                })
                .inner;
            if dismissed {
                self.state.error = None;
            }
        }
        ui.memory_mut(|m| m.caches.cache::<Cache>().set(self.key, self.state));
        create
    }

    fn apply(
        &mut self,
        ui: &Ui,
        command: Command,
        sheet: &Sheet<'_>,
        w: &mut Workspace,
        shown: &[Id],
    ) -> anyhow::Result<()> {
        match command {
            Command::Copy | Command::Cut => {
                let text = sheet.copy(w)?;
                if matches!(command, Command::Cut) {
                    sheet.clear(w)?;
                }
                ui.ctx().copy_text(text);
            }
            Command::Edit(field, value) => sheet.set(w, field, value)?,
            Command::Clear => sheet.clear(w)?,
            Command::Fill => sheet.fill_down(w)?,
            Command::Paste(text) => {
                let (rows, fields) = sheet.paste(w, &text, shown)?;
                self.state.scroll_to_head = true;
                let anchor = Cell {
                    row: rows[0],
                    field: fields[0],
                };
                let head = Cell {
                    row: *rows.last().unwrap(),
                    field: *fields.last().unwrap(),
                };
                self.state.pick = Pick::Cells(Range {
                    anchor,
                    head,
                    rows,
                    fields,
                });
            }
            Command::Duplicate => {
                let copies = w.duplicate_records(sheet.db, sheet.rows)?;
                self.state.pick = Pick::Rows {
                    anchor: copies[0],
                    ids: copies.into_iter().collect(),
                };
            }
            Command::Trash => {
                w.trash_records(sheet.db, sheet.rows)?;
                self.cancel(ui);
            }
        }
        Ok(())
    }

    fn actions(
        &mut self,
        ui: &mut Ui,
        sheet: &Sheet<'_>,
        w: &Workspace,
        targets: &RelationTargets,
    ) {
        let cells = self.selecting_cells();
        let db = &w.collections[&sheet.db];
        let writable = sheet.fields.iter().any(|f| match f {
            Field::Title => true,
            Field::Property(id) => db.property(*id).is_some_and(|p| !p.kind.is_read_only()),
        });
        let width = ui.available_width();
        let wide = width > 620.0;
        let compact = width < 340.0 || theme::touch(ui.ctx()) && width < 480.;
        let count = if cells {
            sheet.rows.len() * sheet.fields.len()
        } else {
            sheet.rows.len()
        };
        let unit = if cells { "cell" } else { "record" };
        let label = format!(
            "{count} {unit}{} selected",
            if count == 1 { "" } else { "s" }
        );
        ui.horizontal(|ui| {
            ui.set_min_height(32.0);
            ui.spacing_mut().item_spacing.x = 3.0;
            let title = if width < 400.0 {
                count.to_string()
            } else {
                label.clone()
            };
            ui.add(
                Label::new(
                    RichText::new(title)
                        .color(theme::palette().accent)
                        .font(bold(13.5)),
                )
                .selectable(false),
            )
            .on_hover_text(if cells {
                format!("{label} · Shift and arrows extend the range")
            } else {
                label
            });
            ui.add_space(4.0);
            let edit = button(
                ui,
                Icon::Pencil,
                "Edit",
                "Edit a property for the selected records",
                wide,
            );
            let suggested =
                (cells && sheet.fields.len() == 1 && writable).then_some(sheet.fields[0]);
            if let Some((field, value)) =
                bulk_edit::show(ui, &edit, db, &w.pages, targets, sheet.rows, suggested)
            {
                self.command = Some(Command::Edit(field, value));
            }
            if button(ui, Icon::Copy, "Copy", "Copy selection · Ctrl+C", wide).clicked() {
                self.command = Some(Command::Copy);
            }
            let mut action_buttons = |ui: &mut Ui| {
                let action = |ui: &mut Ui, icon, text, hint, enabled: bool| {
                    let response = if compact {
                        menu::enabled_action(ui, enabled, icon, text)
                    } else {
                        ui.add_enabled_ui(enabled, |ui| button(ui, icon, text, hint, wide))
                            .inner
                    };
                    if compact && response.clicked() {
                        ui.close();
                    }
                    response.clicked()
                };
                if cells {
                    if action(
                        ui,
                        Icon::Glyph("clipboard-paste"),
                        "Paste",
                        "Paste into selection · Ctrl+V",
                        writable,
                    ) {
                        self.request_paste(ui, false);
                    }
                    if action(
                        ui,
                        Icon::Glyph("arrow-down-to-line"),
                        "Fill down",
                        "Copy the top row down · Ctrl+D",
                        sheet.rows.len() > 1 && writable,
                    ) {
                        self.command = Some(Command::Fill);
                    }
                    if action(
                        ui,
                        Icon::Eraser,
                        "Clear",
                        "Clear editable cells · Delete",
                        writable,
                    ) {
                        self.command = Some(Command::Clear);
                    }
                } else {
                    if action(
                        ui,
                        Icon::CopyPlus,
                        "Duplicate",
                        "Duplicate selected records · Ctrl+D",
                        true,
                    ) {
                        self.command = Some(Command::Duplicate);
                    }
                    if action(
                        ui,
                        Icon::Trash2,
                        "Trash",
                        "Move selected records to Trash · Delete",
                        true,
                    ) {
                        self.state.confirming = true;
                    }
                }
            };
            if compact {
                menu::trigger(quiet_icon(ui, Icon::Ellipsis))
                    .ui(ui, |ui| {
                        menu::prepare(ui);
                        action_buttons(ui);
                    })
                    .0
                    .on_hover_text("More actions");
            } else {
                action_buttons(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if dialog::touch_icon_button(ui, Icon::X, "End selection · Esc", true).clicked() {
                    self.cancel(ui);
                }
            });
        });
    }
}

fn button(ui: &mut Ui, glyph: Icon, label: &str, hint: &str, wide: bool) -> egui::Response {
    let tint = if matches!(glyph, Icon::Trash2) {
        theme::palette().danger
    } else {
        theme::palette().nav_text
    };
    let icon = theme::icon(ui, glyph, 15.0).tint(tint);
    let button = if wide {
        Button::new((icon, RichText::new(label).size(13.5).color(tint))).gap(5.0)
    } else {
        let size = if theme::touch(ui.ctx()) {
            TOUCH_TARGET
        } else {
            28.
        };
        Button::image(icon).min_size(vec2(size, size))
    };
    ui.add(button.frame_when_inactive(false))
        .accessible_name(label)
        .on_hover_text(hint)
}

fn confirm_trash(ui: &Ui, key: egui::Id, count: usize, open: &mut bool) -> bool {
    let mut apply = false;
    let modal = egui::Modal::new(key.with("trash"))
        .frame(dialog::frame())
        .backdrop_color(Color32::from_black_alpha(144))
        .show(ui.ctx(), |ui| {
            ui.set_width(dialog::available(ui.ctx()).x.clamp(160.0, 414.0));
            dialog::form_style(ui);
            let title = format!("Move {} to Trash?", tools::count_label(count));
            dialog::heading(
                ui,
                &title,
                theme::icon(ui, Icon::Trash2, 17.0).tint(theme::palette().danger),
                open,
            );
            ui.label(
                "These records will disappear from every view. You can restore them from Trash.",
            );
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                apply = dialog::danger(ui, "Move to Trash").clicked();
                if ui.button("Cancel").clicked() {
                    *open = false;
                }
            });
        });
    if modal.should_close() || apply {
        *open = false;
    }
    apply
}
