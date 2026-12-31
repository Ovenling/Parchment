//! Only one writer may advance the editor revision. Keep the signed batch,
//! grant and reply channel with the editor until SQLite confirms the write.
use super::*;
use sync::{Committed, Delivery, Staged};

pub(super) struct PendingWrite {
    ctx: egui::Context,
    staged: Staged<Delivery>,
    receiver: Option<mpsc::Receiver<Result<Committed>>>,
    request: Option<sync::Pending>,
    stale: bool,
}

impl Lan {
    pub(in crate::app) fn committing(&self) -> bool {
        self.commit.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.requested || self.job.is_some() || self.committing() || self.deferred.is_some()
    }
}

impl Notebook {
    pub(super) fn submit_lan(
        &mut self,
        ctx: &egui::Context,
        staged: Staged<Delivery>,
        request: Option<sync::Pending>,
        stale: bool,
    ) -> Result<()> {
        ensure!(!self.lan.committing(), "Another sync write is pending");
        let profile = self.lan.profile.as_mut().context("Missing sync settings")?;
        if !staged.writes() {
            let done =
                self.lan
                    .session
                    .commit(staged, profile, &mut self.store, self.recent_page)?;
            self.deliver_lan(ctx, done, request, stale);
            return Ok(());
        }
        // The live editor may accept input during fsync. Base those edits on
        // the validated merge now, so an acknowledgement never overwrites
        // intervening input. Keep self.saved at the last durable snapshot.
        let change = staged.change().cloned();
        ensure!(
            change.is_none() || self.dirty.is_none(),
            "Save local edits before applying sync"
        );
        let persist = staged.persist(profile, &self.store, self.recent_page)?;
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("sync-write".into())
            .spawn(move || {
                let _ = tx.send(persist());
                wake.request_repaint();
            })?;
        self.lan.commit = Some(Box::new(PendingWrite {
            ctx: ctx.clone(),
            staged,
            request,
            stale,
            receiver: Some(rx),
        }));
        if let Some(next) = change {
            let prior = self.saved.clone();
            self.accept_snapshot(ctx, next, false);
            self.saved = prior;
        }
        Ok(())
    }

    pub(in crate::app) fn complete_lan_commit(&mut self, wait: bool) -> bool {
        let Some(mut pending) = self.lan.commit.take() else {
            return true;
        };
        let result = if let Some(rx) = pending.receiver.take() {
            if wait {
                rx.recv().ok()
            } else {
                match rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Empty) => {
                        pending.receiver = Some(rx);
                        self.lan.commit = Some(pending);
                        return false;
                    }
                    Err(_) => None,
                }
            }
            .context("Sync writer stopped")
            .and_then(|r| r)
        } else if wait {
            // Explicit Retry, close or lock after an earlier I/O error.
            self.lan
                .profile
                .as_ref()
                .context("Missing sync settings")
                .and_then(|p| pending.staged.persist(p, &self.store, self.recent_page))
                .and_then(|write| write())
        } else {
            self.lan.commit = Some(pending);
            return false;
        };
        let done = match result {
            Ok(done) => done,
            Err(e) => {
                self.lan.error = Some(format!("{e:#}"));
                // If the editor has exposed merged content, retain the
                // batch for retry, including subsequent unsaved typing.
                // Never acknowledge this attempt or block a stopped listener.
                if pending.staged.change().is_some() {
                    self.save_error = Some(Notice::unsaved(format!("{e:#}")));
                    pending.request = None;
                    self.lan.commit = Some(pending);
                }
                return false;
            }
        };
        let next = pending.staged.change().cloned();
        let profile = self
            .lan
            .profile
            .as_mut()
            .expect("grant held during sync write");
        match pending
            .staged
            .publish(profile, &mut self.store, &mut self.lan.session, done)
        {
            Ok(delivery) => {
                if let Some(next) = next {
                    self.saved = next;
                    self.after_save();
                }
                self.deliver_lan(&pending.ctx, delivery, pending.request, pending.stale);
                true
            }
            Err(e) => {
                self.lan.error = Some(format!("{e:#}"));
                self.save_error = Some(Notice::unsaved(format!("{e:#}")));
                self.mark_dirty();
                false
            }
        }
    }

    fn deliver_lan(
        &mut self,
        ctx: &egui::Context,
        done: Delivery,
        request: Option<sync::Pending>,
        stale: bool,
    ) {
        match done {
            Delivery::Prepared(round) => {
                let sent = Arc::downgrade(&self.saved);
                self.lan.launch(ctx, move |stop| {
                    Ok(Outcome::Updated(Box::new(round.exchange(stop)?), sent))
                });
            }
            Delivery::Merged(applied) => self.apply_exchange(ctx, applied, stale),
            Delivery::Reply(answer) => {
                let applied = match request {
                    Some(request) => request.deliver(*answer),
                    None => answer.into_applied(),
                };
                if !applied.contacts.is_empty()
                    || applied.workspace.is_some()
                    || applied.review.is_some()
                {
                    self.apply_exchange(ctx, applied, false);
                }
            }
        }
        ctx.request_repaint();
    }
}
