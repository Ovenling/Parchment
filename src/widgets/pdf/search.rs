//! PDF search drives a view-local page number. The attachment and the PDF
//! block's notes remain unchanged when readers follow a result or find text.
use super::*;
use crate::dialog;
use egui::{Key, Modifiers};

#[derive(Clone, Default)]
pub(super) struct Find {
    query: String,
    focus: bool,
    first: bool,
}

#[derive(Clone, Default)]
struct Jump {
    page: usize,
    query: String,
}

fn key(block: crate::model::Id) -> Id {
    Id::unique(("find-in-pdf", block))
}

pub(crate) fn reveal(ctx: &egui::Context, block: crate::model::Id, number: usize, query: &str) {
    ctx.data_mut(|d| {
        d.insert_temp(
            key(block),
            Jump {
                page: number,
                query: query.to_owned(),
            },
        )
    });
}

type Matches = Arc<Vec<text::Row>>;

impl Find {
    fn results(&self, ui: &Ui, file: &Attachment) -> Result<Option<Matches>, String> {
        if self.query.trim().is_empty() {
            return Ok(None);
        }
        type Tickets = FramePublisher<usize, Arc<text::Request>>;
        type Results = FramePublisher<Id, Matches>;
        let pointer = file.bytes.identity();
        let Some(request) = text::request(ui.ctx(), &file.bytes) else {
            return Ok(None);
        };
        ui.memory_mut(|m| m.caches.cache::<Tickets>().set(pointer, request.clone()));
        let Some(result) = request.result.get() else {
            return Ok(None);
        };
        let pages = result.as_ref().map_err(Clone::clone)?;
        let id = Id::unique(("pdf-matches", pointer, &self.query));
        let prior = ui.memory_mut(|m| m.caches.cache::<Results>().get(&id).cloned());
        let rows = match prior {
            Some(rows) => rows,
            None => Arc::new(
                pages
                    .find(&self.query, usize::MAX)
                    .map_err(|e| e.to_string())?,
            ),
        };
        ui.memory_mut(|m| m.caches.cache::<Results>().set(id, rows.clone()));
        Ok(Some(rows))
    }

    fn row(&mut self, ui: &mut Ui, file: &Attachment, page: &mut usize, embedded: bool) -> bool {
        let field_id = ui.make_persistent_id("pdf-query");
        let mut backwards = None;
        let mut close = false;
        let mut message = None;
        let opening = std::mem::take(&mut self.focus);
        if opening {
            ui.memory_mut(|m| m.request_focus(field_id));
        }
        if ui.memory(|m| m.has_focus(field_id)) {
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::SHIFT, Key::Enter) {
                    backwards = Some(true);
                } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                    backwards = Some(false);
                }
                if embedded {
                    close = i.consume_key(Modifiers::NONE, Key::Escape);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            let room = ui.available_width();
            let wide = room >= 280.;
            let reserve = if embedded { 95. } else { 64. } + if wide { 75. } else { 0. };
            let field = ui
                .add(
                    theme::search_field_size(&mut self.query, "Find in PDF", 13.5)
                        .id(field_id)
                        .desired_width((room - reserve).max(24.)),
                )
                .accessible_name("Find in PDF");
            // The click on the toolbar is outside the field. TextEdit may
            // surrender focus while processing it during the opening pass.
            if opening {
                field.request_focus();
            }
            if embedded {
                crate::editor::block_field(&field);
            }
            if field.changed() {
                self.first = true;
            }
            let matches = self.results(ui, file);
            let rows = matches
                .as_ref()
                .ok()
                .and_then(|v| v.as_deref())
                .map_or(&[][..], Vec::as_slice);
            if self.first
                && let Some(row) = rows.first()
            {
                *page = row.number;
                self.first = false;
            }
            if wide {
                let label = match rows.binary_search_by_key(page, |r| r.number) {
                    Ok(i) => format!("{} / {}", i + 1, rows.len()),
                    Err(_) => format!("{} pages", rows.len()),
                };
                ui.add_sized(
                    [70., 24.],
                    egui::Label::new(
                        RichText::new(label)
                            .size(12.5)
                            .color(theme::palette().muted),
                    )
                    .truncate(),
                );
            }
            for (previous, icon, label) in [
                (true, Icon::ArrowUp, "Previous matching page"),
                (false, Icon::ArrowDown, "Next matching page"),
            ] {
                if tool(ui, icon, label, false, !rows.is_empty()).clicked() {
                    backwards = Some(previous);
                    field.request_focus();
                }
            }
            if embedded && tool(ui, Icon::X, "Close PDF search", false, true).clicked() {
                close = true;
            }
            if let Some(back) = backwards
                && !rows.is_empty()
            {
                let index = if back {
                    rows.partition_point(|r| r.number < *page)
                        .checked_sub(1)
                        .unwrap_or(rows.len() - 1)
                } else {
                    rows.partition_point(|r| r.number <= *page) % rows.len()
                };
                *page = rows[index].number;
            }
            message = match &matches {
                Err(error) => Some(error.clone()),
                Ok(None) if !self.query.trim().is_empty() => Some("Reading PDF text…".into()),
                Ok(Some(rows)) if rows.is_empty() => Some("No matching pages".into()),
                Ok(Some(_)) => rows
                    .binary_search_by_key(page, |r| r.number)
                    .ok()
                    .map(|i| rows[i].snippet.clone()),
                _ => None,
            };
        });
        if let Some(message) = message {
            ui.add(
                egui::Label::new(
                    RichText::new(&message)
                        .size(13.)
                        .color(theme::palette().muted),
                )
                .truncate(),
            )
            .on_hover_text(message);
        }
        close
    }
}

