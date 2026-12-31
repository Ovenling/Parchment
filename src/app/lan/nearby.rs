//! The editor owns the foreground invitation. Leaving this section drops the
//! discoverable identity and all pending decisions, independently of sync.
use super::*;
use sync::{discovery::Nearby, pairing};

pub(super) struct Pairing {
    pub peer: String,
    pub until: Instant,
    pub step: Step,
}

pub(super) enum Step {
    Connecting,
    Incoming(pairing::Invitation),
    Waiting,
    Confirm(pairing::Accepted),
    Reviewing,
    Options(pairing::Review),
    Receiving,
    Preparing,
    Sending,
}

impl Pairing {
    fn check(&self) -> Result<()> {
        if matches!(self.step, Step::Receiving | Step::Preparing | Step::Sending) {
            return Ok(());
        }
        ensure!(Instant::now() < self.until, pairing::Ended::Expired);
        let live = match &self.step {
            Step::Incoming(request) => request.live(),
            Step::Confirm(accepted) => accepted.live(),
            Step::Options(review) => review.live(),
            _ => true,
        };
        ensure!(live, pairing::Ended::Cancelled);
        Ok(())
    }
}

pub(super) fn address(profile: Option<&Profile>) -> Result<std::net::SocketAddr> {
    let saved = profile.map(|p| p.addr);
    // Editor tests must never use a real interface, including on Android.
    #[cfg(test)]
    let saved = Some(saved.unwrap_or(([127, 0, 0, 1], sync::PORT).into()));
    sync::discovery::device_address(saved)
}

impl Lan {
    pub(super) fn close_browser(&mut self) {
        self.browser = None;
        self.nearby.clear();
        self.next_scan = None;
        self.scan_results = None;
        self.scan_error = None;
    }

    pub(super) fn report_failure(&mut self, error: anyhow::Error) {
        if let Some(reason) = error.downcast_ref::<pairing::Ended>() {
            self.clear_join();
            self.pairing_notice = Some(*reason);
        } else {
            self.error = Some(format!("{error:#}"));
            self.status = None;
        }
    }

    pub(in crate::app) fn clear_join(&mut self) {
        self.close_browser();
        self.pairing_notice = None;
        if self.pairing.take().is_some() {
            self.job = None;
        }
        self.editing_name = None;
        self.merge = false;
        self.set_password = false;
        self.import_review = None;
        self.password = Default::default();
        self.confirm = Default::default();
        self.confirm_forget = false;
        self.confirm_revoke = None;
    }

    pub(in crate::app) fn joining_workspace(&self) -> bool {
        matches!(self.step(), Some(Step::Options(_) | Step::Receiving))
    }

    pub(super) fn step(&self) -> Option<&Step> {
        self.pairing.as_ref().map(|pair| &pair.step)
    }

    pub(super) fn advance(&mut self, step: Step) -> Result<()> {
        self.pairing
            .as_mut()
            .context("Pairing was cancelled.")?
            .step = step;
        Ok(())
    }

    pub(super) fn take_step(&mut self, next: Step) -> Result<Step> {
        let pair = self.pairing.as_mut().context("Pairing was cancelled.")?;
        pair.check()?;
        Ok(std::mem::replace(&mut pair.step, next))
    }

