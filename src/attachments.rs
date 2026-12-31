//! File I/O stays off the UI thread. Each import carries its original page,
//! tab and stable block anchor through the native dialog and decoding.
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

#[cfg(not(target_os = "android"))]
use crate::file_chooser::{FileFilter, WindowIdentifier};
use anyhow::{Context, Result, ensure};
#[cfg(target_os = "android")]
type WindowIdentifier = ();
use eframe::egui::{self, ColorImage};
use image::{ExtendedColorType, ImageEncoder, ImageFormat, codecs::png::PngEncoder};

use crate::{
    dialog, file_chooser, images,
    model::{Attachment, Block, BlockKind, Id},
    notice::Notice,
    theme::{self, Icon},
    widgets::FileSlot,
};

const MAX_FILE: usize = 64 * 1024 * 1024;
const MAX_BATCH: usize = 128 * 1024 * 1024;
const MAX_SIDE: u32 = 16384;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Placement {
    Cursor(Id, usize),
    Before(Id),
    After(Id),
    Replace(Id),
    Widget(Id, crate::widgets::FileSlot),
    Property(Id),
    Form(egui::Id, Id),
    // Keep an anchor so a delayed drop can identify its mind-map node.
    End(Option<Id>),
}

#[derive(Clone, Debug)]
pub(crate) enum Request {
    Choose(Placement, bool),
    Paste(Placement, Arc<ColorImage>),
    Drop(Placement, Vec<PathBuf>),
    Save(Arc<Attachment>),
    Open(Arc<Attachment>),
}

pub(crate) struct Imported {
    pub block: Block,
    pub preview: Option<ColorImage>,
}

pub(crate) struct Change {
    pub tab: Id,
    pub page: Id,
    pub placement: Placement,
    pub items: Vec<Imported>,
}

impl Change {
    pub(crate) fn apply_to_workspace(
        self,
        ctx: &egui::Context,
        w: &mut crate::model::Workspace,
    ) -> Result<Option<Id>> {
        use crate::database::{PropertyKind, Value};
        if let Placement::Form(draft, field) = self.placement {
            let files = self
                .items
                .into_iter()
                .map(|item| item.block.attachment.context("Missing file"))
                .collect::<Result<Vec<_>>>()?;
            crate::database_ui::append_form_files(ctx, draft, self.page, field, files)?;
            return Ok(None);
        }
        let Placement::Property(field) = self.placement else {
            let page = w
                .pages
                .get_mut(&self.page)
                .context("The destination page was removed")?;
            return self.apply(ctx, page);
        };
        ensure!(
            !w.is_hidden(self.page),
            "The destination record is unavailable"
        );
        let cells = w
            .collections
            .values_mut()
            .find(|db| {
                db.property(field)
                    .is_some_and(|p| p.kind == PropertyKind::Files && !p.archived)
            })
            .and_then(|db| db.records.get_mut(&self.page))
            .context("The files property was removed or changed")?;
        let files = self
            .items
            .into_iter()
            .map(|item| item.block.attachment.context("Missing file"))
            .collect::<Result<Vec<_>>>()?;
        let Value::Files(current) = cells
            .entry(field)
            .or_insert_with(|| Value::Files(Vec::new()))
        else {
            anyhow::bail!("The files property was changed")
        };
        current.extend(files);
        Ok(None)
    }
}

pub(crate) fn preview(bytes: &[u8]) -> Result<ColorImage> {
    thumbnail(images::decode(bytes, MAX_SIDE)?)
}

pub(crate) fn thumbnail(image: image::DynamicImage) -> Result<ColorImage> {
    Ok(images::scaled_preview(image, 2048, 2048))
}

fn imported(name: String, bytes: Vec<u8>, preview: Option<ColorImage>) -> Imported {
    let mut block = Block::of(if preview.is_some() {
        BlockKind::Image { width: None }
    } else {
        BlockKind::File
    });
    block.attachment = Some(Arc::new(Attachment {
        name,
        bytes: bytes.into(),
    }));
    Imported { block, preview }
}

