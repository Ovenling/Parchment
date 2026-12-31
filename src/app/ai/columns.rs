//! Generate all reuses the single-request queue and its per-cell stale check.
//! Resolve source text at the start of each job, not when clicking the column.
use super::*;
use crate::database::PropertyKind;
use egui::{Align2, Area, Order, vec2};

#[derive(Clone, Default)]
pub(super) struct Batch {
    db: Id,
    field: Id,
    label: String,
    total: usize,
    failed: usize,
    skipped: usize,
    pending: HashSet<egui::Id>,
    cancel: bool,
}

fn begin(ctx: &egui::Context, db: Id, field: Id) {
    with_bus(ctx, |b| {
        if b.enabled && b.batch.is_none() {
            b.batch = Some(Batch {
                db,
                field,
                ..Default::default()
            });
        }
    });
    ctx.request_repaint();
}
fn cancel(ctx: &egui::Context) {
    with_bus(ctx, |b| {
        if let Some(batch) = b.batch.as_mut() {
            batch.cancel = true;
        }
    });
    ctx.request_repaint();
}

pub(crate) fn column_button(ui: &mut Ui, db: Id, field: Id) {
    let ctx = ui.ctx();
    let (active, has_batch, same) = with_bus(ctx, |b| {
        (
            b.enabled,
            b.batch.is_some(),
            b.batch
                .as_ref()
                .is_some_and(|x| x.db == db && x.field == field),
        )
    });
    if !active {
        return;
    }
    let (label, icon) = if same {
        ("Stop generating", "square")
    } else {
        ("Generate all", "sparkles")
    };
    let btn = Button::new((
        theme::icon(ui, Icon::Glyph(icon), 15.).tint(theme::palette().accent),
        RichText::new(label).color(theme::palette().accent),
    ))
    .gap(6.)
    .frame_when_inactive(false);
    let button=ui.add_enabled(!has_batch||same,btn).on_hover_text(if same{"Keep completed summaries and cancel remaining requests."}else{"Generate one summary at a time for every unlocked record, including filtered-out records. Existing summaries are replaced on success."});
    if button.clicked() {
        if same {
            cancel(ui.ctx());
        } else {
            begin(ui.ctx(), db, field);
        }
    }
}

impl Notebook {
    pub(super) fn prepare_column(&mut self, ctx: &egui::Context) {
        let request = with_bus(ctx, |b| {
            let batch = b.batch.as_ref()?;
            (batch.cancel || batch.total == 0).then_some((batch.db, batch.field, batch.cancel))
        });
        let Some((db, field, stop)) = request else {
            return;
        };
        if stop {
            let active = self.ai.job.as_ref().and_then(|job| job.target.key());
            let running = with_bus(ctx, |b| {
                let Some(batch) = b.batch.take() else {
                    return false;
                };
                b.pending
                    .retain(|t| t.key().is_none_or(|key| !batch.pending.contains(&key)));
                b.busy.retain(|key| !batch.pending.contains(key));
                active.is_some_and(|key| batch.pending.contains(&key))
            });
            if running {
                self.stop_ai_job(ctx);
            }
            self.status = Some(Notice::success(
                "Generation stopped",
                "Completed summaries were kept.",
            ));
            return;
        }
        let w = &self.workspace;
        let Some((collection, p)) = w
            .collections
            .get(&db)
            .filter(|_| !w.is_hidden(db))
            .and_then(|c| {
                c.property(field)
                    .filter(|p| !p.archived && p.kind == PropertyKind::AiSummary)
                    .map(|p| (c, p))
            })
        else {
            with_bus(ctx, |b| b.batch = None);
            self.status = Some(Notice::error(
                "Summary column unavailable",
                "Check the database and column.",
            ));
            return;
        };
        let hidden = w.hidden_pages();
        let mut pages = collection
            .records
            .keys()
            .copied()
            .filter(|id| !hidden.contains(id))
            .collect::<Vec<_>>();
        pages.sort_by_cached_key(|&id| w.item_name(id).to_lowercase());
        let queued = with_bus(ctx, |b| {
            let Some(batch) = &mut b.batch else {
                return false;
            };
            batch.label = format!("{} · {}", w.item_name(db), p.name);
            for page in pages {
                let target = Target::Cell(db, page, field);
                let key = target.key().unwrap();
                if w.pages.get(&page).is_none_or(|p| p.locked) || !b.busy.insert(key) {
                    batch.skipped += 1;
                    continue;
                }
                b.errors.remove(&key);
                batch.pending.insert(key);
                b.pending.push_back(target);
            }
            batch.total = batch.pending.len();
            if batch.total == 0 {
                b.batch = None;
                false
            } else {
                true
            }
        });
        if !queued {
            self.status = Some(Notice::success(
                "No records to summarize",
                "No unlocked records are waiting for generation.",
            ));
        }
    }

