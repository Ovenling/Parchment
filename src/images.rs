//! The native chooser runs away from the UI thread. Bind each result to the
//! original page, even if another record opens while the dialog is up.
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

#[cfg(not(target_os = "android"))]
use crate::file_chooser::FileFilter;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{self, ColorImage};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

use crate::{
    dialog,
    model::{Id, Workspace},
    theme::Icon,
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const CUSTOM: &str = "data:image/png;base64,";
const ICON_SIZE: u32 = 128;

#[derive(Clone, Copy)]
pub enum Target {
    Cover(Id),
    PageIcon(Id),
    DatabaseIcon(Id),
    CalloutIcon(Id),
}

impl Target {
    fn title(self) -> &'static str {
        match self {
            Self::Cover(_) => "Choose a cover",
            Self::PageIcon(_) | Self::DatabaseIcon(_) | Self::CalloutIcon(_) => "Choose an icon",
        }
    }

    pub fn choose(self, ui: &egui::Ui) {
        ui.data_mut(|data| data.insert_temp(request_id(), self));
        egui::Popup::close_all(ui.ctx());
    }

    fn import(self, path: &Path) -> Result<Change> {
        ensure!(path.is_file(), "Choose a local image file");
        let file = fs::File::open(path).context("Could not open image")?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= MAX_BYTES as usize,
            "Choose an image under 32 MB"
        );
        let decoded = decode(&bytes, 16384).context("Could not read this image")?;
        if let Self::Cover(id) = self {
            return Ok(Change::Cover(id, bytes.into(), preview(decoded)));
        }

        let key = icon_key(decoded)?;
        Ok(match self {
            Self::PageIcon(id) => Change::PageIcon(id, key),
            Self::DatabaseIcon(id) => Change::DatabaseIcon(id, key),
            Self::CalloutIcon(id) => Change::CalloutIcon(id, key),
            Self::Cover(_) => unreachable!(),
        })
    }
}

pub fn icon_key(decoded: DynamicImage) -> Result<Arc<str>> {
    // Fit the full image into a square. Only the small, self-contained
    // thumbnail is saved, so an icon never depends on the source path.
    let thumbnail = decoded.thumbnail(ICON_SIZE, ICON_SIZE).into_rgba8();
    let mut square = image::RgbaImage::new(ICON_SIZE, ICON_SIZE);
    let x = (ICON_SIZE - thumbnail.width()) / 2;
    let y = (ICON_SIZE - thumbnail.height()) / 2;
    image::imageops::replace(&mut square, &thumbnail, x.into(), y.into());
    let mut png = Cursor::new(Vec::new());
    square.write_to(&mut png, ImageFormat::Png)?;
    Ok(format!("{CUSTOM}{}", STANDARD.encode(png.get_ref())).into())
}

pub enum Change {
    Cover(Id, crate::model::Media, ColorImage),
    PageIcon(Id, Arc<str>),
    DatabaseIcon(Id, Arc<str>),
    CalloutIcon(Id, Arc<str>),
}

impl Change {
    pub fn apply(self, workspace: &mut Workspace) -> Option<(crate::model::Media, ColorImage)> {
        match self {
            Self::Cover(id, bytes, preview) => {
                workspace.pages.get_mut(&id).filter(|p| !p.locked)?.cover = Some(bytes.clone());
                return Some((bytes, preview));
            }
            Self::PageIcon(id, key) => {
                workspace.pages.get_mut(&id).filter(|p| !p.locked)?.icon = Some(key)
            }
            Self::DatabaseIcon(id, key) => workspace.collections.get_mut(&id)?.icon = Some(key),
            Self::CalloutIcon(id, key) => {
                let owner = workspace.block_owner(id)?;
                let body = workspace
                    .pages
                    .get_mut(&owner)
                    .filter(|p| !p.locked)?
                    .containing(id)?;
                let block = body.blocks.iter_mut().find(|b| b.id == id)?;
                if matches!(block.kind, crate::model::BlockKind::Callout { .. }) {
                    block.callout_icon = Some(key);
                }
            }
        }
        None
    }
}

fn request_id() -> egui::Id {
    egui::Id::unique("choose-local-image")
}

#[derive(Default)]
pub struct Picker {
    pending: Option<(Target, mpsc::Receiver<Result<Option<Change>>>)>,
    fallback: Option<(Target, String, String)>,
}

