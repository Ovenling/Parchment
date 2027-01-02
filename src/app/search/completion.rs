//! The editor always owns plain query text. A completion replaces just the
//! operator under the caret, including when there are terms on both sides.
use super::{
    choices::{Items, Locations},
    query::Operator,
    *,
};
use egui::{
    text::{CCursor, CCursorRange},
    text_edit::{TextEditOutput, TextEditState},
};
use std::ops::Range;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Completion {
    menu: Option<Menu>,
    pub(super) locations: Locations,
}

struct Menu {
    op: Operator,
    items: Items,
    selected: usize,
    replacing: bool,
}

#[derive(Default)]
pub(super) struct Input {
    pub changed: bool,
    pub step: isize,
    pub enter: Option<bool>,
    tab: bool,
    escape: bool,
}

fn cursor(raw: &str, byte: usize) -> CCursor {
    CCursor::new(raw[..byte].chars().count())
}

fn byte_index(raw: &str, cursor: CCursor) -> usize {
    raw.char_indices()
        .nth(cursor.index.0)
        .map_or(raw.len(), |(i, _)| i)
}

fn select(ctx: &egui::Context, id: egui::Id, raw: &str, range: Range<usize>) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(
        cursor(raw, range.start),
        cursor(raw, range.end),
    )));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
}

// A menu edit is a single undo step, with byte offsets converted to character
// positions only after the new query has been assembled.
fn replace(
    ctx: &egui::Context,
    id: egui::Id,
    raw: &mut String,
    range: Range<usize>,
    mut value: String,
    inside: Option<Range<usize>>,
    needs_term: bool,
) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let mut undo = state.undoer();
    if let Some(prior) = state.cursor.char_range() {
        undo.add_undo(&(prior, raw.clone()));
    }
    let advance = match raw[range.end..].chars().next() {
        Some(')') if !needs_term => 0,
        Some(c) if c.is_whitespace() => c.len_utf8(),
        _ => {
            value.push(' ');
            0
        }
    };
    let end = range.start + value.len() + advance;
    let next = inside.unwrap_or(end..end);
    raw.replace_range(range, &value);
    let caret = CCursorRange::two(cursor(raw, next.start), cursor(raw, next.end));
    undo.add_undo(&(caret, raw.clone()));
    state.set_undoer(undo);
    state.cursor.set_char_range(Some(caret));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
}

fn commit(ctx: &egui::Context, id: egui::Id, raw: &mut String, op: &Operator, value: &str) {
    replace(
        ctx,
        id,
        raw,
        op.colon..op.range.end,
        value.to_owned(),
        None,
        false,
    );
}

fn pattern(selected: &str, suffix: &str) -> String {
    let mut out = String::from("/");
    let mut escaped = false;
    for c in selected.chars() {
        if c == '/' && !escaped {
            out.push('\\');
        }
        out.push(c);
        escaped = !escaped && c == '\\';
    }
    if escaped {
        out.push('\\');
    }
    out.push_str(suffix);
    out
}

/// Use the field's selection even while a toolbar popup owns keyboard focus.
pub(super) fn insert(ctx: &egui::Context, raw: &mut String, token: &str) {
    let id = entry();
    let mut range = TextEditState::load(ctx, id)
        .and_then(|s| s.cursor.char_range())
        .map(|r| {
            let a = byte_index(raw, r.primary);
            let b = byte_index(raw, r.secondary);
            a.min(b)..a.max(b)
        })
        .unwrap_or(raw.len()..raw.len());
    // A visible chip (including a quoted name) stays intact even when its
    // displayed width differs from the underlying text or ID.
    for op in query::operators(raw) {
        if range.is_empty() {
            if op.range.start < range.start && range.start < op.range.end {
                range = op.range.end..op.range.end;
            }
        } else if range.start < op.range.end && range.end > op.range.start {
            range.start = range.start.min(op.range.start);
            range.end = range.end.max(op.range.end);
        }
    }
    if matches!(token, "AND" | "OR") && !range.is_empty() {
        // Insert a connector next to selected terms without deleting them.
        let before = raw[..range.start].trim_end();
        let at = if before.is_empty() || before.ends_with('(') {
            range.end
        } else {
            range.start
        };
        range = at..at;
    }
    let selected = &raw[range.clone()];
    let mut inside = None;
    let value = match token {
        "type:" | "in:" | "is:" | "before:" | "after:" | "on:" => {
            inside = Some(token.len()..token.len());
            token.to_owned()
        }
        "()" => {
            if selected.is_empty() {
                inside = Some(1..1);
            }
            format!("({})", selected.trim())
        }
        "NOT" if !selected.trim().is_empty() => format!("NOT ({})", selected.trim()),
        "/pattern/" | "/pattern/i" => {
            let end = "/pattern".len();
            if selected.is_empty() {
                inside = Some(1..end);
                token.to_owned()
            } else {
                pattern(selected, &token[end..])
            }
        }
        _ => token.to_owned(),
    };
    let leading = raw[..range.start]
        .chars()
        .next_back()
        .is_some_and(|c| c != '(' && !c.is_whitespace());
    let needs_term = matches!(value.as_str(), "AND" | "OR" | "NOT");
    let replacement = if leading { format!(" {value}") } else { value };
    let next = inside.map(|inner| {
        let start = range.start + usize::from(leading);
        start + inner.start..start + inner.end
    });
    replace(ctx, id, raw, range, replacement, next, needs_term);
}