impl Position {
    pub(super) fn receive_search(&mut self, ctx: &egui::Context, block: crate::model::Id) {
        if let Some(jump) = ctx.data_mut(|d| d.remove_temp::<Jump>(key(block))) {
            self.page = jump.page;
            self.marking = false;
            self.find = (!jump.query.is_empty()).then_some(Find {
                query: jump.query,
                ..Default::default()
            });
        }
    }

    pub(super) fn toggle_find(&mut self) {
        if self.find.take().is_none() {
            self.find = Some(Find {
                focus: true,
                ..Default::default()
            });
        }
    }

    pub(super) fn find_bar(&mut self, ui: &mut Ui, file: &Attachment, embedded: bool) {
        if let Some(find) = &mut self.find
            && find.row(ui, file, &mut self.page, embedded)
        {
            self.find = None;
        }
    }
}

/// Read-only PDF preview for file properties and ordinary file blocks. Uses
/// the same renderer and text index without converting the attachment.
pub(crate) struct Preview {
    file: Arc<Attachment>,
    position: Position,
    opening: bool,
}

impl Preview {
    pub(crate) fn new(file: Arc<Attachment>, number: usize, query: &str) -> Self {
        Self {
            file,
            position: Position {
                page: number,
                find: Some(Find {
                    query: query.into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            opening: true,
        }
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) -> bool {
        if std::mem::take(&mut self.opening) {
            ctx.request_repaint();
            return true;
        }
        let available = dialog::available(ctx);
        let mut open = true;
        let response = egui::Modal::new(Id::unique("search-pdf-preview"))
            .frame(dialog::frame())
            .backdrop_color(Color32::from_black_alpha(155))
            .show(ctx, |ui| {
                ui.set_width(available.x.clamp(195., 856.));
                ui.set_max_height(available.y.clamp(190., 900.));
                dialog::form_style(ui);
                ui.horizontal(|ui| {
                    ui.add(theme::icon(ui, Icon::FileText, 16.).tint(theme::palette().accent));
                    let width = (ui.available_width() - 38.).max(10.);
                    ui.add_sized(
                        [width, 28.],
                        egui::Label::new(RichText::new(&self.file.name).font(theme::bold(15.)))
                            .truncate(),
                    )
                    .on_hover_text(&self.file.name);
                    if dialog::icon_button(ui, Icon::X, "Close PDF preview", true).clicked() {
                        open = false;
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    self.position.navigation(ui);
                    self.position.zoom_controls(ui);
                });
                self.position.find_bar(ui, &self.file, false);
                let height = ui.available_height().max(65.);
                State::default().viewport(ui, &self.file, &mut self.position, height);
            });
        open && !response.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_find_accepts_the_first_keystroke_without_a_second_click() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::configure(&ctx);
        let file = Arc::new(Attachment {
            name: "Recipe.pdf".into(),
            bytes: (&b"%PDF-fixture"[..]).into(),
        });
        let mut view = Position::default();
        let mut frame = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(620.);
                    view.toolbar(ui, &file, false);
                    view.find_bar(ui, &file, true);
                },
            );
            let button = output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    if node.label() != Some("Find in PDF") {
                        return None;
                    }
                    let rect = node.bounds()?;
                    Some(egui::pos2(rect.x0 as f32 + 10., rect.y0 as f32 + 10.))
                });
            output.drop_without_applying_deltas();
            button
        };
        let pos = frame(vec![]).unwrap();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), press(true)]);
        frame(vec![press(false)]);
        frame(vec![egui::Event::Text("m".into())]);
        assert_eq!(view.find.unwrap().query, "m");
    }

    #[test]
    fn requested_page_survives_the_first_toolbar_before_rasterization() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let block = crate::model::new_id();
        reveal(&ctx, block, 19, "winter");
        let mut position = Position::default();
        position.receive_search(&ctx, crate::model::new_id());
        assert_eq!(position.page, 1);
        position.receive_search(&ctx, block);
        ctx.run_ui(Default::default(), |ui| position.navigation(ui))
            .drop_without_applying_deltas();
        assert_eq!(position.page, 19);
        assert_eq!(position.find.as_ref().unwrap().query, "winter");
        position.page = 21;
        position.receive_search(&ctx, block);
        assert_eq!(position.page, 21);
    }
}
