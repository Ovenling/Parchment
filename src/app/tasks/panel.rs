//! Stationary tools and empty states for the task list.
use super::*;

const FILTERS: [(Filter, &str); 4] = [
    (Filter::Open, "Open"),
    (Filter::Today, "Today"),
    (Filter::Reminders, "Reminders"),
    (Filter::Completed, "Completed"),
];

pub(super) fn header(ui: &mut Ui, open: &mut bool) -> bool {
    let width = ui.available_width();
    let touch = theme::touch(ui.ctx());
    let mut add = false;
    ui.horizontal(|ui| {
        if width >= if touch { 334. } else { 280. } {
            ui.add(theme::icon(ui, Icon::Glyph("list-todo"), 20.).tint(theme::palette().accent));
        }
        ui.label(
            RichText::new("Tasks & reminders").font(bold(if width < 300. { 15. } else { 18. })),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if dialog::touch_icon_button(ui, Icon::X, "Close", true).clicked() {
                *open = false;
            }
            let plus = theme::icon(ui, Icon::Plus, 16.).tint(theme::palette().on_primary);
            let button = if width >= 368. {
                Button::new((
                    plus,
                    RichText::new("New task")
                        .color(theme::palette().on_primary)
                        .size(14.),
                ))
                .min_size(vec2(100., 30.))
                .gap(6.)
            } else {
                Button::image(plus).min_size(egui::Vec2::splat(if touch {
                    dialog::TOUCH_SIZE
                } else {
                    30.
                }))
            };
            add = ui
                .add(
                    button
                        .fill(theme::palette().primary)
                        .stroke(egui::Stroke::NONE),
                )
                .accessible_name("New task")
                .on_hover_text("New task")
                .clicked();
        });
    });
    ui.add_space(5.);
    add
}

impl Dashboard {
    pub(super) fn update_totals(&mut self) {
        self.totals =
            FILTERS.map(|(filter, _)| self.rows.iter().filter(|r| r.visible(filter)).count());
    }

    pub(super) fn search(&mut self, ui: &mut Ui, id: egui::Id, opening: bool) -> bool {
        let hint = if ui.available_width() >= 340. {
            "Search tasks, pages and reminders…"
        } else {
            "Search tasks…"
        };
        let input = theme::search_field(&mut self.query, hint)
            .margin(egui::Margin::symmetric(37, 9))
            .id(id);
        let field = ui.add(input).accessible_name("Search tasks and reminders");
        let center = egui::pos2(field.rect.left() + 19., field.rect.center().y);
        theme::icon(ui, Icon::Search, 16.)
            .tint(theme::palette().muted)
            .paint_at(ui, Rect::from_center_size(center, vec2(16., 16.)));
        if opening && !field.has_focus() {
            field.request_focus();
        }
        if !self.query.is_empty() {
            let clear = Button::image(theme::icon(ui, Icon::X, 14.).tint(theme::palette().muted))
                .frame_when_inactive(false);
            let center = egui::pos2(field.rect.right() - 19., field.rect.center().y);
            if ui
                .place(Rect::from_center_size(center, vec2(26., 26.)), clear)
                .accessible_name("Clear search")
                .on_hover_text("Clear search")
                .clicked()
            {
                self.query.clear();
                field.request_focus();
                return true;
            }
        }
        field.changed()
    }

