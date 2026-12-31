use crate::{
    dialog, fuzzy, menu,
    model::Id,
    storage::ChatThread,
    theme::{self, Icon},
};
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use eframe::egui::{self, FontId, Key, Modifiers, RichText, Ui, vec2};

#[derive(Default)]
pub(in crate::app::ai) struct List {
    tab: Option<Id>,
    query: String,
    selected: Option<Id>,
    started: bool,
    edit: Option<Command>,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::app::ai) enum Command {
    Open(Id),
    Pin(Id, bool),
    Rename(Id, String),
    Delete(Id),
    Back,
}

fn group(today: NaiveDate, date: NaiveDate) -> String {
    match (today - date).num_days() {
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=7 => "Previous 7 days".into(),
        8..=30 => "Previous 30 days".into(),
        _ => date.format("%B %Y").to_string(),
    }
}

fn today(ui: &Ui) -> NaiveDate {
    // Use local calendar dates even across 23- and 25-hour days.
    let now = Local::now();
    let date = now.date_naive();
    let until_midnight = date
        .succ_opt()
        .and_then(|next| next.and_hms_opt(0, 0, 0))
        .and_then(|t| Local.from_local_datetime(&t).earliest())
        .and_then(|next| (next - now).to_std().ok())
        .unwrap_or(std::time::Duration::from_secs(60));
    ui.ctx().request_repaint_after(until_midnight);
    date
}

impl List {
    pub(super) fn page(tab: Id, focus: bool) -> Self {
        Self {
            tab: Some(tab),
            started: !focus,
            ..Self::default()
        }
    }

    fn field_id(&self) -> egui::Id {
        match &self.edit {
            Some(Command::Rename(id, _)) => egui::Id::unique(("rename-chat", self.tab, *id)),
            _ => egui::Id::unique(("filter-chats", self.tab)),
        }
    }

    pub(super) fn editing(&self, ctx: &egui::Context) -> bool {
        let id = self.field_id();
        ctx.memory(|m| m.has_focus(id))
    }

    pub(super) fn refocus(&mut self) {
        self.started = false;
    }

    #[cfg(test)]
    pub(super) fn query(&self) -> &str {
        &self.query
    }

