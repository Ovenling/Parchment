//! Inline searches share Ctrl+K's query engine and workspace indexes. Each
//! block has independent PDF selection and worker tickets, so rendering two
//! searches never changes which attachments the dialog is scanning.
use super::*;
use crate::widgets::Event;

pub(crate) struct Inline<'a> {
    pub(in crate::app) store: &'a Store,
    pub(in crate::app) cache: &'a mut Cache,
}

#[derive(Default)]
pub(super) struct Results {
    raw: String,
    day: chrono::NaiveDate,
    last_frame: u64,
    text: String,
    pub(super) rows: Vec<Row>,
    pdf: pdf::Index,
    reading: bool,
    pub(super) error: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Selection {
    row: Row,
    text: String,
    destination: Option<menu::PageOpen>,
}

impl Notebook {
    pub(in crate::app) fn open_query_hit(&mut self, ctx: &egui::Context, selection: Selection) {
        if self.workspace.is_hidden(selection.row.hit.page) {
            return;
        }
        if selection.row.pdf.is_some() {
            self.pdf_index.prepare(&self.workspace);
        }
        self.open_result(ctx, &selection.row, &selection.text, selection.destination);
    }
}

impl Cache {
    /// Release even the last search's PDF tickets on leaving its page.
    pub(in crate::app) fn finish_queries(&mut self, ctx: &egui::Context) {
        if !self.blocks.is_empty() {
            let current = ctx.cumulative_frame_nr();
            self.blocks.retain(|_, result| result.last_frame == current);
        }
    }
}

impl Inline<'_> {
    pub(super) fn results(
        &mut self,
        ctx: &egui::Context,
        w: &Workspace,
        id: Id,
        raw: &str,
    ) -> &Results {
        let today = chrono::Local::now().date_naive();
        let frame = ctx.cumulative_frame_nr();
        let mut state = self.cache.blocks.remove(&id).unwrap_or_default();
        state.last_frame = frame;
        let changed = state.raw != raw || state.day != today;
        if changed || state.reading && state.pdf.refresh(ctx) {
            if changed {
                state.raw = raw.to_owned();
                state.day = today;
                state.pdf = Default::default();
            }
            state.reading = false;
            state.error = None;
            state.rows = match query::Query::parse(raw).and_then(|query| {
                state.text.clone_from(&query.text);
                self.cache.execute(
                    ctx,
                    w,
                    self.store,
                    &query,
                    &mut state.pdf,
                    &mut state.reading,
                )
            }) {
                Ok(mut rows) => {
                    rows.retain(|row| row.hit.block != Some(id) && !w.is_hidden(row.hit.page));
                    rows
                }
                Err(e) => {
                    state.error = Some(e.to_string());
                    Vec::new()
                }
            };
        }
        self.cache.blocks.entry(id).or_insert(state)
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        w: &Workspace,
        id: Id,
        raw: &str,
        locked: bool,
    ) -> Option<Event> {
        if raw.trim().is_empty() {
            ui.weak("Enter text, a filter or a search expression.");
            return None;
        }
        let state = self.results(ui.ctx(), w, id, raw);
        if let Some(error) = &state.error {
            ui.colored_label(theme::palette().danger, error);
            return None;
        }
        if let Some(status) = state.pdf.status() {
            ui.weak(status);
        }
        if state.rows.is_empty() && !state.pdf.reading() {
            ui.weak("No matches.");
        }
        let mut event = None;
        egui::ScrollArea::vertical()
            .id_salt("workspace-results")
            .max_height(310.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                for row in &state.rows {
                    let Some(page) = w.pages.get(&row.hit.page) else {
                        continue;
                    };
                    ui.push_id(row.key(), |ui| {
                        ui.horizontal_top(|ui| {
                            if let Some(block) =
                                row.hit.block.and_then(|id| page.find_block(|b| b.id == id))
                                && let BlockKind::Checklist { mut checked } = block.kind
                            {
                                let toggle = ui
                                    .allocate_ui_with_layout(
                                        vec2(
                                            ui.spacing().interact_size.y,
                                            result_height(&row.hit) - 2. * RESULT_TITLE_RISE,
                                        ),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            if locked || page.locked {
                                                ui.disable();
                                            }
                                            theme::checkbox(ui, &mut checked)
                                        },
                                    )
                                    .inner;
                                if toggle.changed() {
                                    event = Some(Event::Check(page.id, block.id));
                                }
                            }
                            let response = search_row(ui, w, &row.hit, false);
                            let destination = menu::page_shortcut(&response);
                            if response.clicked() || destination.is_some() {
                                event = Some(Event::Search(Box::new(Selection {
                                    row: row.clone(),
                                    text: row.matched.clone().unwrap_or_else(|| state.text.clone()),
                                    destination,
                                })));
                            }
                        });
                    });
                }
            });
        event
    }
}
