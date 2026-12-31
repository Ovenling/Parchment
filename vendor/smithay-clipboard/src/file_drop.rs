//! Local addition to smithay-clipboard 0.7.3. Read URI lists on its existing
//! event loop, keeping clipboard requests responsive even if a sender stalls.
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use sctk::data_device_manager::data_offer::DragOffer;
use sctk::reexports::calloop::{
    LoopHandle,
    timer::{TimeoutAction, Timer},
};
use sctk::reexports::client::{
    Proxy,
    protocol::{wl_data_device_manager::DndAction, wl_data_offer::WlDataOffer},
};

use crate::state::{State, set_non_blocking};

const MIME: &str = "text/uri-list";
const MAX_BYTES: usize = 256 * 1024;

/// Pointer positions are in logical surface coordinates.
pub enum FileDrag<'a> {
    Hover(f64, f64),
    Leave,
    Drop(f64, f64, &'a [u8]),
}

type Handler = Box<dyn Fn(FileDrag<'_>) -> bool + Send>;

pub(crate) struct Receiver {
    surface: usize,
    handler: Handler,
    active: Option<WlDataOffer>,
    last_action: Option<(WlDataOffer, DndAction)>,
    reading: Option<WlDataOffer>,
}

impl Receiver {
    pub(crate) fn new(surface: usize, handler: Handler) -> Self {
        Self {
            surface,
            handler,
            active: None,
            last_action: None,
            reading: None,
        }
    }

    pub(crate) fn action(&mut self, offer: &WlDataOffer, action: DndAction) {
        self.last_action = Some((offer.clone(), action));
    }

    pub(crate) fn enter(&mut self, offer: &DragOffer) {
        self.leave();
        if offer.surface.id().as_ptr() as usize != self.surface {
            return;
        }
        let accept = !self.reading.as_ref().is_some_and(Proxy::is_alive)
            && offer.with_mime_types(|types| types.iter().any(|mime| mime == MIME));
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        offer.accept_mime_type(offer.serial, accept.then(|| MIME.to_owned()));
        if accept {
            self.active = Some(offer.inner().clone());
            self.motion(offer.x, offer.y);
        }
    }

    pub(crate) fn motion(&self, x: f64, y: f64) {
        if self.active.is_some() {
            (self.handler)(FileDrag::Hover(x, y));
        }
    }

    pub(crate) fn leave(&mut self) {
        if self.active.take().is_some() {
            (self.handler)(FileDrag::Leave);
        }
    }

    pub(crate) fn start_read(&mut self, offer: DragOffer, handle: &LoopHandle<'static, State>) {
        let accepted = self.active.as_ref() == Some(offer.inner());
        self.leave();
        let action = self
            .last_action
            .take()
            .filter(|(id, _)| id == offer.inner())
            .map_or(offer.selected_action, |(_, action)| action);
        let offer = PendingOffer(offer);
        if !accepted || (offer.0.inner().version() >= 3 && action != DndAction::Copy) {
            return;
        }
        let Ok(mut pipe) = offer.0.receive(MIME.to_owned()) else {
            return;
        };
        if set_non_blocking(pipe.as_raw_fd()).is_err() {
            return;
        }
        self.reading = Some(offer.0.inner().clone());
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut bytes = Vec::new();
        let _ = handle.insert_source(Timer::immediate(), move |_, _, state| {
            let Some(receiver) = &state.file_drop else {
                return TimeoutAction::Drop;
            };
            let drag = offer.drag();
            if !drag.inner().is_alive() || receiver.reading.as_ref() != Some(drag.inner()) {
                return TimeoutAction::Drop;
            }
            let mut buf = [0; 8192];
            while Instant::now() < deadline {
                match pipe.read(&mut buf) {
                    Ok(0) => {
                        if (receiver.handler)(FileDrag::Drop(drag.x, drag.y, &bytes)) {
                            drag.finish();
                        }
                        break;
                    }
                    Ok(n) if bytes.len() + n <= MAX_BYTES => bytes.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        return TimeoutAction::ToDuration(Duration::from_millis(10));
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    _ => break,
                }
            }
            TimeoutAction::Drop
        });
    }
}

// A dropped offer outlives the leave event. Explicitly destroy it even on
// cancellation, timeout, worker shutdown or failed event-loop registration.
struct PendingOffer(DragOffer);

impl PendingOffer {
    fn drag(&self) -> &DragOffer {
        &self.0
    }
}

impl Drop for PendingOffer {
    fn drop(&mut self) {
        if self.0.inner().is_alive() {
            self.0.destroy();
        }
    }
}
