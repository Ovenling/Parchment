//! Device-specific integrations. No desktop registration travels with a workspace.
use super::*;
use sha2::{Digest, Sha256};
#[cfg(target_os = "linux")]
mod titlebar;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(windows)]
mod events;
#[cfg(windows)]
use events::{Listener, signal};
use std::{
    fs::File,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
#[cfg_attr(target_os = "android", path = "desktop/notifications/android.rs")]
mod notifications;
pub(super) use notifications::LockedReminders;
#[cfg(not(target_os = "android"))]
pub(super) use notifications::watch;

pub(super) fn workspace_key(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    format!(
        "{:x}",
        Sha256::digest(canonical.as_os_str().as_encoded_bytes())
    )
}

fn socket_path(path: &Path) -> Result<PathBuf> {
    let dir = parchment_sync::paths::runtime_dir()
        .or_else(parchment_sync::paths::state_dir)
        .context("No runtime or state directory for quick capture")?;
    Ok(dir.join(format!("{}.sock", &workspace_key(path)[..24])))
}

pub(super) fn request_window(path: &Path, capture: bool) -> Result<bool> {
    signal(&socket_path(path)?, capture)
}

#[cfg(unix)]
fn signal(socket: &Path, capture: bool) -> Result<bool> {
    match UnixStream::connect(socket) {
        Ok(mut stream) => {
            stream.write_all(if capture { b"C" } else { b"N" })?;
            Ok(true)
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e.into()),
    }
}

// Only a one-byte window choice crosses this socket. Drafts stay in the editor.
#[cfg(unix)]
struct Listener {
    path: PathBuf,
    stopped: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    _lock: File,
}

#[cfg(unix)]
impl Listener {
    #[cfg(not(target_os = "android"))]
    fn bind(
        path: PathBuf,
        ctx: &egui::Context,
        requested: Arc<AtomicBool>,
        notebook: Arc<AtomicBool>,
    ) -> Result<Option<Self>> {
        use std::{
            io::Read,
            os::unix::{
                fs::{DirBuilderExt, FileTypeExt},
                net::UnixListener,
            },
        };
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().unwrap())?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        if let Ok(meta) = path.symlink_metadata() {
            anyhow::ensure!(
                meta.file_type().is_socket(),
                "The capture socket path is in use."
            );
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let ctx = ctx.clone();
        let worker = thread::Builder::new()
            .name("capture-listener".into())
            .spawn(move || {
                while let Ok((mut stream, _)) = listener.accept() {
                    if flag.load(Ordering::Acquire) {
                        break;
                    }
                    let mut value = [0];
                    if stream
                        .set_read_timeout(Some(Duration::from_millis(250)))
                        .is_err()
                        || stream.read_exact(&mut value).is_err()
                    {
                        continue;
                    }
                    match value[0] {
                        b'C' => requested.store(true, Ordering::Release),
                        b'N' => notebook.store(true, Ordering::Release),
                        _ => continue,
                    }
                    ctx.request_repaint();
                }
            })?;
        Ok(Some(Self {
            path,
            stopped,
            worker: Some(worker),
            _lock: lock,
        }))
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if UnixStream::connect(&self.path).is_ok()
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Default)]
pub(super) struct Desktop {
    pub(super) compact: bool,
    #[cfg(any(target_os = "linux", windows))]
    pub(super) titled: bool,
    #[cfg(target_os = "linux")]
    x_frame: std::cell::OnceCell<Option<titlebar::XFrame>>,
    listener: Option<Listener>,
    requested: Arc<AtomicBool>,
    notebook: Arc<AtomicBool>,
    pending: bool,
    notifications: Option<notifications::Registration>,
}

impl Desktop {
    pub(super) fn connected_elsewhere(&self, path: &Path) -> bool {
        let Some(listener) = &self.listener else {
            return false;
        };
        socket_path(path).is_ok_and(|p| p != listener.path)
            && request_window(path, false).unwrap_or(false)
    }
}

impl Desktop {
    #[cfg(target_os = "android")]
    pub(super) fn connect(&mut self, _: &egui::Context, _: &Path) -> Result<()> {
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    pub(super) fn connect(&mut self, ctx: &egui::Context, workspace: &Path) -> Result<()> {
        let listener = socket_path(workspace).and_then(|path| {
            Listener::bind(path, ctx, self.requested.clone(), self.notebook.clone())
        })?;
        match listener {
            None => {
                // Another simultaneous launch won the socket. Never edit a
                // second snapshot of the same workspace from quick capture.
                if request_window(workspace, self.compact)? {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    bail!("The other notebook is still starting. Try capture again.");
                }
            }
            Some(listener) => self.listener = Some(listener),
        }
        Ok(())
    }

    pub(super) fn focus_requested(&mut self, ctx: &egui::Context) {
        let full = self.notebook.swap(false, Ordering::AcqRel);
        let capture = self.requested.swap(false, Ordering::AcqRel);
        if full && self.compact {
            self.compact = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Title("Parchment".into()));
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(320., 300.)));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1100., 740.)));
        }
        if capture || full {
            egui::Popup::close_all(ctx);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.pending |= capture;
    }
}