    pub(super) fn filters(&mut self, ui: &mut Ui, query: egui::Id) {
        let width = ui.available_width();
        let small = width < 316.;
        let mut selected = None;
        let row = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.spacing_mut().button_padding.x = 2.;
            for ((filter, label), count) in FILTERS.into_iter().zip(self.totals) {
                let active = self.filter == filter;
                let tint = if active {
                    theme::palette().accent
                } else {
                    theme::palette().muted
                };
                let caption = match (filter, small) {
                    (Filter::Reminders, true) => "Alerts",
                    (Filter::Completed, true) => "Done",
                    _ => label,
                };
                let weight = if small {
                    0.25
                } else if matches!(filter, Filter::Today | Filter::Open) {
                    0.20
                } else {
                    0.30
                };
                let text = RichText::new(caption)
                    .size(if small { 13. } else { 14. })
                    .color(tint);
                let button = if width >= 450. {
                    Button::new((
                        text,
                        RichText::new(count.to_string()).size(12.5).color(tint),
                    ))
                    .gap(7.)
                } else {
                    Button::new(text)
                };
                let hit = ui
                    .add_sized(
                        [width * weight, ui.spacing().interact_size.y.max(34.)],
                        button
                            .selected(active)
                            .frame_when_inactive(false)
                            .truncate(),
                    )
                    .accessible_name(format!("{label}, {count}"))
                    .on_hover_cursor(CursorIcon::PointingHand);
                if active {
                    selected = Some(hit.rect);
                }
                if hit.clicked() {
                    self.filter = filter;
                    ui.memory_mut(|m| m.request_focus(query));
                }
            }
        });
        let y = row.response.rect.bottom() + 1.;
        ui.painter()
            .hline(row.response.rect.x_range(), y, (1., theme::palette().line));
        if let Some(tab) = selected {
            ui.painter()
                .hline(tab.shrink(4.).x_range(), y, (2., theme::palette().accent));
        }
    }

    pub(super) fn empty(&mut self, ui: &mut Ui, height: f32) {
        let searching = !self.query.trim().is_empty();
        let (glyph, title, hint) = if searching {
            (
                "search-x",
                "No matching items",
                "Try a different task or page name.",
            )
        } else {
            match self.filter {
                Filter::Open => (
                    "list-checks",
                    "No open tasks",
                    "Create a task here or add a checklist to any page.",
                ),
                Filter::Today => (
                    "calendar-check",
                    "Nothing scheduled for today",
                    "Tasks and reminders due today will appear here.",
                ),
                Filter::Reminders => (
                    "bell",
                    "No active reminders",
                    "Use the bell next to a task to set a reminder.",
                ),
                Filter::Completed => (
                    "circle-check",
                    "No completed tasks",
                    "Check off a task to see it here.",
                ),
            }
        };
        let show_open = self.filter != Filter::Open && self.totals[0] > 0;
        let action = searching || show_open;
        ui.vertical_centered(|ui| {
            ui.set_min_height(height);
            ui.spacing_mut().item_spacing.y = 5.;
            let show_icon = height >= 150.;
            let show_hint = height >= 112.;
            let hint_height = if ui.available_width() < 336. {
                42.
            } else {
                24.
            };
            let content = 20.
                + if show_icon { 56. } else { 0. }
                + if show_hint { hint_height } else { 0. }
                + if action {
                    ui.spacing().interact_size.y + 5.
                } else {
                    0.
                };
            ui.add_space(((height - content) * 0.46).max(0.));
            if show_icon {
                let (tile, _) = ui.allocate_exact_size(vec2(44., 44.), Sense::hover());
                ui.painter().rect_filled(tile, 12, theme::palette().tint);
                theme::icon(ui, Icon::Glyph(glyph), 23.)
                    .tint(theme::palette().accent)
                    .paint_at(ui, tile.shrink(10.5));
                ui.add_space(6.);
            }
            ui.label(RichText::new(title).font(bold(15.5)));
            if show_hint {
                ui.label(RichText::new(hint).color(theme::palette().muted).size(13.5));
            }
            if action {
                let caption = if searching {
                    "Clear search"
                } else {
                    "View open tasks"
                };
                if ui
                    .add(
                        Button::new(
                            RichText::new(caption)
                                .color(theme::palette().accent)
                                .size(13.5),
                        )
                        .frame_when_inactive(false),
                    )
                    .clicked()
                {
                    if searching {
                        self.query.clear();
                    } else {
                        self.filter = Filter::Open;
                    }
                    self.opened = false;
                }
            }
        });
    }
}

pub(super) fn group(ui: &mut Ui, group: Group, count: usize) {
    let (icon, color) = match group {
        Group::Overdue => (
            Icon::Glyph("clock-exclamation-point"),
            theme::palette().danger,
        ),
        Group::Today => (Icon::Calendar, theme::palette().accent),
        Group::Upcoming => (Icon::Glyph("calendar-clock"), theme::palette().nav_text),
        Group::Unscheduled => (Icon::Glyph("inbox"), theme::palette().nav_text),
        Group::Completed => (Icon::Glyph("circle-check"), theme::palette().nav_text),
    };
    ui.horizontal(|ui| {
        ui.add_space(7.);
        ui.add(theme::icon(ui, icon, 15.).tint(color));
        ui.label(RichText::new(group.label()).font(bold(13.)).color(color));
        ui.label(
            RichText::new(count.to_string())
                .size(12.5)
                .color(theme::palette().muted),
        );
    });
}