impl Picker {
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some() || self.fallback.is_some()
    }

    pub fn poll(&mut self) -> Option<Change> {
        let (target, receiver) = self.pending.as_ref()?;
        let target = *target;
        let result = match receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Image picker closed")),
            Ok(result) => result,
        };
        self.pending = None;
        match result {
            Ok(change) => change,
            Err(error) => {
                self.fallback = Some((target, String::new(), format!("{error:#}")));
                None
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let request = ctx.data_mut(|data| {
            let target = data.get_temp::<Target>(request_id());
            data.remove::<Target>(request_id());
            target
        });
        if let Some(target) = request {
            self.fallback = None;
            self.start(ctx, frame, target, None);
        }
        if let Some((target, path, message)) = &mut self.fallback {
            let mut open = true;
            let mut use_path = false;
            let mut retry = false;
            dialog::show(
                ctx,
                egui::Id::unique("image-path"),
                &mut open,
                target.title(),
                Icon::Image,
                390.0,
                |ui| {
                    ui.colored_label(ui.visuals().error_fg_color, &*message);
                    if cfg!(target_os = "android") {
                        ui.label("Choose a PNG, JPEG or WebP file.");
                        retry = ui.button("Browse…").clicked();
                        return;
                    }
                    ui.label("Choose a PNG, JPEG or WebP file, or enter its local path.");
                    let entry = ui.add(
                        egui::TextEdit::singleline(path)
                            .desired_width(ui.available_width())
                            .hint_text("Local image path"),
                    );
                    use_path = entry.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        retry = ui.button("Browse…").clicked();
                        use_path |= dialog::primary(ui, "Use image").clicked();
                    });
                },
            );
            if !open || retry || use_path {
                let (target, path, _) = self.fallback.take().unwrap();
                if open {
                    self.start(
                        ctx,
                        frame,
                        target,
                        use_path.then(|| PathBuf::from(path.trim())),
                    );
                }
            }
        }
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        target: Target,
        path: Option<PathBuf>,
    ) {
        let (sender, receiver) = mpsc::channel();
        self.pending = Some((target, receiver));
        let ctx = ctx.clone();
        #[cfg(not(target_os = "android"))]
        let resolve_parent = crate::file_chooser::parent(frame);
        #[cfg(target_os = "android")]
        let _ = (frame, path);
        std::thread::spawn(move || {
            #[cfg(target_os = "android")]
            let result =
                crate::file_chooser::open(crate::file_chooser::IMAGES, false, MAX_BYTES, MAX_BYTES)
                    .and_then(|files| {
                        files
                            .map(|files| target.import(&files.paths[0]))
                            .transpose()
                    });
            #[cfg(not(target_os = "android"))]
            let result = match path {
                Some(path) => Ok(Some(path)),
                None => {
                    let parent = resolve_parent();
                    let filter = FileFilter::new("Images")
                        .mimetype("image/png")
                        .mimetype("image/jpeg")
                        .mimetype("image/webp");
                    futures_lite::future::block_on(crate::file_chooser::open(
                        parent,
                        target.title(),
                        None,
                        [filter],
                    ))
                }
            }
            .and_then(|path| path.map(|p| target.import(&p)).transpose());
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }
}

pub(crate) fn decode(bytes: &[u8], max_side: u32) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
        ),
        "Choose a PNG, JPEG or WebP image"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

#[cfg(target_os = "linux")]
pub(crate) fn cairo_surface(decoded: DynamicImage) -> Result<cairo::ImageSurface> {
    let (w, h) = (decoded.width() as i32, decoded.height() as i32);
    let mut bytes = decoded.into_rgba8().into_raw();
    // Cairo expects native-endian ARGB with premultiplied color channels.
    for pixel in bytes.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        let premul = |c: u8| (u32::from(c) * alpha + 127) / 255;
        let argb =
            (alpha << 24) | (premul(pixel[0]) << 16) | (premul(pixel[1]) << 8) | premul(pixel[2]);
        pixel.copy_from_slice(&argb.to_ne_bytes());
    }
    Ok(cairo::ImageSurface::create_for_data(
        bytes,
        cairo::Format::ARgb32,
        w,
        h,
        w * 4,
    )?)
}

pub(crate) fn color_image(image: DynamicImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    match image {
        DynamicImage::ImageRgb8(rgb) => ColorImage::from_rgb(size, &rgb),
        DynamicImage::ImageLuma8(gray) => ColorImage::from_gray(size, &gray),
        other => ColorImage::from_rgba_unmultiplied(size, &other.into_rgba8()),
    }
}

pub(crate) fn scaled_preview(image: DynamicImage, width: u32, height: u32) -> ColorImage {
    if image.width() <= width && image.height() <= height {
        return color_image(image);
    }
    let resized = image.thumbnail(width, height);
    drop(image);
    color_image(resized)
}

fn preview(decoded: DynamicImage) -> ColorImage {
    scaled_preview(decoded, 1100, 900)
}

pub fn cover(bytes: &[u8]) -> Result<ColorImage> {
    Ok(preview(decode(bytes, 16384)?))
}

