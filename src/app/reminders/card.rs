//! The card is painted in its own layer. Showing, paging and hiding reminders
//! must not change the available document area or steal focus from the editor.
use super::*;
use chrono::Datelike;
use egui::{Align2, Frame, Label, Popup, Rect, Sense, Stroke, Vec2, vec2};

pub(super) enum Action {
    Minimize,
    Select(usize),
    Snooze(NaiveDateTime),
    Dismiss,
    Open,
}

impl Notebook {
    /// Keep the recovery actions of a concurrent error accessible. If the
    /// keyboard leaves no room for the card, the bell opens the dashboard.
    pub(super) fn room_for_reminder(&self, ctx: &egui::Context) -> bool {
        let reserved = if self.status.is_some() || self.save_error.is_some() {
            220.
        } else {
            0.
        };
        ctx.content_rect().height() - theme::navigation_height(ctx) >= 228. + reserved
    }

    pub(in crate::app) fn has_reminder_button(&self) -> bool {
        !self.reminders.pending.is_empty() && self.tabs.current().id == self.tabs.active
    }

    pub(in crate::app) fn reminder_button(&mut self, ui: &mut Ui) {
        if !self.has_reminder_button() {
            return;
        }
        let count = self.reminders.pending.len();
        let room = self.room_for_reminder(ui.ctx());
        let expanded = room && !self.reminders.minimized;
        let label = if !room {
            "Tasks & reminders"
        } else if expanded {
            "Minimize reminders"
        } else {
            "Show reminders"
        };
        let button = chrome_button(ui, Icon::Glyph("bell")).selected(expanded);
        let button = ui
            .add(button)
            .accessible_name(label)
            .on_hover_text(format!("{label} · {count} pending"));
        let center = button.rect.center() + vec2(8., -7.);
        let badge = Rect::from_center_size(center, vec2(if count > 9 { 19. } else { 14. }, 14.));
        ui.painter().rect_filled(badge, 7, theme::palette().accent);
        ui.painter().text(
            center,
            Align2::CENTER_CENTER,
            if count > 99 {
                "99+".into()
            } else {
                count.to_string()
            },
            bold(10.),
            theme::palette().sidebar,
        );
        if button.clicked() {
            if room {
                self.reminders.minimized = expanded;
            } else {
                self.execute(ui.ctx(), crate::shortcuts::Action::Tasks, None);
            }
            ui.ctx().request_repaint();
        }
    }
}

fn when(item: Alert, workspace: &Workspace, today: NaiveDate) -> String {
    let day = item.occurrence;
    let date = match (day - today).num_days() {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        _ if day.year() == today.year() => day.format("%b %-d").to_string(),
        _ => day.format("%b %-d, %Y").to_string(),
    };
    if let Some(time) = item.schedule(workspace).and_then(|s| s.time) {
        format!("{date}, {}", time.format("%H:%M"))
    } else {
        date
    }
}

pub(super) fn show(
    ui: &Ui,
    workspace: &Workspace,
    item: Alert,
    selected: usize,
    count: usize,
    now: NaiveDateTime,
) -> Option<Action> {
    let ctx = ui.ctx();
    // Never carry a pending choice to the next entry if this one was
    // completed elsewhere while the snooze menu was open.
    let snooze_id = egui::Id::unique((
        "reminder-snooze",
        item.block,
        item.page,
        item.field,
        item.trigger,
    ));
    if ctx.memory(|m| m.top_modal_layer().is_some())
        || (Popup::is_any_open(ctx) && !Popup::is_id_open(ctx, snooze_id))
    {
        return None;
    }
    let touch = theme::touch(ctx);
    let inset = if theme::phone(ctx) { 10. } else { 18. };
    let mut bounds = ui.available_rect_before_wrap();
    bounds.min.y += if touch { 50. } else { 36. }; // per-pane navigation
    let width = (bounds.width() - 2. * inset).clamp(128., 376.);
    let short = bounds.height() < 210.;
    egui::Area::new(egui::Id::unique("due-reminder"))
        .order(egui::Order::Foreground)
        .movable(false)
        .role(egui::Role::Alert)
        .accessible_name("Reminder")
        // An anchored area uses the *previous* width on the first frame
        // after rotation, clipping the rightmost action until another event.
        .constrain(false)
        .fixed_pos(bounds.right_top() + vec2(-inset - width, if short { 4. } else { inset }))
        .default_width(width)
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let frame = dialog::frame().inner_margin(0).stroke(Stroke::new(
                1.,
                theme::palette()
                    .line
                    .lerp_to_gamma(theme::palette().accent, 0.16),
            ));
            frame
                .show(ui, |ui| {
                    ui.set_width(width - frame.total_margin().sum().x);
                    let body = Frame::new()
                        .inner_margin(egui::Margin::symmetric(12, if short { 3 } else { 10 }))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(4., if short { 1. } else { 4. });
                            let pager = header(ui, selected, count);
                            let open = summary(ui, item, workspace, now.date());
                            pager.or(open)
                        });
                    let footer = Frame::new()
                        .fill(theme::palette().inspector)
                        .corner_radius(egui::CornerRadius {
                            sw: 11,
                            se: 11,
                            ..Default::default()
                        })
                        .inner_margin(egui::Margin::symmetric(10, if short { 4 } else { 8 }))
                        .show(ui, |ui| actions(ui, snooze_id, now));
                    ui.painter().hline(
                        footer.response.rect.x_range(),
                        footer.response.rect.top(),
                        Stroke::new(1., theme::palette().line),
                    );
                    body.inner.or(footer.inner)
                })
                .inner
        })
        .inner
}