    pub(in crate::app::ai) fn show(
        &mut self,
        ui: &mut Ui,
        threads: &[ChatThread],
        current: Option<Id>,
        busy: bool,
    ) -> Option<Command> {
        if self.edit.is_some() {
            let command = self.edit(ui, threads, busy);
            theme::shade_rows(ui, ui.max_rect().top());
            return command;
        }
        let id = self.field_id();
        let page = self.tab.is_some();
        let first = !self.started;
        self.started = true;
        if first && !theme::touch(ui.ctx()) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let focused = ui.memory(|m| m.has_focus(id)) && !egui::Popup::is_any_open(ui.ctx());
        let pressed = |key| focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let up = pressed(Key::ArrowUp);
        let down = pressed(Key::ArrowDown);
        let enter = pressed(Key::Enter);
        let clear = pressed(Key::Escape);
        if clear {
            if self.query.is_empty() {
                return Some(Command::Back);
            }
            self.query.clear();
        }
        let field = ui
            .add(
                theme::search_field(&mut self.query, "Search chats")
                    .id(id)
                    .margin(egui::Margin::symmetric(9, 7)),
            )
            .accessible_name("Search chats");
        theme::shade_rows(ui, ui.max_rect().top());
        if first && !theme::touch(ui.ctx()) {
            // The click on History counts as a click outside this new field.
            field.request_focus();
        }
        if field.has_focus() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                        ..Default::default()
                    },
                )
            });
        }

        let query = self.query.trim().to_lowercase();
        let compact = query.split_whitespace().collect::<String>();
        let len = compact.chars().count();
        // Only the display order puts pins first. Keep activity order intact
        // for auto-resume and history retrieval, and within each group.
        let results: Vec<_> = threads
            .iter()
            .filter(|t| t.pinned)
            .chain(threads.iter().filter(|t| !t.pinned))
            .filter(|t| {
                query.is_empty()
                    || fuzzy::rank(&t.title.to_lowercase(), &query, &compact, len, false).is_some()
            })
            .collect();
        if results.is_empty() {
            self.selected = None;
            ui.add_space(10.);
            ui.weak(if threads.is_empty() && page {
                "Start a new chat to see your conversations here."
            } else if threads.is_empty() {
                "Send a message to start your first chat."
            } else {
                "No matching chats"
            });
            theme::shade_rows(ui, ui.max_rect().top());
            return None;
        }
        let reset = field.changed() || clear;
        if reset || (first && results[0].pinned) {
            self.selected = None;
        } else if first {
            self.selected = current;
        }
        let mut index = results
            .iter()
            .position(|t| Some(t.id) == self.selected)
            .unwrap_or(0);
        if up {
            index = (index + results.len() - 1) % results.len();
        } else if down {
            index = (index + 1) % results.len();
        }
        let selected = results[index].id;
        self.selected = Some(selected);
        if enter && (!busy || current == Some(selected)) {
            return Some(Command::Open(selected));
        }
        let today = today(ui);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("chat-history")
            .min_scrolled_height(10.)
            .auto_shrink([false, false]);
        if first || reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        let mut command = None;
        scroll.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.;
            let mut previous = String::new();
            for t in results {
                let when = DateTime::from_timestamp_millis(t.updated_ms)
                    .map(|utc| utc.with_timezone(&Local));
                let heading = if t.pinned {
                    "Pinned".into()
                } else {
                    when.map_or_else(|| "Earlier".into(), |d| group(today, d.date_naive()))
                };
                if previous != heading {
                    ui.add_space(if previous.is_empty() { 6. } else { 12. });
                    ui.label(
                        RichText::new(&heading)
                            .font(theme::bold(if page { 14. } else { 12.5 }))
                            .color(theme::palette().muted),
                    );
                    previous = heading;
                }
                let highlight = t.id == selected;
                let stamp = when
                    .map(|d| {
                        let days = (today - d.date_naive()).num_days();
                        d.format(if days == 0 || (days == 1 && !t.pinned) {
                            "%H:%M"
                        } else if page && ui.available_width() > 440. {
                            "%-d %b, %H:%M"
                        } else {
                            "%-d %b"
                        })
                        .to_string()
                    })
                    .unwrap_or_default();
                ui.push_id(t.id, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.;
                    ui.horizontal(|ui| {
                        let active = current == Some(t.id);
                        let blocked = busy && !active;
                        let link = row(
                            ui,
                            t,
                            &stamp,
                            active,
                            highlight && field.has_focus(),
                            blocked,
                            page,
                        );
                        if highlight && (up || down || first) {
                            link.scroll_to_me(None);
                        }
                        if !blocked && link.clicked() {
                            command = Some(Command::Open(t.id));
                        }
                        let more =
                            dialog::touch_icon_button(ui, Icon::Ellipsis, "Chat actions", !busy);
                        if !busy {
                            let mut actions = |ui: &mut Ui| {
                                let (icon, label) = if t.pinned {
                                    (Icon::Glyph("pin-off"), "Unpin")
                                } else {
                                    (Icon::Glyph("pin"), "Pin")
                                };
                                if menu::action(ui, icon, label).clicked() {
                                    command = Some(Command::Pin(t.id, !t.pinned));
                                    ui.close();
                                }
                                if menu::action(ui, Icon::Pencil, "Rename").clicked() {
                                    self.edit = Some(Command::Rename(t.id, t.title.clone()));
                                    ui.close();
                                }
                                if menu::danger(ui, Icon::Trash2, "Delete chat…").clicked() {
                                    self.edit = Some(Command::Delete(t.id));
                                    ui.close();
                                }
                            };
                            menu::context(&link.union(more.clone())).show(&mut actions);
                            egui::Popup::menu(&more)
                                .style(menu::style)
                                .gap(4.)
                                .show(actions);
                        }
                    });
                });
            }
            theme::shade_rows(ui, ui.max_rect().top());
        });
        if self.edit.is_some() {
            self.started = false;
        }
        command
    }

    fn edit(&mut self, ui: &mut Ui, threads: &[ChatThread], busy: bool) -> Option<Command> {
        let mut cancel = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        ui.spacing_mut().item_spacing.y = 10.;
        let mut accept = false;
        let id = self.field_id();
        let deleting = match self.edit.as_mut()? {
            Command::Rename(_, title) => {
                dialog::section(ui, "Rename chat");
                let field = ui.add(
                    theme::search_field(title, "Chat title")
                        .id(id)
                        .char_limit(160)
                        .margin(egui::Margin::symmetric(9, 7)),
                );
                if !self.started {
                    field.request_focus();
                    self.started = true;
                }
                if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    accept = true;
                }
                false
            }
            Command::Delete(id) => {
                dialog::section(ui, "Delete chat?");
                if let Some(t) = threads.iter().find(|t| t.id == *id) {
                    ui.add(egui::Label::new(&t.title).truncate())
                        .on_hover_text(&t.title);
                }
                ui.weak("This permanently removes its messages and saved context.");
                true
            }
            _ => unreachable!(),
        };
        let valid = !busy
            && !matches!(&self.edit, Some(Command::Rename(_, value)) if value.trim().is_empty());
        ui.horizontal_wrapped(|ui| {
            cancel |= ui.button("Cancel").clicked();
            ui.add_enabled_ui(valid, |ui| {
                accept |= if deleting {
                    dialog::danger(ui, "Delete").clicked()
                } else {
                    dialog::primary(ui, "Save").clicked()
                };
            });
        });
        if cancel || (accept && valid) {
            self.started = false;
            let command = self.edit.take();
            if !cancel {
                return command;
            }
        }
        None
    }
}