fn from_clipboard(image: &ColorImage) -> Result<Imported> {
    let [w, h] = image.size;
    ensure!(
        w > 0
            && h > 0
            && w.max(h) <= MAX_SIDE as usize
            && w * h == image.pixels.len()
            && w * h <= MAX_FILE / 4,
        "Clipboard image is too large or invalid"
    );
    let rgba: Vec<_> = image
        .pixels
        .iter()
        .flat_map(|p| p.to_srgba_unmultiplied())
        .collect();
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&rgba, w as u32, h as u32, ExtendedColorType::Rgba8)?;
    ensure!(png.len() <= MAX_FILE, "Clipboard image exceeds 64 MiB");
    let thumbnail = if w.max(h) > 2048 {
        // The straight-alpha pixels used for encoding are still available.
        // Transfer their allocation to the resizer instead of decoding the PNG.
        let pixels = image::RgbaImage::from_raw(w as u32, h as u32, rgba)
            .context("Invalid clipboard pixel buffer")?;
        thumbnail(pixels.into())?
    } else {
        image.clone()
    };
    Ok(imported("Pasted image.png".into(), png, Some(thumbnail)))
}

#[derive(Clone, Copy)]
enum Mode {
    Image,
    Gallery,
    File,
    Auto,
}

fn read_file(path: &Path, mode: Mode, remaining: &mut usize) -> Result<Imported> {
    ensure!(path.is_file(), "Choose a regular local file");
    let name = path
        .file_name()
        .context("Missing filename")?
        .to_string_lossy()
        .into_owned();
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((*remaining).min(MAX_FILE) as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_FILE, "Files must be 64 MiB or smaller");
    ensure!(bytes.len() <= *remaining, "Drop at most 128 MiB at once");
    *remaining -= bytes.len();
    let mut video = false;
    let thumbnail = match mode {
        Mode::Image => Some(preview(&bytes).context("Could not read this image")?),
        Mode::Gallery => {
            // Validate one image at a time. Request textures as photos become
            // visible instead of retaining up to 32 full previews on import.
            video = matches!(
                crate::gallery_media::validate(&name, &bytes)?,
                crate::gallery_media::Format::Video(_)
            );
            None
        }
        Mode::Auto
            if matches!(
                image::guess_format(&bytes),
                Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
            ) =>
        {
            // A file that can't be previewed is still a valid attachment.
            preview(&bytes).ok()
        }
        _ => None,
    };
    let mut item = imported(name, bytes, thumbnail);
    if matches!(mode, Mode::Gallery) && !video {
        item.block.kind = BlockKind::Image { width: None };
    }
    Ok(item)
}

fn files(paths: &[PathBuf], mode: Mode) -> Result<Vec<Imported>> {
    ensure!(
        !paths.is_empty() && paths.len() <= 32,
        "Choose between 1 and 32 files"
    );
    let mut remaining = MAX_BATCH;
    paths
        .iter()
        .map(|path| {
            read_file(path, mode, &mut remaining)
                .with_context(|| format!("Could not attach {}", path.display()))
        })
        .collect()
}

fn safe_name(file: &Attachment) -> &str {
    Path::new(&file.name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.contains(['\0', '\n', '\r']))
        .unwrap_or("attachment")
}

fn save(file: &Attachment, path: &Path) -> Result<()> {
    let folder = path.parent().context("Choose where to save this file")?;
    let mut tmp = tempfile::NamedTempFile::new_in(folder)?;
    tmp.write_all(&file.bytes.load()?)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .map_err(|e| e.error)
        .context("Could not save attachment. Choose a new filename")?;
    Ok(())
}

#[cfg(target_os = "android")]
fn open_copy(file: &Attachment) -> Result<tempfile::TempDir> {
    file_chooser::view(safe_name(file), &file.bytes.load()?)
}