pub fn custom_icon(key: &str) -> Option<ColorImage> {
    let data = key.strip_prefix(CUSTOM)?;
    if data.len() > 128 * 1024 {
        return None;
    }
    let png = STANDARD.decode(data).ok()?;
    decode(&png, ICON_SIZE).ok().map(preview)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::Collection, storage::Store};

    #[test]
    fn locked_page_rejects_late_cover_and_icon_results() {
        let mut workspace = Workspace::default();
        let page = workspace.add_page("Locked", None);
        workspace.pages.get_mut(&page).unwrap().locked = true;
        let before = workspace.clone();
        let image = ColorImage::from_rgba_unmultiplied([1, 1], &[1, 2, 3, 255]);
        assert!(
            Change::Cover(page, (&b"image"[..]).into(), image)
                .apply(&mut workspace)
                .is_none()
        );
        Change::PageIcon(page, "star".into()).apply(&mut workspace);
        assert_eq!(workspace, before);
    }

    #[test]
    fn late_callout_icons_follow_a_nested_block_and_respect_the_current_page_lock() {
        use crate::model::{Block, BlockKind, CalloutTone};
        let mut w = Workspace::default();
        let owner = w.add_page("Cards", None);
        let callout = Block::of(BlockKind::Callout {
            tone: CalloutTone::Tip,
        });
        let id = callout.id;
        w.pages.get_mut(&owner).unwrap().blocks = vec![Block::in_layout(vec![callout])];
        Change::CalloutIcon(id, "star".into()).apply(&mut w);
        assert_eq!(
            w.pages[&owner]
                .find_block(|b| b.id == id)
                .unwrap()
                .callout_icon
                .as_deref(),
            Some("star")
        );
        w.pages.get_mut(&owner).unwrap().locked = true;
        let before = w.clone();
        Change::CalloutIcon(id, "clock".into()).apply(&mut w);
        assert_eq!(before, w);
        let page = w.pages.get_mut(&owner).unwrap();
        page.locked = false;
        page.visit_blocks_mut(&mut |b| {
            if b.id == id {
                b.kind = BlockKind::Paragraph;
                b.callout_icon = None;
            }
        });
        let before = w.clone();
        Change::CalloutIcon(id, "heart".into()).apply(&mut w);
        assert_eq!(before, w);
    }

    #[test]
    fn imported_images_survive_a_move_and_a_sqlite_roundtrip() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let database = directory.path().join("workspace.sqlite3");
        let (mut store, empty, _) = Store::open(&database)?;
        let mut workspace = Workspace::default();
        let page = workspace.add_page("Images", None);
        let other = workspace.add_page("Elsewhere", None);
        let db = Collection::new("Snapshots");
        let id = db.id;
        workspace.collections.insert(id, db);
        let source = directory.path().join("Icon with spaces.png");
        let original = include_bytes!("../assets/icons/256x256/ing.ovenl.parchment.png");
        fs::write(&source, original)?;
        for target in [
            Target::Cover(page),
            Target::PageIcon(page),
            Target::DatabaseIcon(id),
        ] {
            let change = target.import(&source)?;
            change.apply(&mut workspace);
        }
        fs::rename(source, directory.path().join("Moved.png"))?;
        store.save(&empty, &workspace, Some(other))?;
        drop(store);
        let (_, reopened, selected) = Store::open(&database)?;
        assert_eq!(selected, Some(other));
        let reopened_page = &reopened.pages[&page];
        assert_eq!(
            reopened_page
                .cover
                .as_ref()
                .map(|c| c.load().unwrap())
                .as_deref(),
            Some(original.as_slice())
        );
        assert_eq!(reopened_page.icon, reopened.collections[&id].icon);
        assert_eq!(
            custom_icon(reopened_page.icon.as_deref().unwrap())
                .unwrap()
                .size,
            [128, 128]
        );
        assert_eq!(reopened.pages[&other].icon, None);
        assert_eq!(reopened.pages[&other].cover, None);
        Ok(())
    }

    #[test]
    fn invalid_images_and_cancelled_requests_have_no_changes_to_apply() -> Result<()> {
        let input = tempfile::NamedTempFile::new()?;
        fs::write(input.path(), b"not an image")?;
        let target = Target::Cover(crate::model::new_id());
        assert!(target.import(input.path()).is_err());
        assert!(custom_icon("data:image/png;base64,aGVsbG8=").is_none());
        let (sender, receiver) = mpsc::channel();
        let mut picker = Picker {
            pending: Some((target, receiver)),
            fallback: None,
        };
        sender.send(Ok(None)).unwrap();
        assert!(picker.poll().is_none());
        assert!(picker.pending.is_none() && picker.fallback.is_none());
        Ok(())
    }
}
