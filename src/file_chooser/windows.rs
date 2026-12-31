//! Windows dialogs run on their own apartment. Capture the owner on the event
//! thread because winit restricts raw Win32 handles to that thread.
use anyhow::{Context, Result, ensure};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::{Controls::Dialogs::*, Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::w,
};

pub(crate) type WindowIdentifier = isize;

pub(crate) fn parent(
    frame: &eframe::Frame,
) -> impl FnOnce() -> Option<WindowIdentifier> + Send + 'static + use<> {
    let owner =
        frame
            .winit_window()
            .and_then(|window| match window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
                _ => None,
            });
    move || owner
}

pub(crate) struct Apartment;
impl Apartment {
    pub(crate) fn enter() -> Result<Self> {
        // SAFETY: All callers run on a dedicated picker or print worker. Both
        // S_OK and S_FALSE must be balanced on that same thread.
        let status = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        ensure!(
            status >= 0,
            "Could not initialize Windows dialogs ({status:#x})"
        );
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub(crate) struct FileFilter {
    name: &'static str,
    masks: Vec<&'static str>,
}

impl FileFilter {
    pub(crate) fn new(name: &'static str) -> Self {
        Self {
            name,
            masks: vec![],
        }
    }

    pub(crate) fn glob(mut self, pattern: &'static str) -> Self {
        let mask = if pattern == "*" { "*.*" } else { pattern };
        if !self.masks.iter().any(|s| s.eq_ignore_ascii_case(mask)) {
            self.masks.push(mask);
        }
        self
    }

    pub(crate) fn mimetype(self, mime: &str) -> Self {
        match mime {
            "image/jpeg" => self.glob("*.jpg").glob("*.jpeg"),
            "image/png" => self.glob("*.png"),
            "image/webp" => self.glob("*.webp"),
            "application/pdf" => self.glob("*.pdf"),
            _ => self.glob("*"),
        }
    }
}

fn masks(filters: impl IntoIterator<Item = FileFilter>) -> Vec<u16> {
    // One NUL between fields and two after the final pattern.
    let mut result = Vec::new();
    for filter in filters {
        result.extend(filter.name.encode_utf16().chain([0]));
        result.extend(filter.masks.join(";").encode_utf16().chain([0]));
    }
    if result.is_empty() {
        result.extend("All files\0*.*\0".encode_utf16());
    }
    result.push(0);
    result
}

fn selection(buffer: &[u16]) -> Result<Vec<PathBuf>> {
    // Explorer returns a full path, or a directory and a list of basenames.
    let mut parts = buffer
        .split(|c| *c == 0)
        .take_while(|s| !s.is_empty())
        .map(|name| PathBuf::from(OsString::from_wide(name)));
    let first = parts.next().context("No file selected")?;
    let mut result = Vec::new();
    for name in parts {
        ensure!(
            name.file_name() == Some(name.as_os_str()),
            "Invalid filename"
        );
        result.push(first.join(name));
    }
    if result.is_empty() {
        result.push(first);
    }
    Ok(result)
}

pub(crate) fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

fn choose(
    owner: Option<WindowIdentifier>,
    title: &str,
    folder: Option<&Path>,
    filters: impl IntoIterator<Item = FileFilter>,
    multiple: bool,
    suggested: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let _com = Apartment::enter()?;
    let caption = wide(OsStr::new(title));
    let filters = masks(filters);
    let directory = folder.filter(|p| p.is_dir()).map(|p| wide(p.as_os_str()));
    let mut names = vec![0u16; 32_768];
    let mut flags = OFN_EXPLORER
        | OFN_ENABLESIZING
        | OFN_HIDEREADONLY
        | OFN_NOCHANGEDIR
        | OFN_DONTADDTORECENT
        | OFN_PATHMUSTEXIST;
    if let Some(path) = suggested {
        flags |= OFN_OVERWRITEPROMPT;
        let name = wide(path.file_name().context("Missing filename")?);
        ensure!(name.len() <= names.len(), "Filename is too long");
        names[..name.len()].copy_from_slice(&name);
    } else {
        flags |= OFN_FILEMUSTEXIST;
        if multiple {
            flags |= OFN_ALLOWMULTISELECT;
        }
    }
    let extension = suggested.and_then(Path::extension).map(wide);
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner.unwrap_or_default() as _,
        lpstrFilter: filters.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: names.as_mut_ptr(),
        nMaxFile: names.len() as u32,
        lpstrInitialDir: directory.as_ref().map_or(null(), |s| s.as_ptr()),
        lpstrTitle: caption.as_ptr(),
        lpstrDefExt: extension.as_ref().map_or(null(), |s| s.as_ptr()),
        Flags: flags,
        ..Default::default()
    };
    // SAFETY: All pointers in OPENFILENAMEW reference live, NUL-terminated
    // buffers until the modal call returns. nMaxFile counts UTF-16 units.
    let accepted = unsafe {
        if suggested.is_some() {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if accepted == 0 {
        let code = unsafe { CommDlgExtendedError() };
        ensure!(code != FNERR_BUFFERTOOSMALL, "Select fewer files at once");
        ensure!(
            code == 0,
            "Windows could not open the file dialog ({code:#x})"
        );
        return Ok(Vec::new());
    }
    selection(&names)
}

pub(crate) async fn open(
    owner: Option<WindowIdentifier>,
    title: &str,
    folder: Option<&Path>,
    filters: impl IntoIterator<Item = FileFilter>,
) -> Result<Option<PathBuf>> {
    Ok(choose(owner, title, folder, filters, false, None)?.pop())
}

pub(crate) async fn open_files(
    owner: Option<WindowIdentifier>,
    title: &str,
    folder: Option<&Path>,
    filters: impl IntoIterator<Item = FileFilter>,
    multiple: bool,
) -> Result<Vec<PathBuf>> {
    choose(owner, title, folder, filters, multiple, None)
}

pub(crate) async fn save(
    owner: Option<WindowIdentifier>,
    title: &str,
    suggested: &Path,
    filters: impl IntoIterator<Item = FileFilter>,
) -> Result<Option<PathBuf>> {
    Ok(choose(
        owner,
        title,
        suggested.parent(),
        filters,
        false,
        Some(suggested),
    )?
    .pop())
}

pub(crate) fn view(path: &Path) -> Result<()> {
    // ShellExecute can run a program or launcher. Restrict preview to document
    // and media formats. All attachments can still be explicitly saved.
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    ensure!(
        matches!(
            extension.as_str(),
            "pdf"
                | "txt"
                | "md"
                | "csv"
                | "rtf"
                | "docx"
                | "xlsx"
                | "pptx"
                | "odt"
                | "ods"
                | "odp"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "bmp"
                | "tif"
                | "tiff"
                | "mp4"
                | "mov"
                | "webm"
                | "avi"
                | "mkv"
                | "mp3"
                | "wav"
                | "ogg"
                | "flac"
                | "m4a"
        ),
        "Save this type of attachment to inspect it outside Parchment."
    );
    let _com = Apartment::enter()?;
    let file = wide(path.as_os_str());
    // SAFETY: the verb is a literal, and the existing absolute path is passed
    // as a single filename without constructing a command line.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            file.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(
        result as usize > 32,
        "Windows could not open this attachment"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_single_and_multiple_selections() -> Result<()> {
        let names: Vec<_> = "C:\\Дело\0My file.jpg\0葉.png\0\0".encode_utf16().collect();
        assert_eq!(
            selection(&names)?,
            [
                PathBuf::from(r"C:\Дело\My file.jpg"),
                PathBuf::from(r"C:\Дело\葉.png")
            ]
        );
        let name: Vec<_> = "C:\\Запись.md\0\0".encode_utf16().collect();
        assert_eq!(selection(&name)?, [PathBuf::from(r"C:\Запись.md")]);
        Ok(())
    }

    #[test]
    fn dialog_patterns_are_double_terminated_and_case_insensitive() {
        assert_eq!(
            masks([FileFilter::new("Images")
                .mimetype("image/jpeg")
                .glob("*.JPG")]),
            "Images\0*.jpg;*.jpeg\0\0"
                .encode_utf16()
                .collect::<Vec<_>>()
        );
    }
}
