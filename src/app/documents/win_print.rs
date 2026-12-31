//! Native Windows printing. Export uses the same paginated text snapshot via
//! the local Print to PDF device. A cancelled job never replaces a user's file.
use super::{Outcome, Output, WindowIdentifier};
use crate::file_chooser::{Apartment, wide};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsStr,
    fs,
    path::Path,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{GlobalFree, SIZE},
        Graphics::Gdi::*,
        Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
        UI::Controls::Dialogs::*,
    },
    core::w,
};

struct Printer(HDC);

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: this is the single owner of a printer DC.
        unsafe { DeleteDC(self.0) };
    }
}

pub(super) fn print(parent: Option<WindowIdentifier>, text: (String, String)) -> Outcome {
    let _com = Apartment::enter()?;
    let mut dialog = PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>() as u32,
        hwndOwner: parent.unwrap_or_default() as _,
        Flags: PD_RETURNDC
            | PD_HIDEPRINTTOFILE
            | PD_NOSELECTION
            | PD_NOPAGENUMS
            | PD_USEDEVMODECOPIESANDCOLLATE,
        nMinPage: 1,
        nMaxPage: u16::MAX,
        nCopies: 1,
        ..Default::default()
    };
    // SAFETY: PrintDlgW owns the modal interaction. Release the two global
    // memory handles it returns, and retain only the selected printer DC.
    let failure = unsafe {
        let error = (PrintDlgW(&mut dialog) == 0).then(|| CommDlgExtendedError());
        GlobalFree(dialog.hDevMode);
        GlobalFree(dialog.hDevNames);
        error
    };
    if let Some(code) = failure {
        ensure!(
            code == 0,
            "Windows could not open the print dialog ({code:#x})"
        );
        return Ok(None);
    }
    ensure!(!dialog.hDC.is_null(), "No printer selected");
    Printer(dialog.hDC).submit(text, None)?;
    Ok(Some(Output::Printed))
}

pub(super) fn pdf(text: (String, String)) -> Result<Vec<u8>> {
    let staging = tempfile::tempdir()?;
    let path = staging.path().join("output.pdf");
    // SAFETY: literal driver and device names are NUL-terminated. Never send
    // an export to the user's default printer.
    let dc = unsafe { CreateDCW(w!("WINSPOOL"), w!("Microsoft Print to PDF"), null(), null()) };
    ensure!(
        !dc.is_null(),
        "Enable Microsoft Print to PDF in Windows to export a PDF."
    );
    Printer(dc).submit(text, Some(&path))?;

    // EndDoc can return while the print spooler still owns the output.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(bytes) = fs::read(&path)
            && bytes.starts_with(b"%PDF-")
            && bytes.trim_ascii_end().ends_with(b"%%EOF")
        {
            return Ok(bytes);
        }
        ensure!(
            Instant::now() < deadline,
            "Microsoft Print to PDF did not finish in time."
        );
        std::thread::sleep(Duration::from_millis(120));
    }
}