// A completed filter is one stop for arrow keys. Select it before deletion
// so TextEdit still owns undo, text selection and clipboard handling.
fn chip_keys(ui: &Ui, id: egui::Id, raw: &str, replacing: bool) {
    let key = ui.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key {
                key: k @ (Key::Backspace | Key::Delete | Key::ArrowLeft | Key::ArrowRight),
                pressed: true,
                modifiers,
                ..
            } if modifiers.is_none() => Some(*k),
            _ => None,
        })
    });
    let Some(key) = key else {
        return;
    };
    let Some(range) = TextEditState::load(ui.ctx(), id).and_then(|s| s.cursor.char_range()) else {
        return;
    };
    let pos = byte_index(raw, range.primary);
    for op in query::operators(raw).into_iter().filter(|op| op.valid) {
        let value_selected =
            replacing && pos == op.range.end && byte_index(raw, range.secondary) == op.value_start;
        if !range.is_empty() && !value_selected {
            continue;
        }
        if (key == Key::ArrowLeft && (value_selected || pos == op.range.end))
            || (key == Key::ArrowRight && (value_selected || pos == op.range.start))
        {
            let next = if key == Key::ArrowLeft {
                op.range.start
            } else {
                op.range.end
            };
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            select(ui.ctx(), id, raw, next..next);
            break;
        }
        let separator = usize::from(raw[op.range.end..].starts_with(' '));
        let past = op.range.end + separator;
        if (key == Key::Backspace && (pos == op.range.end || pos == past))
            || (key == Key::Delete && (value_selected || pos == op.range.start))
        {
            select(ui.ctx(), id, raw, op.range.start..past);
            break;
        }
    }
}

impl Completion {
    pub(super) fn insert_filter(
        &mut self,
        ctx: &egui::Context,
        w: &Workspace,
        raw: &mut String,
        token: &str,
    ) {
        self.reset();
        insert(ctx, raw, token);
        if token.ends_with(':')
            && let Some(at) = TextEditState::load(ctx, entry())
                .and_then(|s| s.cursor.char_range())
                .and_then(|r| r.single())
        {
            self.menu = Menu::at(
                &mut self.locations,
                w,
                raw,
                byte_index(raw, at),
                false,
                None,
            );
        }
    }

    pub(super) fn invalidate_locations(&mut self) {
        self.locations = Locations::default();
        if self
            .menu
            .as_ref()
            .is_some_and(|menu| matches!(menu.items, Items::Places { .. }))
        {
            self.reset();
        }
    }

    pub(super) fn reset(&mut self) {
        self.menu = None;
    }

    pub(super) fn open(&self) -> bool {
        self.menu.is_some()
    }

    pub(super) fn pending(&self) -> Option<Range<usize>> {
        self.menu
            .as_ref()
            .filter(|m| !m.op.valid)
            .map(|m| m.op.range.clone())
    }