fn row(
    ui: &mut Ui,
    chat: &ChatThread,
    stamp: &str,
    active: bool,
    selected: bool,
    busy: bool,
    page: bool,
) -> egui::Response {
    let (height, menu) = if theme::touch(ui.ctx()) {
        (dialog::TOUCH_SIZE, dialog::TOUCH_SIZE)
    } else {
        (32., dialog::ICON_BUTTON_SIZE)
    };
    let width = (ui.available_width() - menu - ui.spacing().item_spacing.x).max(1.);
    let sense = if busy {
        egui::Sense::hover()
    } else {
        egui::Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
    let response = response.accessible_name(format!("{}, {stamp}", chat.title));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if selected || response.has_focus() {
        ui.painter()
            .rect_filled(rect, 7., theme::palette().nav_selection);
    } else if response.hovered() && !busy {
        ui.painter().rect_filled(rect, 7., theme::palette().control);
    }
    let center = rect.center().y;
    if page {
        let icon = if chat.pinned {
            Icon::Glyph("pin")
        } else {
            Icon::MessageSquare
        };
        theme::icon(ui, icon, 16.)
            .tint(if active {
                theme::palette().accent
            } else {
                theme::palette().muted
            })
            .paint_at(
                ui,
                egui::Rect::from_center_size(rect.left_center() + vec2(18., 0.), vec2(16., 16.)),
            );
    } else if active {
        ui.painter().circle_filled(
            rect.left_center() + vec2(11., 0.),
            3.,
            theme::palette().accent,
        );
    }
    let date = ui.painter().text(
        rect.right_center() - vec2(7., 0.),
        egui::Align2::RIGHT_CENTER,
        stamp,
        FontId::proportional(12.),
        theme::palette().muted,
    );
    let left = rect.left() + if page { 36. } else { 21. };
    let mut job = egui::text::LayoutJob::simple_singleline(
        chat.title.clone(),
        FontId::proportional(if page { 15. } else { 14. }),
        theme::palette().ink,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((date.left() - left - 8.).max(1.));
    let title = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let clipped = title.elided;
    ui.painter().galley(
        egui::pos2(left, center - title.size().y / 2.),
        title,
        theme::palette().ink,
    );
    if busy {
        response.on_hover_text("Wait for the current response to finish")
    } else {
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if clipped {
            response.on_hover_text(&chat.title)
        } else {
            response
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Event;

    #[test]
    fn recency_uses_calendar_days_across_month_and_year_boundaries() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        for (days, expected) in [
            (0, "Today"),
            (1, "Yesterday"),
            (2, "Previous 7 days"),
            (7, "Previous 7 days"),
            (8, "Previous 30 days"),
            (30, "Previous 30 days"),
            (31, "December 2025"),
            (32, "November 2025"),
        ] {
            assert_eq!(group(today, today - chrono::Duration::days(days)), expected);
        }
    }

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            modifiers: Modifiers::NONE,
            repeat: false,
        }
    }

    fn threads() -> [ChatThread; 3] {
        ["Winter projects", "Winter plans", "Summer recipes"].map(|name| ChatThread {
            id: Id::new_v4(),
            title: name.into(),
            updated_ms: 1_780_000_000_000,
            pinned: false,
        })
    }

    #[test]
    fn pins_keep_recency_order_and_keyboard_navigation_matches_filtered_rows() {
        for page in [false, true] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut threads = threads();
            threads[1].pinned = true;
            threads[2].pinned = true;
            let mut list = if page {
                List::page(Id::new_v4(), true)
            } else {
                List::default()
            };
            let mut frame = |events| {
                let mut result = None;
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1150., 660.),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(if page { 760. } else { 290. });
                        result = list
                            .show(ui, &threads, Some(threads[0].id), false)
                            .or(result.take());
                    },
                )
                .drop_without_applying_deltas();
                result
            };
            frame(vec![]);
            let open = |idx: usize| Some(Command::Open(threads[idx].id));
            assert_eq!(frame(vec![key(Key::Enter)]), open(1));
            for idx in [2, 0, 1] {
                frame(vec![key(Key::ArrowDown)]);
                assert_eq!(frame(vec![key(Key::Enter)]), open(idx));
            }
            frame(vec![Event::Text("winter".into())]);
            assert_eq!(frame(vec![key(Key::Enter)]), open(1));
            frame(vec![key(Key::ArrowUp)]);
            assert_eq!(frame(vec![key(Key::Enter)]), open(0));
            frame(vec![key(Key::ArrowDown)]);
            assert_eq!(frame(vec![key(Key::Enter)]), open(1));
        }
    }

    #[test]
    fn right_click_and_ellipsis_use_the_same_actions_in_both_layouts() {
        use egui::{PointerButton, Pos2, RawInput, Rect, pos2};
        for page in [true, false] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.enable_accesskit();
            let mut list = if page {
                List::page(Id::new_v4(), true)
            } else {
                List::default()
            };
            let mut threads = threads();
            let mut frame = |threads: &[ChatThread], events, busy| {
                let mut command = None;
                let out = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 640.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(if page { 760. } else { 292. });
                        command = list.show(ui, threads, None, busy).or(command.take());
                    },
                );
                let controls = out
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .filter_map(|(_, node)| {
                        let b = node.bounds()?;
                        Some((
                            node.label()?.to_owned(),
                            pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32),
                        ))
                    })
                    .collect::<Vec<_>>();
                out.drop_without_applying_deltas();
                (command, controls)
            };
            let click = |pos, button, pressed| {
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]
            };
            for (pinned, button, action) in [
                (false, PointerButton::Secondary, "Pin"),
                (true, PointerButton::Primary, "Unpin"),
            ] {
                threads[0].pinned = pinned;
                frame(&threads, vec![], false);
                let (_, rows) = frame(&threads, vec![], false);
                let mut more = rows
                    .iter()
                    .filter(|(name, _)| name == "Chat actions")
                    .map(|(_, p)| *p)
                    .collect::<Vec<_>>();
                more.sort_by(|a, b| a.y.total_cmp(&b.y));
                assert_eq!(more.len(), 3);
                assert!((more[2].y - more[1].y - 33.).abs() < 1.);
                let pos = if button == PointerButton::Primary {
                    more[0]
                } else {
                    pos2(50., more[0].y)
                };
                for busy in [true, false] {
                    frame(&threads, vec![Event::PointerMoved(pos)], busy);
                    for pressed in [true, false] {
                        assert_eq!(frame(&threads, click(pos, button, pressed), busy).0, None);
                    }
                    assert_eq!(egui::Popup::is_any_open(&ctx), !busy);
                }
                frame(&threads, vec![], false);
                let (_, popup) = frame(&threads, vec![], false);
                let find = |text: &str| popup.iter().find(|(s, _)| s == text).unwrap().1;
                let pin = find(action);
                assert!(pin.y < find("Rename").y && find("Rename").y < find("Delete chat…").y);
                frame(&threads, click(pin, PointerButton::Primary, true), false);
                assert_eq!(
                    frame(&threads, click(pin, PointerButton::Primary, false), false).0,
                    Some(Command::Pin(threads[0].id, !pinned))
                );
            }
        }
    }

    #[test]
    fn history_filters_and_navigates_by_key_but_cannot_switch_while_busy() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let threads = threads();
        let mut list = List::default();
        let mut frame = |events, busy| {
            let mut result = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(1100., 600.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(268.);
                    result = list
                        .show(ui, &threads, Some(threads[2].id), busy)
                        .or(result.take());
                },
            )
            .drop_without_applying_deltas();
            result
        };
        frame(vec![], false);
        frame(vec![Event::Text("wp".into())], false);
        frame(vec![key(Key::ArrowDown)], false);
        assert_eq!(frame(vec![key(Key::Enter)], true), None);
        assert_eq!(
            frame(vec![key(Key::Enter)], false),
            Some(Command::Open(threads[1].id))
        );
        frame(vec![key(Key::ArrowUp)], false);
        assert_eq!(
            frame(vec![key(Key::Enter)], false),
            Some(Command::Open(threads[0].id))
        );
        assert_eq!(frame(vec![key(Key::Escape)], false), None);
        assert_eq!(frame(vec![key(Key::Escape)], false), Some(Command::Back));
    }

    #[test]
    fn long_titles_and_inline_actions_fit_a_narrow_touch_sidebar() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut threads = threads();
        let first = &mut threads[0];
        first.title = "Multilingual · 你好 · Здравствуйте ".repeat(8);
        let actions = [
            None,
            Some(Command::Rename(first.id, first.title.clone())),
            Some(Command::Delete(first.id)),
        ];
        for edit in actions {
            let mut list = List {
                edit,
                ..Default::default()
            };
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(218., 478.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    assert_eq!(list.show(ui, &threads, Some(threads[0].id), false), None);
                    assert!(
                        ui.min_rect().width() <= 219.,
                        "history overflowed: {:?}",
                        ui.min_rect()
                    );
                },
            )
            .drop_without_applying_deltas();
        }
    }
}
