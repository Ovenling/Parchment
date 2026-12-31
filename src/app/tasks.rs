//! A checklist and its reminder share one row. The dashboard changes the
//! original block or date property, so edits participate in normal page undo.
use super::*;
use crate::{
    database::Schedule,
    fuzzy::{self, Rank},
    model::Block,
};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime};
use egui::{Color32, CursorIcon, FontId, Rect, Sense, vec2};
use reminders::Alert;
use std::collections::BTreeMap;

mod panel;
#[cfg(test)]
mod tests;

const ROW_HEIGHT: f32 = 50.;
const ROW_GAP: f32 = 3.;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    Open,
    Today,
    Reminders,
    Completed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Overdue,
    Today,
    Upcoming,
    Unscheduled,
    Completed,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::Overdue => "Overdue",
            Self::Today => "Today",
            Self::Upcoming => "Upcoming",
            Self::Unscheduled => "Unscheduled",
            Self::Completed => "Completed",
        }
    }
}

#[derive(Clone, Copy)]
struct Task {
    id: Id,
    checked: bool,
    locked: bool,
    reminder: Option<Schedule>,
}

struct Entry {
    page: Id,
    task: Option<Task>,
    alert: Option<Alert>,
    when: Option<(NaiveDate, Option<NaiveTime>)>,
    title: String,
    source: String,
    search_title: String,
    search_source: String,
    group: Group,
}

impl Entry {
    fn new(
        page: Id,
        task: Option<Task>,
        alert: Option<Alert>,
        title: String,
        source: String,
        today: NaiveDate,
    ) -> Self {
        // Keep silent schedules on the timeline without manufacturing an
        // alert, a snooze action, or a synthetic time for an all-day task.
        let when = alert
            .map(|a| (a.trigger.date(), Some(a.trigger.time())))
            .or_else(|| {
                let s = task?.reminder?;
                s.remind_minutes
                    .is_none()
                    .then(|| (s.latest(today).unwrap_or(s.start), s.time))
            });
        let group = if task.is_some_and(|t| t.checked) {
            Group::Completed
        } else if let Some((date, _)) = when {
            match date.cmp(&today) {
                std::cmp::Ordering::Less => Group::Overdue,
                std::cmp::Ordering::Equal => Group::Today,
                std::cmp::Ordering::Greater => Group::Upcoming,
            }
        } else {
            Group::Unscheduled
        };
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = if title.is_empty() {
            "Untitled task".into()
        } else {
            title
        };
        Self {
            page,
            task,
            alert,
            when,
            search_title: title.to_lowercase(),
            search_source: source.to_lowercase(),
            title,
            source,
            group,
        }
    }

    fn visible(&self, filter: Filter) -> bool {
        match filter {
            Filter::Open => self.group != Group::Completed,
            Filter::Today => self.group == Group::Today,
            Filter::Reminders => self.alert.is_some(),
            Filter::Completed => self.group == Group::Completed,
        }
    }

    fn rank(&self, query: &str, terms: &[(&str, usize)]) -> Option<(Rank, usize)> {
        if self.search_title == query {
            return Some((Rank::Exact, 0));
        }
        if self.search_title.starts_with(query) {
            return Some((Rank::Prefix, 0));
        }
        // Every word must match, but words can refer to different fields in
        // any order. Prefer the task itself for equally close matches.
        let mut worst = Rank::Exact;
        let mut context = 0;
        for &(term, len) in terms {
            let (score, source) = [&self.search_title, &self.search_source]
                .into_iter()
                .enumerate()
                .filter_map(|(i, field)| fuzzy::rank(field, term, term, len, false).map(|r| (r, i)))
                .min()?;
            worst = worst.max(score);
            context += source;
        }
        Some((worst, context))
    }
}

fn matching(rows: &[Entry], filter: Filter, query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let candidates = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.visible(filter));
    if query.is_empty() {
        return candidates.map(|(i, _)| i).collect();
    }
    let terms = query
        .split_whitespace()
        .map(|s| (s, s.chars().count()))
        .collect::<Vec<_>>();
    let mut ranked = candidates
        .filter_map(|(i, row)| Some((row.group, row.rank(&query, &terms)?, i)))
        .collect::<Vec<_>>();
    // Keep each time section together. Original order breaks ties by
    // reminder time, source and document position.
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, _, i)| i).collect()
}

