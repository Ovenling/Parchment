//! Two local auto-reset events per workspace signal an existing Windows session.
//! No filenames, text, or authentication data travel between processes.
use super::*;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE, WAIT_OBJECT_0},
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForMultipleObjects,
    },
};

fn name(path: &Path, capture: bool) -> Vec<u16> {
    format!(
        "Local\\Parchment-{}-{}",
        workspace_key(path),
        u8::from(capture)
    )
    .encode_utf16()
    .chain([0])
    .collect()
}

fn handle(raw: HANDLE) -> std::io::Result<OwnedHandle> {
    if raw.is_null() {
        Err(std::io::Error::last_os_error())
    } else {
        // SAFETY: the caller passes a newly created or opened event.
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

pub(super) fn signal(path: &Path, capture: bool) -> Result<bool> {
    let name = name(path, capture);
    // SAFETY: the null-terminated name lives through the call.
    let event = match handle(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) }) {
        Ok(event) => event,
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(true)
}

pub(super) struct Listener {
    pub(super) path: PathBuf,
    stop: Arc<OwnedHandle>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Listener {
    pub(super) fn bind(
        path: PathBuf,
        ctx: &egui::Context,
        requested: Arc<AtomicBool>,
        notebook: Arc<AtomicBool>,
    ) -> Result<Option<Self>> {
        let open = |capture| -> Result<Option<OwnedHandle>> {
            let name = name(&path, capture);
            // SAFETY: default security descriptor and a valid UTF-16 event name.
            let raw = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
            let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let event = handle(raw)?;
            Ok((!exists).then_some(event))
        };
        let Some(full) = open(false)? else {
            return Ok(None);
        };
        let Some(compact) = open(true)? else {
            return Ok(None);
        };
        let stop = Arc::new(handle(unsafe { CreateEventW(null(), 1, 0, null()) })?);
        let quit = Arc::clone(&stop);
        let ctx = ctx.clone();
        let worker = thread::Builder::new()
            .name("capture-listener".into())
            .spawn(move || {
                let handles = [
                    quit.as_raw_handle(),
                    full.as_raw_handle(),
                    compact.as_raw_handle(),
                ];
                loop {
                    // SAFETY: all three handles remain owned by this thread for the wait.
                    let index = unsafe { WaitForMultipleObjects(3, handles.as_ptr(), 0, INFINITE) };
                    match index.wrapping_sub(WAIT_OBJECT_0) {
                        1 => notebook.store(true, Ordering::Release),
                        2 => requested.store(true, Ordering::Release),
                        _ => break,
                    }
                    ctx.request_repaint();
                }
            })?;
        Ok(Some(Self {
            path,
            stop,
            worker: Some(worker),
        }))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        unsafe { SetEvent(self.stop.as_raw_handle()) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn toast(title: &str, body: &str) -> windows::core::Result<()> {
    use windows::{
        Data::Xml::Dom::XmlDocument,
        UI::Notifications::{ToastNotification, ToastNotificationManager},
    };
    let text = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let xml = XmlDocument::new()?;
    xml.LoadXml(&format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        text(title), text(body)
    ).into())?;
    let notification = ToastNotification::CreateToastNotification(&xml)?;
    ToastNotificationManager::CreateToastNotifierWithId(&theme::APP_ID.into())?.Show(&notification)
}

pub(super) fn notify(title: &str, body: &str) -> bool {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    // Delivery happens on the reminder worker. Keep its apartment alive until
    // all of the WinRT objects created in toast() have been released.
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return false;
    }
    let sent = toast(title, body);
    unsafe { RoUninitialize() };
    sent.is_ok()
}

/// The installer wakes only notification watchers, leaving editor windows
/// (which can contain unsaved notes) for the user to close.
pub(super) struct WatcherStop(OwnedHandle);

impl WatcherStop {
    pub(super) fn listen() -> Result<Self> {
        let name = windows_sys::w!("Local\\ing.ovenl.parchment.stop-reminders");
        let event = unsafe { CreateEventW(null(), 1, 0, name) };
        Ok(Self(handle(event)?))
    }

    pub(super) fn wait(&self, timeout: Duration) -> bool {
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: self owns this event throughout the bounded wait.
        unsafe {
            WaitForSingleObject(self.0.as_raw_handle(), timeout.as_millis() as u32) == WAIT_OBJECT_0
        }
    }
}