    pub(super) fn field(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        raw: &mut String,
        id: egui::Id,
        width: f32,
    ) -> Input {
        let mut input = Input::default();
        let focused = ui.memory(|m| m.has_focus(id));
        if focused && !egui::Popup::is_any_open(ui.ctx()) {
            if self.menu.as_ref().is_none_or(|m| m.replacing) {
                chip_keys(ui, id, raw, self.menu.is_some());
            }
            let picking = self.menu.is_some();
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        tab: picking || id == entry(),
                        vertical_arrows: true,
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            ui.input_mut(|i| {
                i.events.retain(|event| {
                    let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = event
                    else {
                        return true;
                    };
                    match key {
                        Key::ArrowUp => input.step -= 1,
                        Key::ArrowDown => input.step += 1,
                        Key::Enter => input.enter = Some(modifiers.command),
                        Key::Tab if picking || id == entry() => input.tab = true,
                        Key::Escape if picking => input.escape = true,
                        _ => return true,
                    }
                    false
                })
            });
        }
        let active = self
            .menu
            .as_ref()
            .filter(|m| !m.replacing)
            .map(|m| m.op.range.start);
        let field = chips::field(ui, raw, w, id, width, active);
        input.changed = field.response.changed();
        if input.escape {
            if let Some(menu) = self.menu.take()
                && menu.replacing
            {
                let at = menu.op.range.end.min(raw.len());
                if raw.is_char_boundary(at) {
                    select(ui.ctx(), id, raw, at..at);
                }
            }
            input.changed = true;
            ui.ctx().request_repaint();
            return input;
        }

        let clicked = field.response.clicked();
        if input.changed || clicked {
            let pos = field
                .state
                .cursor
                .char_range()
                .and_then(|r| r.single())
                .map(|c| byte_index(raw, c));
            let next =
                pos.and_then(|at| Menu::at(&mut self.locations, w, raw, at, clicked, active));
            if let Some(menu) = &next
                && menu.replacing
            {
                select(ui.ctx(), id, raw, menu.op.value_start..menu.op.range.end);
            }
            if self.menu.is_some() || next.is_some() {
                ui.ctx().request_repaint();
            }
            self.menu = next;
        } else if let Some(menu) = &self.menu
            && let Some(range) = field.cursor_range
        {
            let pos = byte_index(raw, range.primary);
            if pos < menu.op.colon
                || pos > menu.op.range.end
                || (!range.is_empty()
                    && (!menu.replacing || byte_index(raw, range.secondary) != menu.op.value_start))
                || (range.is_empty() && menu.replacing)
            {
                self.menu = None;
                input.changed = true;
            }
        }

        if let Some(menu) = &mut self.menu {
            let count = menu.items.len();
            let step = std::mem::take(&mut input.step);
            if count > 0 {
                menu.selected = (menu.selected as isize + step).rem_euclid(count as isize) as usize;
            }
            let accept = input.enter.take().is_some() || input.tab;
            let mut open = true;
            let choice = if accept {
                Some(menu.selected)
            } else {
                menu.show(
                    ui,
                    w,
                    raw,
                    &field,
                    &mut open,
                    step != 0 || input.changed || clicked,
                )
            };
            if let Some(i) = choice
                && let Some(choice) = menu.items.get(w, i)
            {
                commit(ui.ctx(), id, raw, &menu.op, &choice.value);
                self.menu = None;
                input.changed = true;
            } else if !open {
                self.menu = None;
                input.changed = true;
                ui.ctx().request_repaint();
            }
        } else if input.tab
            && let Some(at) = field.state.cursor.char_range().and_then(|r| r.single())
            && let Some(op) = query::operators(raw)
                .iter()
                .find(|op| op.valid && cursor(raw, op.range.end).index == at.index)
        {
            let value = raw[op.value_start..op.range.end].to_owned();
            commit(ui.ctx(), id, raw, op, &value);
            input.changed = true;
        }
        input
    }
}

impl Menu {
    fn at(
        locations: &mut Locations,
        w: &Workspace,
        raw: &str,
        pos: usize,
        clicked: bool,
        active: Option<usize>,
    ) -> Option<Self> {
        let mut op = query::operators(raw)
            .into_iter()
            .rev()
            .find(|op| op.range.start <= pos)?;
        // An unfinished quote can make the scanner absorb the group's closing
        // parenthesis and the rest of the query. Complete just the typed prefix.
        if op.quoted
            && !op.valid
            && pos > op.value_start
            && pos < op.range.end
            && raw[pos..].starts_with(')')
        {
            op = query::operators(&raw[..pos]).pop()?;
        }
        let replacing = clicked && op.valid && active != Some(op.range.start);
        let location = op.name == "in" && !op.quoted && op.value.parse::<Id>().is_err();
        if clicked {
            if !op.range.contains(&pos) {
                return None;
            }
        } else if pos < op.colon {
            return None;
        } else if pos > op.range.end {
            // A location can span words while the user is still narrowing it
            // down. Once confirmed, its quotes separate it from ordinary text.
            if !location || active != Some(op.range.start) {
                return None;
            }
            let tail = &raw[op.range.end..pos];
            if tail.contains(['(', ')'])
                || tail
                    .split_whitespace()
                    .any(|t| matches!(t, "AND" | "OR" | "NOT"))
            {
                return None;
            }
            let partial = &raw[op.value_start..pos];
            let items = locations.matching(w, partial, true);
            if items.len() == 0 {
                return None;
            }
            op.range.end = pos;
            return Some(Self {
                op,
                items,
                selected: 0,
                replacing: false,
            });
        } else if pos < op.value_start {
            // Inserting a filter immediately before an existing word must
            // leave that word outside the value being completed.
            op.range.end = pos;
            op.value_start = pos;
            op.value.clear();
            op.valid = false;
        }
        if !replacing && op.valid && !location {
            return None;
        }
        let items = locations.choices(w, &op.name, if replacing { "" } else { &op.value });
        let selected = if replacing {
            items.position(w, &raw[op.value_start..op.range.end], &op.value)
        } else {
            0
        };
        Some(Self {
            op,
            items,
            selected,
            replacing,
        })
    }