fn entries(workspace: &Workspace, now: NaiveDateTime) -> Vec<Entry> {
    let today = now.date();
    let mut rows = Vec::new();
    let mut scheduled = BTreeMap::new();
    for alert in reminders::alerts(workspace, now) {
        if let Some(block) = alert.block {
            scheduled.insert(block, alert);
        } else {
            // When a reminder fires early or was deferred, keep the original
            // appointment visible alongside its separate notification time.
            let source = if !alert.snoozed
                && alert
                    .schedule(workspace)
                    .is_some_and(|s| s.remind_minutes == Some(0))
                && let Some(db) = alert
                    .collection
                    .and_then(|id| workspace.collections.get(&id))
                && let Some(field) = alert.field.and_then(|id| db.property(id))
            {
                format!("{} · {}", db.name, field.name)
            } else {
                alert.detail(workspace)
            };
            rows.push(Entry::new(
                alert.page,
                None,
                Some(alert),
                alert.title(workspace),
                source,
                today,
            ));
        }
    }

    let hidden = workspace.hidden_pages();
    for page in workspace
        .pages
        .values()
        .filter(|page| !hidden.contains(&page.id))
    {
        let mut location = None;
        page.visit_blocks(&mut |b| {
            let BlockKind::Checklist { checked } = b.kind else {
                return;
            };
            // Journal templates and Enter at the end of a checklist leave
            // an empty writing target. Keep it out until it has content.
            let title = b.text.plain();
            if title.trim().is_empty() && b.reminder.is_none() {
                return;
            }
            let source = location.get_or_insert_with(|| {
                let parent = page.parent.or_else(|| {
                    workspace
                        .collections
                        .values()
                        .find(|db| db.records.contains_key(&page.id))
                        .map(|db| db.id)
                });
                let name = page.display_title();
                match parent {
                    Some(id) => format!("{}  ›  {name}", workspace.item_name(id)),
                    None => name.to_owned(),
                }
            });
            let task = Task {
                id: b.id,
                checked,
                locked: page.locked,
                reminder: b.reminder,
            };
            rows.push(Entry::new(
                page.id,
                Some(task),
                scheduled.remove(&b.id),
                title,
                source.clone(),
                today,
            ));
        });
    }
    // Stable sorting preserves document order within an unscheduled page.
    rows.sort_by(|a, b| {
        a.group
            .cmp(&b.group)
            .then_with(|| a.when.cmp(&b.when))
            .then_with(|| a.source.cmp(&b.source))
    });
    rows
}

#[derive(Default)]
pub(super) struct Dashboard {
    query: String,
    filter: Filter,
    selected: usize,
    opened: bool,
    minute: Option<i64>,
    rows: Vec<Entry>,
    totals: [usize; 4],
    visible: Vec<usize>,
}

#[derive(Clone, Copy)]
enum Change {
    Open(Option<menu::PageOpen>),
    Complete(bool),
    Schedule(Option<Schedule>),
    Snooze(NaiveDateTime),
    Dismiss,
}

fn editable(workspace: &mut Workspace, page: Id, block: Id) -> Option<&mut Block> {
    if workspace.is_hidden(page) {
        return None;
    }
    workspace
        .pages
        .get_mut(&page)
        .filter(|p| !p.locked)?
        .containing(block)?
        .blocks
        .iter_mut()
        .find(|b| b.id == block && matches!(b.kind, BlockKind::Checklist { .. }))
}

impl Notebook {
    fn apply_task_change(&mut self, entry: &Entry, change: Change) -> bool {
        let page = entry.page;
        match change {
            Change::Open(destination) => {
                if self.workspace.is_hidden(page) {
                    return false;
                }
                self.open_destination(Route::Page(page), destination);
                let tab = self.tabs.current_mut();
                if let Some(task) = entry.task {
                    tab.databases.clear_property_reveal();
                    if let Some(source) = self.workspace.pages.get_mut(&page) {
                        tab.reveal_block(source, task.id);
                    }
                } else if let Some(field) = entry.alert.and_then(|a| a.field) {
                    tab.databases.reveal_property(page, field);
                }
                return true;
            }
            Change::Complete(checked) => {
                if let Some(task) = entry.task
                    && let Some(b) = editable(&mut self.workspace, page, task.id)
                {
                    b.kind = BlockKind::Checklist { checked };
                }
            }
            Change::Schedule(reminder) => {
                if let Some(task) = entry.task
                    && let Some(b) = editable(&mut self.workspace, page, task.id)
                {
                    b.reminder = reminder;
                }
            }
            Change::Snooze(until) => {
                if let Some(alert) = entry.alert {
                    alert.snooze(&mut self.workspace, until);
                }
            }
            Change::Dismiss => {
                if let Some(alert) = entry.alert {
                    alert.dismiss(&mut self.workspace);
                }
            }
        }
        false
    }

