//! Calendar browsing has no side effects. Only opening a day creates a page.
use super::*;
use chrono::{Datelike, Local, Months, NaiveDate, TimeDelta};
use egui::{Color32, Label, ScrollArea, vec2};

pub(super) struct Journal {
    selected: NaiveDate,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            selected: Local::now().date_naive(),
        }
    }
}

impl Journal {
    fn keyboard(&mut self, ui: &Ui) -> bool {
        if egui::Popup::is_any_open(ui.ctx()) {
            return false;
        }
        ui.input_mut(|input| {
            for (key, days) in [
                (Key::ArrowLeft, -1),
                (Key::ArrowRight, 1),
                (Key::ArrowUp, -7),
                (Key::ArrowDown, 7),
            ] {
                if input.consume_key(Modifiers::NONE, key)
                    && let Some(day) = self.selected.checked_add_signed(TimeDelta::days(days))
                {
                    self.selected = day;
                }
            }
            if input.consume_key(Modifiers::NONE, Key::PageUp)
                && let Some(day) = self.selected.checked_sub_months(Months::new(1))
            {
                self.selected = day;
            }
            if input.consume_key(Modifiers::NONE, Key::PageDown)
                && let Some(day) = self.selected.checked_add_months(Months::new(1))
            {
                self.selected = day;
            }
            input.consume_key(Modifiers::NONE, Key::Enter)
        })
    }