impl Printer {
    fn submit(&self, (title, body): (String, String), destination: Option<&Path>) -> Result<()> {
        let name = wide(OsStr::new(&title));
        let path = destination.map(|p| wide(p.as_os_str()));
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: name.as_ptr(),
            lpszOutput: path.as_ref().map_or(null(), |p| p.as_ptr()),
            ..Default::default()
        };
        // SAFETY: the DC and both wide strings live through EndDoc/AbortDoc.
        unsafe {
            ensure!(
                StartDocW(self.0, &info) > 0,
                "The print job was cancelled or could not start."
            );
            if let Err(error) = self.pages(&title, &body) {
                AbortDoc(self.0);
                return Err(error);
            }
            ensure!(EndDoc(self.0) > 0, "Could not complete the print job.");
        }
        Ok(())
    }

    fn pages(&self, title: &str, body: &str) -> Result<()> {
        let dc = self.0;
        // SAFETY: all metrics come from the same live, printer-owned DC.
        let metric = |key| unsafe { GetDeviceCaps(dc, key as i32) };
        let dpi = metric(LOGPIXELSY);
        let left = metric(LOGPIXELSX) / 2;
        let top = dpi / 2;
        let width = metric(HORZRES) - 2 * left;
        let bottom = metric(VERTRES) - top;
        ensure!(
            width > 0 && dpi > 0 && bottom > top + dpi,
            "Paper size is too small."
        );
        // SAFETY: the document is open, and every page is ended before
        // starting another. submit() aborts the whole job on any error.
        unsafe {
            ensure!(StartPage(dc) > 0, "Could not begin printing.");
            SetBkMode(dc, TRANSPARENT as i32);
        }
        let mut y = top;
        for (text, points, weight) in [(title, 20, FW_BOLD), (body, 11, FW_NORMAL)] {
            let size = (dpi * points / 72).max(1);
            let _font = Font::select(dc, size, weight)?;
            let height = size * 3 / 2;
            for line in text.lines() {
                let line = line
                    .replace('\t', "    ")
                    .encode_utf16()
                    .collect::<Vec<_>>();
                let mut remaining = line.as_slice();
                loop {
                    if y + height > bottom {
                        unsafe {
                            ensure!(
                                EndPage(dc) > 0 && StartPage(dc) > 0,
                                "Could not advance the print job."
                            );
                        }
                        y = top;
                    }
                    if !remaining.is_empty() {
                        let count = fit(dc, remaining, width)?;
                        // SAFETY: fit returns a positive UTF-16 length no
                        // greater than the remaining slice.
                        ensure!(
                            unsafe { TextOutW(dc, left, y, remaining.as_ptr(), count as i32) } != 0,
                            "Could not print text."
                        );
                        remaining = &remaining[count..];
                    }
                    y += height;
                    if remaining.is_empty() {
                        break;
                    }
                }
            }
            y += dpi / 8;
        }
        ensure!(
            unsafe { EndPage(dc) } > 0,
            "Could not finish printing the page."
        );
        Ok(())
    }
}

struct Font {
    dc: HDC,
    font: HFONT,
    previous: HGDIOBJ,
}

impl Font {
    fn select(dc: HDC, size: i32, weight: u32) -> Result<Self> {
        // SAFETY: the literal font name is terminated. Restore the previous
        // font before deleting the one we own, including on early return.
        unsafe {
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_TT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                DEFAULT_QUALITY.into(),
                DEFAULT_PITCH.into(),
                w!("Segoe UI"),
            );
            ensure!(!font.is_null(), "Could not create a print font");
            let previous = SelectObject(dc, font);
            if previous.is_null() {
                DeleteObject(font);
                anyhow::bail!("Could not select a print font");
            }
            Ok(Self { dc, font, previous })
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.font);
        }
    }
}

fn fit(dc: HDC, text: &[u16], width: i32) -> Result<usize> {
    let mut end = 0;
    let mut extent = SIZE::default();
    // Bound work on a very long line. Measure the selected printer font
    // and back up to the previous space, keeping surrogate pairs together.
    let limit = text.len().min(4096);
    let ok = unsafe {
        GetTextExtentExPointW(
            dc,
            text.as_ptr(),
            limit as i32,
            width,
            &mut end,
            null_mut(),
            &mut extent,
        )
    };
    ensure!(ok != 0, "Could not measure the printable text");
    let end = usize::try_from(end)
        .ok()
        .filter(|n| *n > 0 && *n <= limit)
        .context("Page too narrow to print")?;
    if end == text.len() {
        return Ok(end);
    }
    if let Some(space) = text[..end].iter().rposition(|c| *c == 32) {
        return Ok(space + 1);
    }
    let end = end - usize::from((0xd800..=0xdbff).contains(&text[end - 1]));
    ensure!(end > 0, "Page too narrow to print");
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsoft_pdf_printer_produces_multiple_pages() -> Result<()> {
        let bytes = pdf((
            "Parchment – Text".to_owned(),
            "Windows export\n".repeat(160),
        ))?;
        let document = lopdf::Document::load_mem(&bytes)?;
        assert!(document.page_iter().count() > 1);
        Ok(())
    }
}