    pub(super) fn show_tasks(&mut self, ctx: &egui::Context) {
        let Some(mut tasks) = self.tasks.take() else {
            return;
        };
        let id = egui::Id::unique("tasks-dashboard");
        let now = Local::now();
        let minute = now.timestamp().div_euclid(60);
        let refreshed = tasks.minute != Some(minute);
        if refreshed {
            tasks.rows = entries(&self.workspace, now.naive_local());
            tasks.update_totals();
            tasks.minute = Some(minute);
        }
        let mut open = true;
        let mut add = false;
        let available = dialog::adaptive_available(ctx);
        // The date picker also owns popups for recurrence and offsets.
        // Escape should only peel off the top layer.
        let popup =
            egui::Popup::is_any_open(ctx) || crate::database_ui::dates::task_picker_open(ctx);
        let escape = !popup && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let modal = egui::Modal::new(id)
            .frame(dialog::adaptive_frame(ctx))
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(available.x.clamp(220., 634.));
                ui.set_max_height(available.y.max(166.));
                dialog::adaptive_form_style(ui);
                add = panel::header(ui, &mut open);
                let query = id.with("query");
                let opening = !tasks.opened;
                tasks.opened = true;
                if opening {
                    ui.memory_mut(|m| m.request_focus(query));
                }
                let mut step = 0;
                let mut enter = None;
                if !popup && ui.memory(|m| m.has_focus(query)) {
                    ui.memory_mut(|m| {
                        m.set_focus_lock_filter(
                            query,
                            egui::EventFilter {
                                vertical_arrows: true,
                                horizontal_arrows: true,
                                ..Default::default()
                            },
                        )
                    });
                    ui.input_mut(|i| {
                        if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                            step = -1;
                        }
                        if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                            step = 1;
                        }
                        if i.consume_key(Modifiers::COMMAND, Key::Enter) {
                            enter = Some(true);
                        } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                            enter = Some(false);
                        }
                    });
                }
                let changed = tasks.search(ui, query, opening);
                let previous = tasks.filter;
                tasks.filters(ui, query);
                let reset = opening || changed || previous != tasks.filter;
                if reset || refreshed {
                    tasks.visible = matching(&tasks.rows, tasks.filter, &tasks.query);
                }
                tasks.list(ui, now.naive_local(), reset, step, enter)
            });
        if add {
            self.open_capture(true);
            ctx.request_repaint();
            return;
        }
        if let Some((index, change)) = modal.inner {
            open = !self.apply_task_change(&tasks.rows[index], change);
            tasks.invalidate();
            ctx.request_repaint();
        }
        if open && !escape && (popup || !modal.should_close()) {
            self.tasks = Some(tasks);
        } else {
            ctx.request_repaint();
        }
    }
}

impl Dashboard {
    pub(super) fn invalidate(&mut self) {
        self.minute = None;
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        now: NaiveDateTime,
        reset: bool,
        step: isize,
        enter: Option<bool>,
    ) -> Option<(usize, Change)> {
        // Base height on the whole collection. Typing or switching filters
        // leaves the search field, tabs and window in the same position.
        let target =
            180. + (ROW_HEIGHT + ROW_GAP) * self.rows.len().saturating_sub(1).min(4) as f32;
        let height = ui.available_height().clamp(54., target);
        if self.visible.is_empty() {
            self.empty(ui, height);
            return None;
        }
        let visible = &self.visible;
        if reset {
            self.selected = 0;
        }
        self.selected = self
            .selected
            .saturating_add_signed(step)
            .min(visible.len().saturating_sub(1));
        let mut action = enter.and_then(|tab| {
            visible
                .get(self.selected)
                .map(|&index| (index, Change::Open(tab.then_some(menu::PageOpen::NewTab))))
        });
        let mut scroll = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(height);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = ROW_GAP;
            let mut position = 0;
            for group in visible.chunk_by(|&a, &b| self.rows[a].group == self.rows[b].group) {
                let kind = self.rows[group[0]].group;
                if position != 0 {
                    ui.add_space(9.);
                }
                panel::group(ui, kind, group.len());
                for &index in group {
                    let item = &self.rows[index];
                    let selected = position == self.selected;
                    let size = vec2(ui.available_width(), ROW_HEIGHT);
                    let area = Rect::from_min_size(ui.next_widget_position(), size);
                    if ui.is_rect_visible(area) {
                        let key = (
                            item.page,
                            item.task.map(|t| t.id),
                            item.alert.and_then(|a| a.field),
                        );
                        let result = ui
                            .push_id(key, |ui| {
                                ui.allocate_ui_with_layout(
                                    size,
                                    Layout::left_to_right(Align::Center),
                                    |ui| item.row(ui, now, selected),
                                )
                                .inner
                            })
                            .inner;
                        if let Some(change) = result {
                            action = Some((index, change));
                        }
                    } else {
                        ui.allocate_space(size);
                    }
                    if step != 0 && selected {
                        ui.scroll_to_rect(area, None);
                    }
                    position += 1;
                }
            }
        });
        action
    }
}

