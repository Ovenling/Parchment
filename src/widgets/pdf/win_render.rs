//! Use the system PDF renderer on our existing PDF worker. Both the source
//! document and the rendered PNG stay in memory, including on errors.
use anyhow::{Context, Result, ensure};
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Storage::Streams::{
        Buffer, DataReader, DataWriter, InMemoryRandomAccessStream, InputStreamOptions,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

struct Runtime;
impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: created after a successful RoInitialize on this thread,
        // and dropped after the last WinRT object has been released.
        unsafe { RoUninitialize() }
    }
}

pub(super) fn raster(
    bytes: &[u8],
    page: usize,
    long_edge: u32,
    cancelled: impl Fn() -> bool,
) -> Result<(usize, Vec<u8>)> {
    ensure!(!cancelled(), "PDF processing cancelled");
    // SAFETY: the renderer runs on a dedicated worker, never the UI thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let _runtime = Runtime;
    let input = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    let count = input.WriteAsync(&writer.DetachBuffer()?)?.join()?;
    ensure!(count as usize == bytes.len(), "Incomplete PDF stream");
    input.Seek(0)?;
    let pdf = PdfDocument::LoadFromStreamAsync(&input)?
        .join()
        .context("Could not read this PDF. It may be damaged or password-protected.")?;
    let count = pdf.PageCount()? as usize;
    ensure!((1..=count).contains(&page), "Page number outside this PDF");
    ensure!(!cancelled(), "PDF processing cancelled");
    let page = pdf.GetPage((page - 1) as u32)?;
    let size = page.Size()?;
    ensure!(
        size.Width.is_finite() && size.Height.is_finite() && size.Width > 0. && size.Height > 0.,
        "Invalid PDF dimensions"
    );
    let scale = long_edge as f32 / size.Width.max(size.Height);
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth((size.Width * scale).round().max(1.) as u32)?;
    options.SetDestinationHeight((size.Height * scale).round().max(1.) as u32)?;
    let output = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&output, &options)?
        .join()?;
    page.Close()?;
    ensure!(!cancelled(), "PDF processing cancelled");
    let length = output.Size()?;
    ensure!((1..=40 << 20).contains(&length), "Invalid PDF output size");
    let length = length as u32;
    output.Seek(0)?;
    let data = output
        .ReadAsync(&Buffer::Create(length)?, length, InputStreamOptions::None)?
        .join()?;
    let mut png = vec![0; length as usize];
    DataReader::FromBuffer(&data)?.ReadBytes(&mut png)?;
    Ok((count, png))
}