    fn show(
        &mut self,
        ui: &Ui,
        w: &Workspace,
        raw: &str,
        field: &TextEditOutput,
        open: &mut bool,
        scroll: bool,
    ) -> Option<usize> {
        let screen = ui.ctx().content_rect().shrink(10.);
        let width = screen.width().clamp(150., 372.);
        let start = field.galley_pos.x
            + field
                .galley
                .pos_from_cursor(cursor(raw, self.op.range.start))
                .left();
        let x = start
            .max(field.response.rect.left())
            .min(screen.right() - width)
            .max(screen.left());
        let anchor =
            Rect::from_min_size(egui::pos2(x, field.response.rect.bottom()), vec2(width, 0.));
        let mut chosen = None;
        egui::Popup::from_response(&field.response)
            .id(field.response.id.with("operator-completion"))
            .anchor(anchor)
            .align(egui::RectAlign::BOTTOM_START)
            .align_alternatives(&[])
            .gap(6.)
            .width(width)
            .style(menu::style)
            .open_bool(open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                egui::Frame::popup(ui.style())
                    .fill(theme::palette().surface)
                    .inner_margin(7)
                    .corner_radius(9)
                    .stroke(Stroke::new(1., theme::palette().control_outline)),
            )
            .show(|ui| {
                ui.set_width(width - 16.);
                // The popup's default area is shorter than seven rows plus
                // its heading. Reserve an integral number of complete rows.
                let size = if theme::touch(ui.ctx()) {
                    dialog::TOUCH_SIZE
                } else {
                    32.
                };
                let visible = ((screen.bottom() - anchor.bottom() - 58.) / (size + 2.))
                    .floor()
                    .clamp(1., 7.);
                let height = visible * (size + 2.) - 2.;
                ui.set_max_height(height + 34.);
                let title = match self.op.name.as_str() {
                    "in" => "In page or database",
                    "type" => "Content type",
                    "is" => "State",
                    "before" => "Edited before",
                    "after" => "Edited after",
                    _ => "Edited on",
                };
                ui.horizontal(|ui| {
                    ui.add_space(7.);
                    ui.label(
                        RichText::new(title)
                            .font(bold(13.))
                            .color(theme::palette().muted),
                    );
                });
                if self.items.len() == 0 {
                    let hint = match self.op.name.as_str() {
                        "in" => "No matching pages or databases",
                        "type" => "No matching content types",
                        "is" => "No matching states",
                        _ => "Use a date like 2026-12-31",
                    };
                    ui.label(RichText::new(hint).size(13.).color(theme::palette().muted));
                    return;
                }
                let mut list = egui::ScrollArea::vertical()
                    .id_salt("values")
                    .max_height(height)
                    .auto_shrink([false, true]);
                if scroll {
                    let offset = ((self.selected + 1) as f32 - visible).max(0.) * (size + 2.);
                    list = list.vertical_scroll_offset(offset);
                }
                ui.spacing_mut().item_spacing.y = 2.;
                let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                list.show_rows(ui, size, self.items.len(), |ui, range| {
                    for i in range {
                        let item = self.items.get(w, i).unwrap();
                        let (rect, row) = ui
                            .allocate_exact_size(vec2(ui.available_width(), size), Sense::click());
                        let row = row
                            .accessible_name(format!("{} {}", item.label, item.detail))
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if row.hovered() && moved && !scroll && self.selected != i {
                            self.selected = i;
                            ui.ctx().request_repaint();
                        }
                        if row.clicked() {
                            chosen = Some(i);
                        }
                        if self.selected == i {
                            ui.painter().rect_filled(rect, 6, theme::palette().hover);
                        }
                        let icon = item.location.and_then(|id| {
                            w.pages
                                .get(&id)
                                .and_then(|p| p.icon.as_deref())
                                .or_else(|| w.collections.get(&id)?.icon.as_deref())
                        });
                        page_icons::image(ui, icon, item.icon, 16., theme::palette().nav_text)
                            .paint_at(
                                ui,
                                Rect::from_center_size(
                                    rect.left_center() + vec2(16., 0.),
                                    vec2(16., 16.),
                                ),
                            );
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            item.label,
                            bold(14.),
                            theme::palette().ink,
                        );
                        job.append(
                            &item.detail,
                            7.,
                            egui::text::TextFormat::simple(
                                FontId::proportional(13.),
                                theme::palette().muted,
                            ),
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(
                            (rect.width() - 42.).max(1.),
                        );
                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                        let pos = rect.left_center() + vec2(32., -galley.size().y / 2.);
                        ui.painter().galley(pos, galley, theme::palette().ink);
                    }
                });
            });
        chosen
    }
}