#[cfg(not(target_os = "android"))]
fn open_copy(file: &Attachment) -> Result<tempfile::TempDir> {
    let name = safe_name(file);
    ensure!(
        !name.to_ascii_lowercase().ends_with(".desktop"),
        "Save launcher files to disk to inspect them"
    );
    let folder = tempfile::Builder::new().prefix("parchment-").tempdir()?;
    let path = folder.path().join(name);
    save(file, &path)?;
    #[cfg(windows)]
    file_chooser::view(&path)?;
    #[cfg(target_os = "linux")]
    {
        let mut child = std::process::Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .context("Could not open the attachment")?;
        // Some applications keep xdg-open alive until the viewer closes.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(folder)
}

enum Outcome {
    Loaded(Placement, Vec<Imported>),
    Opened(tempfile::TempDir),
    Saved,
    Cancelled,
}

impl Request {
    fn title(&self) -> &'static str {
        match self {
            Self::Choose(Placement::Widget(_, FileSlot::Gallery), _) => {
                "Add images or videos to gallery"
            }
            Self::Choose(_, true) => "Choose image",
            Self::Choose(_, false) => "Attach file",
            Self::Save(_) => "Save attachment as",
            Self::Open(_) => "Open attachment",
            _ => "Insert attachments",
        }
    }

    fn run(&self, parent: Option<WindowIdentifier>, path: Option<PathBuf>) -> Result<Outcome> {
        match self {
            Self::Paste(at, image) => {
                return Ok(Outcome::Loaded(*at, vec![from_clipboard(image)?]));
            }
            Self::Drop(at, paths) => {
                let mode = if matches!(at, Placement::Widget(_, FileSlot::Gallery)) {
                    Mode::Gallery
                } else {
                    Mode::Auto
                };
                return Ok(Outcome::Loaded(*at, files(paths, mode)?));
            }
            Self::Open(file) => return Ok(Outcome::Opened(open_copy(file)?)),
            _ => {}
        }
        #[cfg(target_os = "android")]
        let selection = {
            let _ = (parent, path);
            match self {
                Self::Choose(at, image) => {
                    let gallery = matches!(at, Placement::Widget(_, FileSlot::Gallery));
                    let types: &[&str] = if matches!(at, Placement::Widget(_, FileSlot::Pdf)) {
                        &["application/pdf"]
                    } else if gallery {
                        &[
                            "image/png",
                            "image/jpeg",
                            "image/webp",
                            "image/gif",
                            "image/apng",
                            "video/mp4",
                            "video/quicktime",
                            "video/webm",
                            "video/x-matroska",
                        ]
                    } else if *image {
                        file_chooser::IMAGES
                    } else {
                        &[]
                    };
                    let Some(selection) =
                        file_chooser::open(types, gallery, MAX_FILE as u64, MAX_BATCH as u64)?
                    else {
                        return Ok(Outcome::Cancelled);
                    };
                    selection
                }
                Self::Save(file) => {
                    return Ok(
                        if file_chooser::save(safe_name(file), "", &file.bytes.load()?)?.is_some() {
                            Outcome::Saved
                        } else {
                            Outcome::Cancelled
                        },
                    );
                }
                _ => unreachable!(),
            }
        };
        #[cfg(target_os = "android")]
        let selected = selection.paths;
        #[cfg(not(target_os = "android"))]
        let selected = match path {
            Some(path) => vec![path],
            None => futures_lite::future::block_on(async {
                match self {
                    Self::Choose(at, image) => {
                        let filter = if matches!(at, Placement::Widget(_, FileSlot::Pdf)) {
                            FileFilter::new("PDF documents").mimetype("application/pdf")
                        } else if matches!(at, Placement::Widget(_, FileSlot::Gallery)) {
                            FileFilter::new("Images and videos")
                                .mimetype("image/png")
                                .mimetype("image/jpeg")
                                .mimetype("image/webp")
                                .glob("*.gif")
                                .glob("*.apng")
                                .glob("*.mp4")
                                .glob("*.mov")
                                .glob("*.webm")
                                .glob("*.mkv")
                        } else if *image {
                            FileFilter::new("Images")
                                .mimetype("image/png")
                                .mimetype("image/jpeg")
                                .mimetype("image/webp")
                        } else {
                            FileFilter::new("All files").glob("*")
                        };
                        let multiple = matches!(at, Placement::Widget(_, FileSlot::Gallery));
                        file_chooser::open_files(parent, self.title(), None, [filter], multiple)
                            .await
                    }
                    Self::Save(file) => {
                        let dir = std::env::var_os("HOME")
                            .map(PathBuf::from)
                            .unwrap_or_default();
                        file_chooser::save(parent, self.title(), &dir.join(safe_name(file)), [])
                            .await
                            .map(|path| path.into_iter().collect())
                    }
                    _ => unreachable!(),
                }
            })?,
        };
        let Some(path) = selected.first() else {
            return Ok(Outcome::Cancelled);
        };
        match self {
            Self::Choose(at, image) => {
                let mode = match at {
                    Placement::Widget(_, FileSlot::Gallery) => Mode::Gallery,
                    _ if *image => Mode::Image,
                    _ => Mode::File,
                };
                Ok(Outcome::Loaded(*at, files(&selected, mode)?))
            }
            Self::Save(file) => {
                save(file, path)?;
                Ok(Outcome::Saved)
            }
            _ => unreachable!(),
        }
    }
}

