//! Native file dialogs. Call these on a worker so the UI can keep painting.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ashpd::desktop::{Request, ResponseError, file_chooser::SelectedFiles};
pub(crate) use ashpd::{WindowIdentifier, desktop::file_chooser::FileFilter};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

// Export a Wayland surface or X11 window on the chooser worker. A desktop
// without window export can still open a standalone file chooser.
pub fn parent(
    frame: &eframe::Frame,
) -> impl FnOnce() -> Option<WindowIdentifier> + Send + 'static + use<> {
    let window = frame.winit_window().cloned();
    move || {
        let window = window?;
        let handle = window.window_handle().ok()?.as_raw();
        let display = window.display_handle().ok()?.as_raw();
        futures_lite::future::block_on(WindowIdentifier::from_raw_handle(&handle, Some(&display)))
    }
}

pub async fn open(
    parent: Option<WindowIdentifier>,
    title: &str,
    folder: Option<&Path>,
    filters: impl IntoIterator<Item = FileFilter>,
) -> Result<Option<PathBuf>> {
    Ok(open_files(parent, title, folder, filters, false)
        .await?
        .into_iter()
        .next())
}

pub async fn open_files(
    parent: Option<WindowIdentifier>,
    title: &str,
    folder: Option<&Path>,
    filters: impl IntoIterator<Item = FileFilter>,
    multiple: bool,
) -> Result<Vec<PathBuf>> {
    let request = SelectedFiles::open_file()
        .identifier(parent)
        .title(title)
        .accept_label("Choose")
        .modal(true)
        .multiple(multiple)
        .current_folder::<&Path>(folder)?
        .filters(filters)
        .send()
        .await;
    local_files(request)
}

pub async fn save(
    parent: Option<WindowIdentifier>,
    title: &str,
    suggested: &Path,
    filters: impl IntoIterator<Item = FileFilter>,
) -> Result<Option<PathBuf>> {
    let request = SelectedFiles::save_file()
        .identifier(parent)
        .title(title)
        .modal(true)
        .current_folder::<&Path>(suggested.parent())?
        .current_name(suggested.file_name().and_then(|name| name.to_str()))
        .filters(filters)
        .send()
        .await;
    Ok(local_files(request)?.into_iter().next())
}

fn local_files(request: Result<Request<SelectedFiles>, ashpd::Error>) -> Result<Vec<PathBuf>> {
    let request = request.context("Could not open the desktop file chooser")?;
    let files = match request.response() {
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => return Ok(Vec::new()),
        response => response?,
    };
    anyhow::ensure!(!files.uris().is_empty(), "No file was selected");
    files
        .uris()
        .iter()
        .map(|uri| {
            url::Url::parse(uri.as_str())?
                .to_file_path()
                .map_err(|_| anyhow::anyhow!("Choose a local file"))
        })
        .collect()
}