impl Entry {
    fn row(&self, ui: &mut Ui, now: NaiveDateTime, selected: bool) -> Option<Change> {
        let mut change = None;
        ui.spacing_mut().item_spacing.x = 4.;
        let done = self.group == Group::Completed;
        let due = self.alert.is_some_and(|a| a.trigger <= now);
        let area = ui.max_rect();
        if selected || ui.rect_contains_pointer(area) {
            ui.painter().rect_filled(
                area,
                7,
                if selected {
                    theme::palette().nav_selection
                } else {
                    theme::palette().control
                },
            );
        }
        ui.add_space(6.);
        if let Some(task) = self.task {
            let mut checked = done;
            let toggle = ui
                .add_enabled_ui(!task.locked, |ui| theme::checkbox(ui, &mut checked))
                .inner
                .accessible_name(format!(
                    "{} {}",
                    if done { "Reopen" } else { "Complete" },
                    self.title
                ))
                .on_disabled_hover_text("Unlock the source page to edit this task");
            if toggle.changed() {
                change = Some(Change::Complete(checked));
            }
        } else {
            let (slot, _) = ui.allocate_exact_size(vec2(17., 17.), Sense::hover());
            theme::icon(ui, Icon::Glyph("bell"), 16.)
                .tint(if due {
                    theme::palette().danger
                } else {
                    theme::palette().accent
                })
                .paint_at(ui, slot);
        }

        let buttons = usize::from(self.task.is_some() && !done)
            + usize::from(due)
            + usize::from(self.alert.is_some());
        let width =
            (ui.available_width() - 5. - buttons as f32 * (dialog::ICON_BUTTON_SIZE + 4.)).max(12.);
        let (rect, link) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
        let link = link
            .accessible_name(format!("{} — {}", self.title, self.source))
            .on_hover_cursor(CursorIcon::PointingHand);
        let left = rect.left() + 6.;
        let y = rect.center().y;
        let mut right = rect.right() - 8.;
        let mut detail = self.source.clone();
        if let Some((date, time)) = self.when {
            let mut when = if date == now.date() {
                time.map_or_else(|| "All day".to_owned(), |t| t.format("%H:%M").to_string())
            } else {
                let format = if date.year() == now.year() {
                    "%-d %b"
                } else {
                    "%-d %b %Y"
                };
                let mut label = date.format(format).to_string();
                if let Some(time) = time {
                    label.push_str(&time.format(" · %H:%M").to_string());
                }
                label
            };
            if self.alert.is_some_and(|a| a.snoozed) {
                when = format!("Snoozed · {when}");
            }
            if width > 315. {
                let tint = if done {
                    theme::palette().muted
                } else if due || self.group == Group::Overdue {
                    theme::palette().danger
                } else {
                    theme::palette().accent
                };
                let stamp = ui.painter().text(
                    egui::pos2(right, y),
                    egui::Align2::RIGHT_CENTER,
                    when,
                    FontId::proportional(13.),
                    tint,
                );
                right = stamp.left() - 10.;
            } else {
                detail = format!("{when} · {detail}");
            }
        }
        let mut clipped = false;
        for (value, top, size, color) in [
            (
                &self.title,
                y - 10.,
                14.5,
                if done {
                    theme::palette().muted
                } else {
                    theme::palette().ink
                },
            ),
            (&detail, y + 10., 12.5, theme::palette().muted),
        ] {
            let font = FontId::proportional(size);
            let mut job = egui::text::LayoutJob::simple_singleline(value.clone(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(1.));
            let text = ui.fonts_mut(|fonts| fonts.layout_job(job));
            clipped |= text.elided;
            ui.painter()
                .galley(egui::pos2(left, top - text.size().y / 2.), text, color);
        }
        let link = if clipped {
            link.on_hover_text(format!("{}\n{}", self.title, detail))
        } else {
            link
        };
        let destination = menu::page_shortcut(&link);
        if destination.is_some() || link.clicked() {
            change = Some(Change::Open(destination));
        }

        if due && let Some(until) = reminders::snooze_button(ui, now) {
            change = Some(Change::Snooze(until));
        }
        if self.alert.is_some()
            && dialog::icon_button(ui, Icon::Glyph("bell-off"), "Dismiss this occurrence", true)
                .clicked()
        {
            change = Some(Change::Dismiss);
        }
        if let Some(task) = self.task.filter(|t| !t.checked) {
            if task.locked {
                ui.add(theme::icon(ui, Icon::Glyph("lock"), 16.).tint(theme::palette().muted))
                    .on_hover_text("Page locked");
            } else {
                let mut value = task.reminder;
                if crate::database_ui::dates::task_picker(ui, &mut value) {
                    change = Some(Change::Schedule(value));
                }
            }
        }
        change
    }
}