    fn month(&mut self, ui: &mut Ui, w: &Workspace) -> bool {
        let compact = ui.ctx().content_rect().height() < 490.;
        let inset = if ui.available_width() < 360. { 5 } else { 13 };
        egui::Frame::new()
            .fill(theme::palette().inspector)
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(inset, if compact { 5 } else { 13 }))
            .show(ui, |ui| self.calendar(ui, w, compact))
            .inner
    }

    fn calendar(&mut self, ui: &mut Ui, w: &Workspace, compact: bool) -> bool {
        let touch = theme::touch(ui.ctx());
        let height = if touch {
            dialog::TOUCH_SIZE
        } else if compact {
            24.
        } else {
            34.
        };
        let today = Local::now().date_naive();
        let mut enter = self.keyboard(ui);
        ui.horizontal(|ui| {
            if touch {
                ui.spacing_mut().item_spacing.x = 3.;
            }
            let month = if ui.available_width() < 292. {
                "%b %Y"
            } else {
                "%B %Y"
            };
            ui.label(RichText::new(self.selected.format(month).to_string()).font(bold(15.)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let prev = self.selected.checked_sub_months(Months::new(1));
                let next = self.selected.checked_add_months(Months::new(1));
                if dialog::touch_icon_button(ui, Icon::ChevronRight, "Next month", next.is_some())
                    .clicked()
                    && let Some(date) = next
                {
                    self.selected = date;
                }
                if dialog::touch_icon_button(
                    ui,
                    Icon::ChevronLeft,
                    "Previous month",
                    prev.is_some(),
                )
                .clicked()
                    && let Some(date) = prev
                {
                    self.selected = date;
                }
                if ui.button("Today").clicked() {
                    self.selected = today;
                }
            });
        });
        ui.add_space(3.);
        let first = self.selected.with_day(1).unwrap();
        let offset = i64::from(first.weekday().num_days_from_monday());
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(3., if compact { 2. } else { 3. });
            ui.spacing_mut().button_padding = vec2(1., 1.);
            ui.spacing_mut().interact_size.y = 20.;
            let width = (ui.available_width() - 18.) / 7.;
            ui.horizontal(|ui| {
                for name in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
                    ui.add_sized(
                        [width, 20.],
                        Label::new(RichText::new(name).size(12.).color(theme::palette().muted))
                            .selectable(false),
                    );
                }
            });
            for week in 0..6 {
                ui.horizontal(|ui| {
                    for day in 0..7 {
                        let diff = TimeDelta::days(week * 7 + day - offset);
                        let Some(date) = first.checked_add_signed(diff) else {
                            ui.allocate_space(vec2(width, height));
                            continue;
                        };
                        let selected = date == self.selected;
                        let color = if selected {
                            theme::palette().on_primary
                        } else if date == today {
                            theme::palette().accent
                        } else if date.month() != first.month() {
                            theme::palette().muted.gamma_multiply(0.65)
                        } else {
                            theme::palette().ink
                        };
                        let existing = w
                            .library
                            .journal
                            .days
                            .get(&date)
                            .filter(|id| !w.is_hidden(**id));
                        let label = RichText::new(date.day().to_string()).size(14.).color(color);
                        let mut button = Button::new(label)
                            .corner_radius(8)
                            .frame_when_inactive(false);
                        if selected {
                            button = button
                                .fill(theme::palette().primary)
                                .frame_when_inactive(true);
                        } else if date == today {
                            button = button.fill(theme::palette().tint).frame_when_inactive(true);
                        }
                        let response = ui
                            .add_sized([width, height], button)
                            .accessible_name(date.to_string())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if let Some(&note) = existing {
                            let dot = if compact && width >= 36. {
                                response.rect.right_center() - vec2(5., 0.)
                            } else {
                                response.rect.center_bottom() - vec2(0., 4.)
                            };
                            ui.painter().circle_filled(
                                dot,
                                2.,
                                if selected {
                                    theme::palette().on_primary
                                } else {
                                    theme::palette().accent
                                },
                            );
                            response.clone().on_hover_text(w.item_name(note));
                        }
                        if response.clicked() {
                            self.selected = date;
                            enter |= selected && response.double_clicked();
                        }
                    }
                });
            }
        });
        enter
    }

    fn details(&self, ui: &mut Ui, w: &mut Workspace, wide: bool) -> (bool, bool) {
        let notes = &w.library.journal;
        let current = notes.days.get(&self.selected).copied();
        let trash = current.or(notes.folder).is_some_and(|id| w.is_hidden(id));
        let action = if trash {
            "Open Trash"
        } else if current.is_some() {
            "Open note"
        } else {
            "Create note"
        };
        let date = self.selected;
        let full_date = date.format("%A, %B %-d, %Y").to_string();
        let name = current
            .map(|id| w.item_name(id))
            .filter(|name| *name != full_date);
        if wide {
            let start = ui.cursor().top();
            ui.add_space(3.);
            let today = date == Local::now().date_naive();
            let day = date
                .format(if today { "Today · %A" } else { "%A" })
                .to_string();
            ui.label(RichText::new(day).size(14.).color(if today {
                theme::palette().accent
            } else {
                theme::palette().muted
            }));
            ui.label(RichText::new(date.format("%B %-d").to_string()).font(bold(23.)));
            ui.add_space(5.);
            if !trash && let Some(page) = current.and_then(|id| w.pages.get(&id)) {
                if let Some(name) = name {
                    ui.add(Label::new(RichText::new(name).font(bold(14.))).truncate())
                        .on_hover_text(name);
                }
                let mut lines = 0;
                for block in page
                    .blocks
                    .iter()
                    .filter(|block| !block.text.is_empty())
                    .take(if name.is_some() { 2 } else { 3 })
                {
                    let text = block.text.plain();
                    let first = text.lines().next().unwrap_or_default();
                    if first.trim().is_empty() {
                        continue;
                    }
                    ui.add(
                        Label::new(
                            RichText::new(first)
                                .color(theme::palette().nav_text)
                                .size(13.5),
                        )
                        .truncate(),
                    );
                    lines += 1;
                }
                if lines == 0 && name.is_none() {
                    settings::hint(ui, "Empty note");
                }
            } else if !trash {
                settings::hint(ui, "No note for this day yet.");
            }
            ui.add_space((start + 194. - ui.cursor().top()).max(0.));
        } else {
            let summary = if trash {
                "In Trash".to_owned()
            } else {
                name.map(str::to_owned)
                    .unwrap_or_else(|| date.format("%A, %B %-d").to_string())
            };
            if !trash {
                ui.horizontal(|ui| {
                    dialog::section(ui, "Template");
                    template(ui, w);
                });
            }
            let confirm = ui
                .allocate_ui_with_layout(
                    vec2(ui.available_width(), 30.),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        let go = dialog::primary(ui, action).clicked();
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(RichText::new(&summary).font(bold(14.))).truncate())
                                .on_hover_text(full_date);
                        });
                        go
                    },
                )
                .inner;
            return (confirm, trash);
        }
        if trash {
            settings::hint(
                ui,
                if current.is_some() {
                    "Restore this note from Trash to open it."
                } else {
                    "Restore your journal from Trash to create notes."
                },
            );
        } else {
            dialog::section(ui, "Template for new notes");
            template(ui, w);
        }
        ui.add_space(4.);
        let button = Button::new((
            egui::Atom::grow(),
            RichText::new(action)
                .color(theme::palette().on_primary)
                .font(bold(14.)),
            egui::Atom::grow(),
        ))
        .fill(theme::palette().primary)
        .min_size(vec2(ui.available_width(), 35.));
        (ui.add(button).clicked(), trash)
    }
}

fn template(ui: &mut Ui, workspace: &mut Workspace) {
    let mut pattern = workspace.library.journal.pattern;
    let choices = workspace.journal_templates();
    let name = choices
        .iter()
        .find(|p| p.0 == pattern)
        .map_or("Daily journal", |p| p.1);
    menu::combo("daily-template")
        .width(ui.available_width())
        .truncate()
        .selected_text(name)
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            for (i, (choice, name)) in choices.into_iter().enumerate() {
                if i == crate::model::Pattern::BUILT_INS.len() {
                    ui.separator();
                }
                menu::choose(ui, &mut pattern, choice, name);
            }
        })
        .response
        .on_hover_text(
            "Save a page as a template to add it here. Use {{date}} or {{weekday}} in its text.",
        );
    workspace.library.journal.pattern = pattern;
}