    pub(super) fn check_pairing(&mut self, ctx: &egui::Context) -> Result<()> {
        if let Some(pair) = &self.pairing {
            if let Err(e) = pair.check() {
                self.clear_join();
                return Err(e);
            }
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        Ok(())
    }

    pub(super) fn ambiguous(&self, peer: &Nearby) -> bool {
        let name = peer.name().to_lowercase();
        self.name.to_lowercase() == name
            || self
                .nearby
                .iter()
                .any(|d| d.id() != peer.id() && d.name().to_lowercase() == name)
    }

    pub(super) fn poll_discovery(&mut self, ctx: &egui::Context) {
        if self.pairing.is_some()
            || self.invalid_profile
            || self.review.is_some()
            || self.profile.as_ref().is_some_and(Profile::revoked)
        {
            return;
        }
        if let Some(rx) = &self.scan_results {
            let result = match rx.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Err(anyhow::anyhow!("Discovery stopped")),
            };
            self.scan_results = None;
            match result {
                Ok(mut devices) => {
                    let current = self.profile.as_ref();
                    let peers = current.map(Profile::peers).unwrap_or_default();
                    devices.retain(|d| {
                        self.browser
                            .as_ref()
                            .is_none_or(|b| b.local().id() != d.id())
                            && d.linked().is_none_or(|id| {
                                current.is_none_or(|p| p.id() != id) && !peers.contains_key(&id)
                            })
                    });
                    devices.sort_by(|a, b| a.name().cmp(b.name()));
                    self.nearby = devices;
                    self.scan_error = None;
                }
                Err(e) => {
                    self.nearby.clear();
                    self.scan_error = Some(format!("{e:#}"));
                }
            }
        }
        if !self.busy()
            && self.editing_name.is_none()
            && !self.confirm_forget
            && self.confirm_revoke.is_none()
            && let Some(browser) = &mut self.browser
            && let Some(request) = browser.incoming(&self.nearby)
        {
            if self
                .nearby
                .iter()
                .any(|p| p.name() == request.name() && self.ambiguous(p))
            {
                return;
            }
            self.pairing_notice = None;
            self.pairing = Some(Box::new(Pairing {
                peer: request.name().to_owned(),
                until: request.until(),
                step: Step::Incoming(request),
            }));
            self.error = None;
            ctx.request_repaint();
            return;
        }
        if let Some(due) = self.next_scan
            && Instant::now() < due
        {
            ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
            return;
        }
        let delay = Duration::from_secs(3);
        self.next_scan = Some(Instant::now() + delay);
        ctx.request_repaint_after(delay);
        #[cfg(target_os = "android")]
        self.mobile.listen();
        if self.browser.as_ref().is_none_or(|b| !b.active()) {
            self.browser = None;
            let wake = ctx.clone();
            let result = address(self.profile.as_ref()).and_then(|addr| {
                pairing::Browser::open(addr, self.name.clone(), self.profile.as_ref(), move || {
                    wake.request_repaint()
                })
            });
            match result {
                Ok(browser) => self.browser = Some(browser),
                Err(e) => {
                    self.scan_error = Some(format!("{e:#}"));
                    self.nearby.clear();
                    return;
                }
            }
        }
        let Some(local) = self.browser.as_ref().map(|b| b.local().clone()) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        self.scan_results = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(sync::discovery::scan(&local));
            wake.request_repaint();
        });
    }

    pub(super) fn invite(&mut self, ctx: &egui::Context, id: Id) -> Result<()> {
        ensure!(
            !self.busy() && self.pairing.is_none(),
            "Finish the current sync first."
        );
        let peer = self
            .nearby
            .iter()
            .find(|p| p.id() == id)
            .context("Device no longer nearby.")?;
        ensure!(!self.ambiguous(peer), "Rename one of the devices first.");
        let connect = self
            .browser
            .as_ref()
            .context("Discovery stopped.")?
            .invite(peer)?;
        self.pairing_notice = None;
        self.pairing = Some(Box::new(Pairing {
            peer: peer.name().to_owned(),
            until: Instant::now() + pairing::TIMEOUT,
            step: Step::Connecting,
        }));
        self.launch(ctx, move |stop| {
            Ok(Outcome::Accepted(Box::new(connect.send(stop)?)))
        });
        Ok(())
    }

    pub(super) fn accept(&mut self, ctx: &egui::Context) -> Result<()> {
        let Step::Incoming(request) = self.take_step(Step::Waiting)? else {
            bail!("No incoming invitation.")
        };
        let browser = self.browser.take().context("Discovery stopped.")?;
        self.close_browser();
        self.launch(ctx, move |stop| {
            Ok(Outcome::Preview(Box::new(request.accept(browser, stop)?)))
        });
        Ok(())
    }

    pub(super) fn confirm(&mut self, ctx: &egui::Context, saved: &Arc<Workspace>) -> Result<()> {
        let profile = match &self.profile {
            Some(profile) => profile.clone(),
            None => Profile::new(address(None)?, self.name.clone())?,
        };
        let protected = self.protected;
        let doc = saved.clone();
        let Step::Confirm(accepted) = self.take_step(Step::Reviewing)? else {
            bail!("Device has not accepted yet.")
        };
        self.launch(ctx, move |stop| {
            let registration = accepted.confirm(stop, &profile, &doc, protected)?;
            Ok(Outcome::Register(Box::new(registration), Box::new(profile)))
        });
        Ok(())
    }
}
