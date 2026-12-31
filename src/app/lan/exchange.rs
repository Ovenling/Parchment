//! Keep the reply senders on the editor thread. The
//! outgoing and incoming computations must be able to progress independently:
//! two peers can both be waiting on a reply to their own round.
use super::*;

pub(super) struct Inbound {
    request: sync::Pending,
    rx: mpsc::Receiver<Result<sync::Staged<sync::Answer>>>,
}

impl Notebook {
    fn sync_snapshot(&self) -> Result<sync::Snapshot> {
        let profile = self.lan.profile.as_ref().context("Missing sync settings")?;
        self.lan.session.read(profile, &self.store, &self.saved)
    }

    pub(super) fn stage_merge(
        &mut self,
        ctx: &egui::Context,
        report: Box<sync::Report>,
        sent: Weak<Workspace>,
    ) -> Result<()> {
        // Replay can start against the current saved revision. Before
        // accepting it we queue any outstanding edits and retry if stale.
        let snapshot = self.sync_snapshot()?;
        self.lan.launch(ctx, move |_| {
            let staged = Box::new(snapshot.apply(&report)?);
            Ok(Outcome::Merged {
                staged,
                report,
                sent,
            })
        });
        Ok(())
    }

    fn stage_answer(&mut self, ctx: &egui::Context, request: sync::Pending) -> Result<()> {
        if request.expired() {
            return Ok(());
        }
        if self.dirty.is_some() {
            self.lan.incoming = Some(request);
            self.autosave(ctx);
            return Ok(());
        }
        let incoming = request.incoming();
        let snapshot = self.sync_snapshot()?;
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        std::thread::Builder::new()
            .name("sync-receive".into())
            .spawn(move || {
                let _ = tx.send(snapshot.answer(&incoming));
                wake.request_repaint();
            })?;
        self.lan.inbound = Some(Inbound { request, rx });
        Ok(())
    }

    pub(super) fn poll_inbound(&mut self, ctx: &egui::Context) -> Result<()> {
        // Process at most one request per pass. Wake again to drain queued
        // requests even if several network notifications were coalesced.
        if let Some(task) = self.lan.inbound.take() {
            let result = match task.rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) if !task.request.expired() => {
                    self.lan.inbound = Some(task);
                    return Ok(());
                }
                Err(_) => Err(anyhow::anyhow!("Incoming sync interrupted")),
            };
            ctx.request_repaint();
            if task.request.expired() {
                return Ok(());
            }
            let staged = result?;
            if self.dirty.is_some() || staged.revision() != self.store.lan_revision() {
                return self.stage_answer(ctx, task.request);
            }
            self.submit_lan(ctx, staged.into(), Some(task.request), false)?;
        } else if let Some(request) = self.lan.incoming.take().or_else(|| {
            self.lan
                .listener
                .as_ref()
                .and_then(sync::Listener::next_pending)
        }) {
            ctx.request_repaint();
            self.stage_answer(ctx, request)?;
        }
        Ok(())
    }
}