impl Notebook {
    #[cfg(not(target_os = "android"))]
    pub(super) fn configure_reminders(&mut self) {
        self.desktop.notifications = if self.store.credentials().is_some() {
            None
        } else {
            notifications::Registration::load(self.store.path())
        };
        if let Some(reg) = &mut self.desktop.notifications {
            reg.resume();
        }
    }
    pub(super) fn connect_desktop(&mut self, ctx: &egui::Context) -> Result<()> {
        self.connect_window(ctx)?;
        self.configure_reminders();
        Ok(())
    }

    pub(super) fn connect_window(&mut self, ctx: &egui::Context) -> Result<()> {
        let compact = self.desktop.compact;
        self.desktop = Default::default();
        self.desktop.compact = compact;
        if let Err(e) = self.desktop.connect(ctx, self.store.path()) {
            if compact {
                return Err(e);
            }
            self.status = Some(Notice::error("Desktop capture unavailable", e.to_string()));
        }
        Ok(())
    }

    pub(super) fn poll_desktop(&mut self, ctx: &egui::Context) {
        self.desktop.focus_requested(ctx);
        if self.desktop.pending {
            // Never let a second dialog consume the capture's typing or Escape.
            if self.capture.is_none()
                && (self.organizer_open()
                    || self.workspace_dialog.is_some()
                    || self.search.is_some()
                    || self.replace.is_some()
                    || self.palette.is_some()
                    || ctx.memory(|m| m.top_modal_layer().is_some()))
            {
                ctx.request_repaint_after(Duration::from_millis(180));
                return;
            }
            self.desktop.pending = false;
            if self.capture.is_none() {
                self.open_capture(false);
            } else {
                ctx.memory_mut(|m| m.request_focus(super::capture::entry()));
            }
        }
    }

    pub(super) fn helper_active(&self) -> bool {
        self.desktop
            .notifications
            .as_ref()
            .is_some_and(notifications::Registration::active)
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn notification_settings(&mut self, ui: &mut Ui) {
        self.audio.controls(ui, &mut self.preferences.sound);
        ui.add_space(6.);
        dialog::section(ui, "Desktop reminders");
        settings::group(ui, |ui| {
            if self.store.credentials().is_some() {
                let muted = &mut self.preferences.mute_locked_reminders;
                if settings::toggle(ui, "Notify while locked", !*muted) {
                    *muted = !*muted;
                }
                settings::hint(
                    ui,
                    "After you unlock, Parchment can show reminder counts while locked. Titles stay private. Closing the app stops these reminders.",
                );
            } else if let Some(reg) = &mut self.desktop.notifications {
                reg.settings(ui);
            } else {
                settings::hint(
                    ui,
                    "A local state directory is required for desktop reminders.",
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launches_route_to_one_listener_per_workspace_and_release_the_socket() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("capture.sock");
        let ctx = egui::Context::default();
        let capture = Arc::new(AtomicBool::new(false));
        let full = Arc::new(AtomicBool::new(false));
        let bind = || Listener::bind(socket.clone(), &ctx, capture.clone(), full.clone());
        assert!(!signal(&socket, true)?);
        let owner = bind()?.unwrap();
        assert!(bind()?.is_none());
        for (request, expected, other) in [(true, &capture, &full), (false, &full, &capture)] {
            assert!(signal(&socket, request)?);
            let end = Instant::now() + Duration::from_secs(2);
            while !expected.load(Ordering::Acquire) && Instant::now() < end {
                thread::sleep(Duration::from_millis(2));
            }
            assert!(expected.swap(false, Ordering::AcqRel));
            assert!(!other.load(Ordering::Acquire));
        }
        drop(owner);
        assert!(!socket.exists());
        assert!(bind()?.is_some());
        Ok(())
    }

    #[test]
    fn desktop_capture_waits_for_a_modal_and_preserves_the_draft_when_opening_the_notebook()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut app = Notebook::open(&dir.path().join("workspace"), None, false)?;
        let ctx = egui::Context::default();
        app.journal = Some(journal::Journal::default());
        app.desktop.requested.store(true, Ordering::Release);
        app.poll_desktop(&ctx);
        assert!(app.capture.is_none());
        app.journal = None;
        app.poll_desktop(&ctx);
        assert!(app.capture.is_some());
        app.desktop.compact = true;
        app.desktop.notebook.store(true, Ordering::Release);
        app.poll_desktop(&ctx);
        assert!(!app.desktop.compact);
        assert!(app.capture.is_some());
        Ok(())
    }
}
