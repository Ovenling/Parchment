use super::*;
use crate::database::{PropertyKind, Value as Cell};

pub(super) struct Change {
    pub id: Id,
    pub label: String,
    pub details: String,
    pub diff: (String, String),
    pub reversal: Option<undo::Reversal>,
}

impl Change {
    pub(super) fn show_diff(&self, ui: &mut Ui) {
        if self.diff.0 != self.diff.1 {
            ui.collapsing("View diff", |ui| {
                crate::widgets::comparison(
                    ui,
                    &self.diff.0,
                    &self.diff.1,
                    ui.available_width() > 560.,
                    260.,
                );
            });
        }
    }
}

impl Notebook {
    pub(super) fn ai_tool(&mut self, source: &str, name: &str, args: &Value) -> Result<Value> {
        let mut next = self.workspace.clone();
        let output = tools::execute(&mut next, name, args)?;
        ensure!(
            serde_json::to_vec(&output)?.len() <= 384 * 1024,
            "Result too large. Request fewer items using limit and offset."
        );
        if next != self.workspace {
            let target = ["page_id", "database_id"]
                .iter()
                .find_map(|&key| {
                    output
                        .get(key)
                        .or_else(|| args.get(key))?
                        .as_str()?
                        .parse::<Id>()
                        .ok()
                })
                .map(|id| format!(" · {}", next.item_name(id)))
                .unwrap_or_default();
            let details = serde_json::to_string_pretty(args)?
                .chars()
                .take(4096)
                .collect();
            self.commit_ai(
                next,
                Some((
                    format!("{source} · {}{target}", name.replace('_', " ")),
                    details,
                )),
            )?;
        }
        Ok(output)
    }

    // All work happens on a disposable draft until both validation and
    // the SQLite revision check succeed. No socket receives a premature OK.
    pub(super) fn commit_ai(
        &mut self,
        mut next: Workspace,
        description: Option<(String, String)>,
    ) -> Result<()> {
        if next == self.workspace {
            return Ok(());
        }
        anyhow::ensure!(
            self.complete_save(true),
            "Could not finish the pending save"
        );
        let before = self.snapshot();
        if description.is_some() {
            next.reconcile_relations(&before.workspace);
            next.track_edits(&before.workspace, chrono::Local::now().naive_local());
        }
        next.validate()?;
        let recent = first_page(&next, self.recent_page);
        self.store.save(&self.saved, &next, recent)?;
        if let Some((label, details)) = description {
            let reversal = undo::Reversal::new(self.position(), &self.workspace, &next);
            let id = Id::new_v4();
            self.ai.changes.push_front(Change {
                id,
                label: label.clone(),
                details,
                diff: embeds::diff(&self.workspace, &next),
                reversal: Some(reversal),
            });
            self.ai.changes.truncate(HISTORY_LIMIT);
            if self.ai.open || self.chat_in_page() {
                if self.ai_enabled() {
                    self.ai.log.push(Line {
                        label: "Workspace updated".into(),
                        body: label,
                        images: Vec::new(),
                        thumbnails: Default::default(),
                        attachment: None,
                        sources: Vec::new(),
                        chat_sources: Vec::new(),
                        change: Some(id),
                        error: false,
                        content: None,
                    });
                }
            } else {
                self.status = Some(Notice::success(
                    "Workspace updated",
                    format!("{label} · Revert in AI changes"),
                ));
            }
        }
        self.workspace = next;
        self.saved = self.workspace.clone().into();
        self.recent_page = recent;
        self.saved_page = recent;
        self.save_error = None;
        self.tabs.reconcile(&self.workspace);
        self.last_typing = None;
        self.redo.clear();
        self.record_edit(before, false);
        // The tool transaction already saved content; persist the reconciled
        // tab session using the usual delayed, session-only save.
        self.draft = None;
        if let Some(search) = &mut self.search {
            search.invalidate();
        }
        Ok(())
    }

    pub(super) fn revert_ai(&mut self, id: Id) -> Result<()> {
        let change = self
            .ai
            .changes
            .iter()
            .find(|change| change.id == id)
            .context("Change no longer available")?;
        let draft = change
            .reversal
            .as_ref()
            .context("Already reverted")?
            .apply(&self.workspace)?;
        self.commit_ai(draft, None)?;
        if let Some(change) = self.ai.changes.iter_mut().find(|change| change.id == id) {
            change.reversal = None;
        }
        if !self.ai.open && !self.chat_in_page() {
            self.status = Some(Notice::success("Change reverted", ""));
        }
        Ok(())
    }

    pub(super) fn store_answer(
        &mut self,
        target: &Target,
        answer: &str,
        source: &str,
    ) -> Result<()> {
        let mut next = self.workspace.clone();
        match target {
            Target::Cell(db, page, field) => {
                ensure!(
                    jobs::record(&next, *db, *page, *field)? == source,
                    "This record changed. Generate its summary again."
                );
                let db = next
                    .collections
                    .get_mut(db)
                    .context("Database no longer exists")?;
                ensure!(
                    db.property(*field)
                        .is_some_and(|p| !p.archived && p.kind == PropertyKind::AiSummary),
                    "Summary column changed"
                );
                db.records
                    .get_mut(page)
                    .context("Record was removed")?
                    .insert(*field, Cell::Text(answer.to_owned()));
            }
            Target::Block(id, instructions) => {
                let page = jobs::block_parent(&next, *id, instructions)?;
                let block = next
                    .pages
                    .get_mut(&page)
                    .and_then(|p| p.containing(*id))
                    .and_then(|p| p.blocks.iter_mut().find(|b| b.id == *id))
                    .context("Block removed")?;
                crate::widgets::set_ai_result(block, answer.into());
            }
            _ => return Ok(()),
        };
        self.commit_user_result(next)
    }

    // Filling a requested cell or inserting a draft is a direct user action.
    // It participates in Undo without claiming that the agent edited a note.
    pub(super) fn commit_user_result(&mut self, mut next: Workspace) -> Result<()> {
        if next == self.workspace {
            return Ok(());
        }
        next.reconcile_relations(&self.workspace);
        next.track_edits(&self.workspace, chrono::Local::now().naive_local());
        self.commit_ai(next, None)
    }
}
