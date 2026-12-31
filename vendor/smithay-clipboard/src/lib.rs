//! Smithay Clipboard
//!
//! Provides access to the Wayland clipboard for gui applications. The user
//! should have surface around.

#![deny(clippy::all, clippy::if_not_else, clippy::enum_glob_use)]
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Result;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use sctk::reexports::calloop::channel::{self, Sender};
use sctk::reexports::client::Connection;
use sctk::reexports::client::backend::Backend;

mod file_drop;
mod mime;
mod state;
mod worker;

pub use file_drop::FileDrag;

// Some compositors only deliver DnD to the first data device for a client.
// Keep a weak reference to that worker, leaving its lifetime with the clipboard.
type Workers = HashMap<usize, Weak<Sender<worker::Command>>>;
static WORKERS: LazyLock<Mutex<Workers>> = LazyLock::new(Mutex::default);

/// Read the optional HTML flavor of the last plain-text paste. This uses the
/// same seat and offer, without depending on a compositor data-control protocol.
/// The display address is a lookup key only. Never block the Wayland worker.
pub fn html_for_paste(display: usize, limit: usize) -> Option<String> {
    use std::io::{ErrorKind, Read};
    use std::time::{Duration, Instant};

    let worker = WORKERS.lock().ok()?.get(&display)?.upgrade()?;
    let (sender, receiver) = mpsc::channel();
    worker.send(worker::Command::LoadHtml(sender)).ok()?;
    let timeout = Duration::from_millis(250);
    let deadline = Instant::now() + timeout;
    let mut pipe = receiver.recv_timeout(timeout).ok()??;
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    while Instant::now() < deadline {
        match pipe.read(&mut buffer) {
            Ok(0) => return String::from_utf8(bytes).ok(),
            Ok(n) if bytes.len() + n <= limit => bytes.extend_from_slice(&buffer[..n]),
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            },
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            _ => break,
        }
    }
    None
}

/// Receive Copy drags on the clipboard worker. Handle events promptly and
/// return true for successfully queued drops. Pointers are compared by address
/// only and must identify the root display and surface of the same window.
pub fn set_file_drop_handler(
    display: *mut c_void,
    surface: *mut c_void,
    handler: impl Fn(FileDrag<'_>) -> bool + Send + 'static,
) -> bool {
    let worker = WORKERS
        .lock()
        .ok()
        .and_then(|workers| workers.get(&(display as usize))?.upgrade());
    !surface.is_null()
        && worker.is_some_and(|worker| {
            let receiver = file_drop::Receiver::new(surface as usize, Box::new(handler));
            worker.send(worker::Command::FileDrop(Box::new(receiver))).is_ok()
        })
}

/// Access to a Wayland clipboard.
pub struct Clipboard {
    request_sender: Arc<Sender<worker::Command>>,
    request_receiver: Receiver<Result<String>>,
    clipboard_thread: Option<std::thread::JoinHandle<()>>,
}

impl Clipboard {
    /// Creates new clipboard which will be running on its own thread with its
    /// own event queue to handle clipboard requests.
    ///
    /// # Safety
    ///
    /// `display` must be a valid `*mut wl_display` pointer, and it must remain
    /// valid for as long as `Clipboard` object is alive.
    pub unsafe fn new(display: *mut c_void) -> Self {
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);

        // Create channel to send data to clipboard thread.
        let (request_sender, rx_chan) = channel::channel();
        // Create channel to get data from the clipboard thread.
        let (clipboard_reply_sender, request_receiver) = mpsc::channel();

        let name = String::from("smithay-clipboard");
        let clipboard_thread = worker::spawn(name, connection, rx_chan, clipboard_reply_sender);
        let request_sender = Arc::new(request_sender);
        if let (Some(_), Ok(mut workers)) = (&clipboard_thread, WORKERS.lock()) {
            workers.retain(|_, worker| worker.strong_count() > 0);
            workers.entry(display as usize).or_insert_with(|| Arc::downgrade(&request_sender));
        }

        Self { request_receiver, request_sender, clipboard_thread }
    }

    /// Load clipboard data.
    ///
    /// Loads content from a clipboard on a last observed seat.
    pub fn load(&self) -> Result<String> {
        let _ = self.request_sender.send(worker::Command::Load);

        if let Ok(reply) = self.request_receiver.recv() {
            reply
        } else {
            // The clipboard thread is dead, however we shouldn't crash downstream, so
            // propogating an error.
            Err(std::io::Error::other("clipboard is dead."))
        }
    }

    /// Store to a clipboard.
    ///
    /// Stores to a clipboard on a last observed seat.
    pub fn store<T: Into<String>>(&self, text: T) {
        let request = worker::Command::Store(text.into());
        let _ = self.request_sender.send(request);
    }

    /// Load primary clipboard data.
    ///
    /// Loads content from a  primary clipboard on a last observed seat.
    pub fn load_primary(&self) -> Result<String> {
        let _ = self.request_sender.send(worker::Command::LoadPrimary);

        if let Ok(reply) = self.request_receiver.recv() {
            reply
        } else {
            // The clipboard thread is dead, however we shouldn't crash downstream, so
            // propogating an error.
            Err(std::io::Error::other("clipboard is dead."))
        }
    }

    /// Store to a primary clipboard.
    ///
    /// Stores to a primary clipboard on a last observed seat.
    pub fn store_primary<T: Into<String>>(&self, text: T) {
        let request = worker::Command::StorePrimary(text.into());
        let _ = self.request_sender.send(request);
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // Shutdown smithay-clipboard.
        let _ = self.request_sender.send(worker::Command::Exit);
        if let Some(clipboard_thread) = self.clipboard_thread.take() {
            let _ = clipboard_thread.join();
        }
    }
}