    pub(super) fn finish_column_cell(&mut self, ctx: &egui::Context, key: egui::Id, failed: bool) {
        let finished = with_bus(ctx, |b| {
            let batch = b.batch.as_mut()?;
            if !batch.pending.remove(&key) {
                return None;
            }
            batch.failed += usize::from(failed);
            if batch.pending.is_empty() {
                b.batch.take()
            } else {
                None
            }
        });
        if let Some(batch) = finished {
            let mut msg = format!("{} · {} generated", batch.label, batch.total - batch.failed);
            if batch.skipped > 0 {
                msg.push_str(&format!(" · {} skipped", batch.skipped));
            }
            self.status = Some(if batch.failed == 0 {
                Notice::success("Summaries ready", msg)
            } else {
                Notice::error(
                    "Some summaries failed",
                    format!(
                        "{msg} · {} failed. Check the affected cells to retry.",
                        batch.failed
                    ),
                )
            });
        }
    }

    pub(in crate::app) fn column_progress(&self, ctx: &egui::Context) {
        let progress = with_bus(ctx, |b| {
            let batch = b.batch.as_ref()?;
            (batch.total != 0).then(|| {
                (
                    batch.label.clone(),
                    batch.total - batch.pending.len(),
                    batch.total,
                )
            })
        });
        let Some((name, done, total)) = progress else {
            return;
        };
        let width = (ctx.content_rect().width() - 52.).clamp(152., 332.);
        Area::new(egui::Id::unique("ai-column-progress"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0., -14.))
            .movable(false)
            .show(ctx, |ui| {
                dialog::frame().inner_margin(10).show(ui, |ui| {
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.add_sized(
                            [(width - 115.).max(30.), 22.],
                            egui::Label::new(name).truncate(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if dialog::touch_icon_button(ui, Icon::X, "Stop generating", true)
                                .clicked()
                            {
                                cancel(ctx);
                            }
                            ui.weak(format!("{done}/{total}"));
                        });
                    });
                    ui.add(
                        egui::ProgressBar::new(done as f32 / total as f32)
                            .desired_width(width)
                            .fill(theme::palette().accent)
                            .desired_height(3.),
                    );
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_records_are_serial_and_cancel_keeps_independent_requests() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut app = Notebook::open(&d.path().join("test"), None, false)?;
        let mut c = Collection::new("Tasks");
        let id = c.id;
        let field = c.add_property("Summary", PropertyKind::AiSummary);
        let [a, b, locked, trash] = ["First", "Second", "Locked", "Trash"]
            .map(|name| c.add_record(&mut app.workspace.pages, name));
        app.workspace.pages.get_mut(&locked).unwrap().locked = true;
        app.workspace.pages.get_mut(&trash).unwrap().trashed = true;
        c.records
            .get_mut(&a)
            .unwrap()
            .insert(field, crate::database::Value::Text("Old".into()));
        app.workspace.collections.insert(id, c);
        let ctx = egui::Context::default();
        enable_for_test(&ctx);
        begin(&ctx, id, field);
        app.prepare_column(&ctx);
        begin(&ctx, id, field);
        app.prepare_column(&ctx);
        assert!(cell_busy(&ctx, a, field) && cell_busy(&ctx, b, field));
        assert!(!cell_busy(&ctx, locked, field) && !cell_busy(&ctx, trash, field));
        assert_eq!(with_bus(&ctx, |bus| bus.pending.len()), 2);
        let first = with_bus(&ctx, |bus| bus.pending.pop_front().unwrap());
        assert!(matches!(first,Target::Cell(_,p,_) if p==a));
        let input = jobs::record(&app.workspace, id, a, field)?;
        app.store_answer(&first, "New", &input)?;
        app.finish_column_cell(&ctx, first.key().unwrap(), false);
        enqueue(
            &ctx,
            Target::Chat("independent".into(), None, Arc::default()),
        );
        cancel(&ctx);
        app.prepare_column(&ctx);
        assert!(!cell_busy(&ctx, b, field));
        assert!(with_bus(&ctx, |bus| bus.batch.is_none()
            && bus.pending.len() == 1
            && matches!(bus.pending.front(), Some(Target::Chat(..)))));
        assert!(app.ai.changes.is_empty());
        assert_eq!(
            app.workspace.collections[&id].records[&a][&field],
            crate::database::Value::Text("New".into())
        );
        Ok(())
    }
}