fn header(ui: &mut Ui, selected: usize, count: usize) -> Option<Action> {
    let height = if theme::touch(ui.ctx()) {
        dialog::TOUCH_SIZE
    } else {
        34.
    };
    let mut action = None;
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        Layout::right_to_left(Align::Center),
        |ui| {
            if dialog::touch_icon_button(ui, Icon::Minus, "Minimize reminder", true).clicked() {
                action = Some(Action::Minimize);
            }
            if count > 1 {
                if dialog::touch_icon_button(ui, Icon::ChevronRight, "Next reminder", true)
                    .clicked()
                {
                    action = Some(Action::Select((selected + 1) % count));
                }
                let position = format!("{} / {count}", selected + 1);
                ui.add_sized(
                    [if count > 9 { 54. } else { 34. }, height],
                    Label::new(
                        RichText::new(position)
                            .size(12.5)
                            .color(theme::palette().muted),
                    )
                    .selectable(false)
                    .truncate(),
                );
                if dialog::touch_icon_button(ui, Icon::ChevronLeft, "Previous reminder", true)
                    .clicked()
                {
                    action = Some(Action::Select(if selected == 0 {
                        count - 1
                    } else {
                        selected - 1
                    }));
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let (well, _) = ui.allocate_exact_size(Vec2::splat(34.), Sense::hover());
                ui.painter().rect_filled(well, 9, theme::palette().tint);
                theme::icon(ui, Icon::Glyph("bell-ring"), 19.)
                    .tint(theme::palette().accent)
                    .paint_at(ui, well.shrink(7.5));
                if ui.available_width() > 68. {
                    ui.add_space(4.);
                    ui.label(
                        RichText::new("Reminder")
                            .font(bold(13.))
                            .color(theme::palette().accent),
                    );
                }
            });
        },
    );
    action
}

fn summary(ui: &mut Ui, item: Alert, workspace: &Workspace, today: NaiveDate) -> Option<Action> {
    // Display the scheduled date, even if the notification fired early or
    // after a snooze. Put it first so a long source cannot truncate it.
    let title = item.title(workspace);
    let context = format!(
        "{}  ·  {}",
        when(item, workspace, today),
        item.source(workspace)
    );
    let link = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            ui.add(
                Label::new(
                    RichText::new(&title)
                        .font(bold(16.))
                        .color(theme::palette().ink),
                )
                .selectable(false)
                .truncate(),
            );
            ui.add(
                Label::new(
                    RichText::new(&context)
                        .size(13.5)
                        .color(theme::palette().muted),
                )
                .selectable(false)
                .truncate(),
            );
        })
        .response
        .interact(Sense::click())
        .accessible_name(format!("Open {title}, {context}"))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{title}\n{context}"));
    link.clicked().then_some(Action::Open)
}

fn actions(ui: &mut Ui, snooze_id: egui::Id, now: NaiveDateTime) -> Option<Action> {
    dialog::popup_style(ui);
    ui.spacing_mut().interact_size.y = if theme::touch(ui.ctx()) {
        dialog::TOUCH_SIZE
    } else {
        32.
    };
    ui.spacing_mut().item_spacing.x = 6.;
    let mut action = None;
    ui.horizontal(|ui| {
        let clock = theme::icon(ui, Icon::Glyph("alarm-clock"), 16.).tint(theme::palette().accent);
        let down = theme::icon(ui, Icon::ChevronDown, 14.).tint(theme::palette().muted);
        let snooze = if ui.available_width() < 248. {
            Button::image(clock).min_size(Vec2::splat(dialog::TOUCH_SIZE))
        } else if ui.available_width() < 286. {
            Button::new(("Snooze", down))
        } else {
            Button::new((clock, "Snooze", down))
        };
        let button = ui.add(snooze.gap(6.)).accessible_name("Snooze reminder");
        if let Some(until) = snooze_menu(&button, snooze_id, now) {
            action = Some(Action::Snooze(until));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let open = Button::new(RichText::new("Open").color(theme::palette().on_primary))
                .fill(theme::palette().primary)
                .stroke(Stroke::NONE)
                .min_size(vec2(64., 32.));
            if ui.add(open).accessible_name("Open reminder").clicked() {
                action = Some(Action::Open);
            }
            if ui
                .add(Button::new("Dismiss").frame_when_inactive(false))
                .accessible_name("Dismiss reminder")
                .clicked()
            {
                action = Some(Action::Dismiss);
            }
        });
    });
    action
}