impl Notebook {
    pub(super) fn open_today(&mut self) {
        self.open_day(Local::now().date_naive());
    }

    fn open_day(&mut self, date: NaiveDate) {
        let new = !self.workspace.library.journal.days.contains_key(&date);
        match self.workspace.daily_note(date) {
            Ok(id) => {
                self.navigate(Route::Page(id));
                if new
                    && let Some(page) = self.workspace.pages.get_mut(&id)
                    && let Some(block) = page.blocks.iter().find(|block| {
                        matches!(
                            block.kind,
                            BlockKind::Checklist { .. } | BlockKind::Paragraph
                        ) && block.text.is_empty()
                    })
                {
                    let target = block.id;
                    self.tabs.current_mut().reveal_block(page, target);
                }
            }
            Err(error) => {
                self.status = Some(Notice::error(
                    "Couldn’t open daily note",
                    format!("{error:#}"),
                ))
            }
        }
    }

    pub(super) fn show_journal(&mut self, ctx: &egui::Context) {
        let Some(mut journal) = self.journal.take() else {
            return;
        };
        let mut open = true;
        let mut confirm = false;
        let mut trash = false;
        let modal = egui::Modal::new(egui::Id::unique("daily-notes"))
            .frame(dialog::adaptive_frame(ctx))
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                let available = dialog::adaptive_available(ctx);
                let wide = available.x >= 600.;
                ui.set_width(if wide {
                    available.x.min(664.)
                } else {
                    available.x.clamp(228., 396.)
                });
                ui.set_max_height(available.y.max(166.));
                dialog::adaptive_form_style(ui);
                dialog::heading(
                    ui,
                    "Daily notes",
                    theme::icon(ui, Icon::Calendar, 19.).tint(theme::palette().accent),
                    &mut open,
                );
                ui.add_space(5.);
                ScrollArea::vertical()
                    .max_height(ui.available_height().max(100.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if wide {
                            ui.horizontal_top(|ui| {
                                ui.allocate_ui_with_layout(
                                    vec2(348., 0.),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        confirm = journal.month(ui, &self.workspace);
                                    },
                                );
                                ui.add_space(14.);
                                ui.vertical(|ui| {
                                    let (go, hidden) =
                                        journal.details(ui, &mut self.workspace, true);
                                    confirm |= go;
                                    trash = hidden;
                                });
                            });
                        } else {
                            confirm = journal.month(ui, &self.workspace);
                            ui.add_space(3.);
                            let (go, hidden) = journal.details(ui, &mut self.workspace, false);
                            confirm |= go;
                            trash = hidden;
                        }
                    });
            });
        if !open || modal.should_close() {
            return;
        }
        if !confirm {
            self.journal = Some(journal);
        } else if trash {
            self.navigate(Route::Trash);
        } else {
            self.open_day(journal.selected);
        }
    }
}

#[test]
fn daily_notes_fit_portrait_and_landscape_without_changing_the_date() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("calendar.sqlite3"), None, false)?;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let selected = NaiveDate::from_ymd_opt(2026, 9, 30).unwrap();
    app.journal = Some(Journal { selected });
    for size in [vec2(320., 568.), vec2(390., 844.), vec2(844., 390.)] {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for _ in 0..3 {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |_| app.show_journal(&ctx),
            )
            .drop_without_applying_deltas();
        }
        let bounds = ctx
            .memory(|m| m.area_rect(m.top_modal_layer().unwrap().id))
            .unwrap();
        assert!(screen.contains_rect(bounds), "{screen:?}: {bounds:?}");
        assert_eq!(app.journal.as_ref().unwrap().selected, selected);
    }
    Ok(())
}

#[test]
fn calendar_navigation_and_escape_leave_pages_unchanged_until_open() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = Notebook::open(&dir.path().join("notes.sqlite3"), None, false)?;
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let frame = |app: &mut Notebook, key: Option<Key>| {
        let events = key
            .into_iter()
            .map(|key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .collect();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(600., 600.),
                )),
                events,
                ..Default::default()
            },
            |_| app.show_journal(&ctx),
        )
        .drop_without_applying_deltas();
    };
    let before = app.workspace.clone();
    let leap = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
    app.journal = Some(Journal { selected: leap });
    frame(&mut app, None);
    frame(&mut app, Some(Key::ArrowRight));
    assert_eq!(
        app.journal.as_ref().unwrap().selected,
        leap.succ_opt().unwrap()
    );
    frame(&mut app, Some(Key::Escape));
    assert!(app.journal.is_none());
    assert_eq!(app.workspace, before);
    app.journal = Some(Journal { selected: leap });
    frame(&mut app, None);
    frame(&mut app, Some(Key::Enter));
    assert!(app.journal.is_none());
    let note = app.workspace.library.journal.days[&leap];
    assert_eq!(app.route(), Route::Page(note));
    assert_eq!(
        app.tabs.current().editor.selection().unwrap().focus.block,
        app.workspace.pages[&note].blocks[1].id
    );
    Ok(())
}