struct Job {
    page: Id,
    tab: Id,
    request: Request,
}

#[derive(Default)]
pub(crate) struct Transfers {
    pending: Option<(Job, mpsc::Receiver<Result<Outcome>>)>,
    queued: std::collections::VecDeque<Job>,
    fallback: Option<(Job, String, String)>,
    // Keep externally opened copies alive while the workspace is in use.
    copies: Vec<tempfile::TempDir>,
}

impl Transfers {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some() || self.fallback.is_some() || !self.queued.is_empty()
    }

    pub fn enqueue(&mut self, tab: Id, page: Id, request: Request) {
        self.queued.push_back(Job { page, tab, request });
    }

    pub fn poll(&mut self, status: &mut Option<Notice>) -> Option<Change> {
        let (_, rx) = self.pending.as_ref()?;
        let result = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(anyhow::anyhow!("File operation stopped")),
        };
        let (job, _) = self.pending.take()?;
        match result {
            Ok(Outcome::Loaded(placement, items)) => {
                return Some(Change {
                    page: job.page,
                    tab: job.tab,
                    placement,
                    items,
                });
            }
            Ok(Outcome::Saved) => *status = Some(Notice::success("Attachment saved", "")),
            Ok(Outcome::Opened(folder)) => self.copies.push(folder),
            Ok(Outcome::Cancelled) => {}
            Err(err) if matches!(job.request, Request::Choose(..) | Request::Save(_)) => {
                self.fallback = Some((job, String::new(), format!("{err:#}")))
            }
            Err(err) => *status = Some(Notice::error("Attachment failed", format!("{err:#}"))),
        }
        None
    }

    pub fn show(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.pending.is_some() {
            return;
        }
        let mut path = None;
        if let Some((job, value, error)) = &mut self.fallback {
            let mut open = true;
            let mut retry = false;
            let modal = egui::Modal::new(egui::Id::unique("attachment-path"))
                .frame(dialog::frame())
                .show(ctx, |ui| {
                    ui.set_width(dialog::available(ctx).x.clamp(180.0, 456.0));
                    dialog::form_style(ui);
                    dialog::heading(
                        ui,
                        job.request.title(),
                        theme::icon(ui, Icon::FileText, 18.0),
                        &mut open,
                    );
                    ui.colored_label(theme::palette().danger, &*error);
                    if cfg!(target_os = "android") {
                        retry = ui.button("Browse…").clicked();
                        return;
                    }
                    let field = ui.add(
                        egui::TextEdit::singleline(value)
                            .hint_text("Full path to a local file")
                            .desired_width(f32::INFINITY),
                    );
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        retry = ui.button("Browse…").clicked();
                        let label = if matches!(job.request, Request::Save(_)) {
                            "Save"
                        } else {
                            "Attach"
                        };
                        if (dialog::primary(ui, label).clicked() || enter)
                            && !value.trim().is_empty()
                        {
                            path = Some(PathBuf::from(value.trim()));
                        }
                    });
                });
            if !open || modal.should_close() {
                self.fallback = None;
            } else if retry || path.is_some() {
                self.queued.push_front(self.fallback.take().unwrap().0);
            } else {
                return;
            }
        }
        let Some(job) = self.queued.pop_front() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        #[cfg(not(target_os = "android"))]
        let resolve_parent = crate::file_chooser::parent(frame);
        #[cfg(target_os = "android")]
        let _ = frame;
        let request = job.request.clone();
        self.pending = Some((job, rx));
        std::thread::spawn(move || {
            #[cfg(not(target_os = "android"))]
            let parent =
                if path.is_none() && matches!(&request, Request::Choose(..) | Request::Save(_)) {
                    resolve_parent()
                } else {
                    None
                };
            #[cfg(target_os = "android")]
            let parent = None;
            let _ = tx.send(request.run(parent, path));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Page, RichText, new_id};

    fn image() -> ColorImage {
        ColorImage::from_rgba_unmultiplied([2, 1], &[255, 0, 0, 128, 12, 34, 56, 255])
    }

    #[test]
    fn clipboard_png_preserves_unpremultiplied_pixels_and_rejects_invalid_sizes() -> Result<()> {
        let mut source = image();
        let item = from_clipboard(&source)?;
        assert_eq!(item.preview.as_ref(), Some(&source));
        let png = item.block.attachment.unwrap();
        let rgba =
            image::load_from_memory_with_format(&png.bytes.load()?, ImageFormat::Png)?.into_rgba8();
        assert_eq!(rgba.as_raw(), &[255, 0, 0, 128, 12, 34, 56, 255]);
        for size in [[0, 1], [1, 1], [MAX_SIDE as usize + 1, 1]] {
            source.size = size;
            assert!(from_clipboard(&source).is_err());
        }
        Ok(())
    }

    #[test]
    fn wide_clipboard_preview_matches_decoding_the_stored_png() -> Result<()> {
        let pixels = (0..2051 * 7)
            .flat_map(|i| [i as u8, 50, 221, (i % 256) as u8])
            .collect::<Vec<_>>();
        let source = ColorImage::from_rgba_unmultiplied([2051, 7], &pixels);
        let item = from_clipboard(&source)?;
        let png = item.block.attachment.unwrap().bytes.load()?;
        assert_eq!(item.preview, Some(preview(&png)?));
        Ok(())
    }

    #[test]
    fn mixed_drop_preserves_order_and_bytes_and_never_clobbers_exports() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let photo = dir.path().join("photo.png");
        let doc = dir.path().join("notes.pdf");
        let png = from_clipboard(&image())?.block.attachment.unwrap();
        fs::write(&photo, &png.bytes.load()?)?;
        fs::write(&doc, b"%PDF-1.7\0")?;
        let request = Request::Drop(Placement::End(None), vec![photo.clone(), doc.clone()]);
        let Outcome::Loaded(Placement::End(None), items) = request.run(None, None)? else {
            panic!("Expected dropped files");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].block.kind, BlockKind::Image { width: None });
        assert_eq!(items[0].preview.as_ref(), Some(&image()));
        assert_eq!(items[1].block.kind, BlockKind::File);
        for (item, source) in items.iter().zip([&photo, &doc]) {
            let file = item.block.attachment.as_ref().unwrap();
            let dest = source.with_extension("export");
            assert_eq!(file.name, source.file_name().unwrap().to_str().unwrap());
            save(file, &dest)?;
            assert_eq!(fs::read(dest)?, fs::read(source)?);
        }
        assert!(save(&png, &doc).is_err());
        assert_eq!(fs::read(&doc)?, b"%PDF-1.7\0");
        assert!(files(&[doc], Mode::Image).is_err());
        assert!(files(&[dir.path().to_owned()], Mode::Auto).is_err());
        assert!(files(&vec![photo; 33], Mode::Auto).is_err());
        Ok(())
    }

    #[test]
    fn gallery_import_keeps_gif_frames_and_rejects_disguised_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let gif = dir.path().join("loop.gif");
        let mut encoded = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut encoded);
            for value in [12, 243] {
                encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    3,
                    3,
                    image::Rgba([value, 1, 2, 255]),
                )))?;
            }
        }
        fs::write(&gif, &encoded)?;
        let item = files(&[gif], Mode::Gallery)?.pop().unwrap();
        assert_eq!(&*item.block.attachment.unwrap().bytes.load()?, &encoded);
        let fake = dir.path().join("broken.mp4");
        fs::write(&fake, b"not a movie")?;
        assert!(files(&[fake], Mode::Gallery).is_err());
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn mixed_gallery_drop_reopens_with_identical_originals_in_order() -> Result<()> {
        use crate::{
            storage::Store,
            widgets::{Kind, Widget},
        };
        let dir = tempfile::tempdir()?;
        let paths = ["image.png", "movie.mp4", "movement.gif"].map(|f| dir.path().join(f));
        if !crate::gallery_media::movie::write_sample(&paths[1])? {
            return Ok(());
        }
        fs::write(
            &paths[0],
            &from_clipboard(&image())?
                .block
                .attachment
                .unwrap()
                .bytes
                .load()?,
        )?;
        {
            let mut gif = image::codecs::gif::GifEncoder::new(fs::File::create(&paths[2])?);
            for red in [11, 90] {
                gif.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    8,
                    8,
                    image::Rgba([red, 50, 1, 255]),
                )))?;
            }
        }
        let database = dir.path().join("album.sqlite3");
        let (mut store, empty, _) = Store::open(&database)?;
        let mut workspace = empty.clone();
        let owner = workspace.add_page("Sewing", None);
        let block = Block::of(BlockKind::Widget(Kind::Gallery));
        let id = block.id;
        workspace.pages.get_mut(&owner).unwrap().blocks = vec![Block::in_layout(vec![block])];
        let target = Placement::Widget(id, FileSlot::Gallery);
        let Outcome::Loaded(placement, items) =
            Request::Drop(target, paths.to_vec()).run(None, None)?
        else {
            panic!("Expected an imported gallery");
        };
        let change = Change {
            tab: new_id(),
            page: owner,
            placement,
            items,
        };
        change.apply_to_workspace(&egui::Context::default(), &mut workspace)?;
        workspace.validate()?;
        store.save(&empty, &workspace, Some(owner))?;
        drop(store);
        let (_store, read, _) = Store::open(&database)?;
        let saved = read.pages[&owner].find_block(|b| b.id == id).unwrap();
        let Some(Widget::Gallery(album)) = saved.widget.as_deref() else {
            panic!("Missing gallery")
        };
        assert_eq!(album.images.len(), paths.len());
        for (item, path) in album.images.iter().zip(&paths) {
            assert_eq!(&*item.image.bytes.load()?, fs::read(path)?);
        }
        let md = crate::markdown_io::export(&read, owner)?;
        assert!(
            md.contains("movie.mp4")
                && md.contains("data:image/gif;base64,")
                && md.contains("data:image/png;base64,")
        );
        assert!(crate::pdf_output::render(&read, owner)?.starts_with(b"%PDF-"));
        Ok(())
    }

    #[test]
    fn gallery_import_checks_every_image_before_editing_the_original_block() -> Result<()> {
        use crate::widgets::{Kind, Widget};
        let dir = tempfile::tempdir()?;
        let photo = dir.path().join("sky.png");
        let second = dir.path().join("sea.png");
        let broken = dir.path().join("not-a-photo.png");
        let file = from_clipboard(&image())?.block.attachment.unwrap();
        fs::write(&photo, &file.bytes.load()?)?;
        fs::write(&second, &file.bytes.load()?)?;
        fs::write(&broken, b"invalid")?;
        let mut page = Page::new("Album");
        let gallery = Block::of(BlockKind::Widget(Kind::Gallery));
        let id = gallery.id;
        let placement = Placement::Widget(id, FileSlot::Gallery);
        page.blocks = vec![Block::in_layout(vec![gallery])];
        let page_id = page.id;
        let batch = |paths| -> Result<Change> {
            let Outcome::Loaded(_, items) = Request::Drop(placement, paths).run(None, None)? else {
                panic!("Expected a gallery import");
            };
            Ok(Change {
                tab: new_id(),
                page: page_id,
                placement,
                items,
            })
        };
        assert!(batch(vec![photo.clone(), broken]).is_err());
        let ctx = egui::Context::default();
        let mut mixed = batch(vec![photo.clone()])?;
        mixed.items.push(imported("bad.txt".into(), vec![], None));
        let before = page.clone();
        assert!(mixed.apply(&ctx, &mut page).is_err());
        assert_eq!(before, page);
        batch(vec![photo, second])?.apply(&ctx, &mut page)?;
        let block = page.find_block(|b| b.id == id).unwrap();
        let Some(Widget::Gallery(g)) = block.widget.as_deref() else {
            unreachable!()
        };
        assert_eq!(g.images.len(), 2);
        assert_eq!(g.images[0].image.name, "sky.png");
        assert_eq!(g.images[1].image.name, "sea.png");
        assert_eq!(g.images[1].image.bytes, file.bytes);
        Ok(())
    }

    #[test]
    fn locking_a_page_while_a_drop_is_pending_protects_nested_content() -> Result<()> {
        let ctx = egui::Context::default();
        let mut workspace = crate::model::Workspace::default();
        let page = workspace.add_page("Notes", None);
        let owner = workspace.pages.get_mut(&page).unwrap();
        let body = std::mem::take(&mut owner.blocks);
        let anchor = body[0].id;
        owner.blocks.push(Block::in_layout(body));
        let pending = Change {
            tab: new_id(),
            page,
            placement: Placement::Before(anchor),
            items: vec![from_clipboard(&image())?],
        };
        owner.locked = true;
        let before = workspace.clone();
        let error = pending
            .apply_to_workspace(&ctx, &mut workspace)
            .unwrap_err();
        assert!(error.to_string().contains("Unlock"));
        assert_eq!(workspace, before);
        Ok(())
    }

    #[test]
    fn async_file_jobs_follow_map_nodes_and_reject_removed_anchors() -> Result<()> {
        use crate::editor::map_node;
        let ctx = egui::Context::default();
        let mut page = Page::new_mind_map("Draft");
        let root = page.mind_map.as_ref().unwrap().root;
        let node = page
            .add_map_node(root, Block::of(BlockKind::Paragraph))
            .unwrap();
        let page_id = page.id;
        let job = |placement| -> Result<Change> {
            Ok(Change {
                tab: new_id(),
                page: page_id,
                placement,
                items: vec![from_clipboard(&image())?],
            })
        };
        let anchor = page.blocks[1].id;
        let cursor = job(Placement::Cursor(anchor, 0))?;
        let first_id = cursor.items[0].block.id;
        assert_eq!(cursor.apply(&ctx, &mut page)?, Some(anchor));
        assert_eq!(map_node::owner(&page, first_id), Some(node));
        let end = job(Placement::End(Some(anchor)))?;
        let second_id = end.items[0].block.id;
        end.apply(&ctx, &mut page)?;
        assert_eq!(map_node::owner(&page, second_id), Some(node));
        assert_eq!(map_node::draft(&page, root).blocks.len(), 1);
        let pending = job(Placement::After(first_id))?;
        page.remove_map_node(node);
        let before = page.clone();
        assert!(pending.apply(&ctx, &mut page).is_err());
        assert_eq!(page, before);

        let empty = page
            .add_map_node(root, Block::of(BlockKind::Paragraph))
            .unwrap();
        page.remove_block(1);
        let placeholder = map_node::placeholder(page.id, empty);
        let paste = job(Placement::Before(placeholder))?;
        let id = paste.items[0].block.id;
        paste.apply(&ctx, &mut page)?;
        assert_eq!(map_node::owner(&page, id), Some(empty));
        Ok(())
    }

    #[test]
    fn insertion_splits_text_and_replacement_keeps_identity_caption_and_width() -> Result<()> {
        let ctx = egui::Context::default();
        let mut page = Page::new("Notes");
        page.blocks[0].text = RichText::from_plain("αβ");
        let page_id = page.id;
        let change = |placement, item| Change {
            tab: new_id(),
            page: page_id,
            placement,
            items: vec![item],
        };
        let cursor = Placement::Cursor(page.blocks[0].id, 1);
        let focus = change(cursor, from_clipboard(&image())?).apply(&ctx, &mut page)?;
        assert_eq!(page.blocks.len(), 3);
        assert_eq!(page.blocks[0].text.plain(), "α");
        assert_eq!(page.blocks[2].text.plain(), "β");
        assert_eq!(focus, Some(page.blocks[2].id));
        let block = &mut page.blocks[1];
        block.kind = BlockKind::Image { width: Some(123) };
        block.text = RichText::from_plain("Caption");
        let mut expected = block.clone();
        let mut other = image();
        other.pixels.reverse();
        let replacement = from_clipboard(&other)?;
        expected.attachment = replacement.block.attachment.clone();
        let replace = change(Placement::Replace(block.id), replacement);
        assert_eq!(replace.apply(&ctx, &mut page)?, None);
        assert_eq!(page.blocks[1], expected);
        let before = page.clone();
        for placement in [Placement::Replace(new_id()), Placement::After(new_id())] {
            let stale = change(placement, from_clipboard(&image())?);
            assert!(stale.apply(&ctx, &mut page).is_err());
            assert_eq!(page, before);
        }
        Ok(())
    }
}
