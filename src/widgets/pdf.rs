//! The original PDF stays in the workspace. Only the current page is rasterized.
//! Coordinates are stored in ten-thousandths of a page, independent of zoom.
#[cfg(all(windows, test))]
use std::io::Write;
#[cfg(not(windows))]
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::{
    process::{Command, Stdio},
    time::Instant,
};
use std::{
    sync::{Arc, OnceLock, Weak, mpsc},
    time::Duration,
};

#[cfg(not(windows))]
use anyhow::Context as _;
#[cfg(target_os = "linux")]
use anyhow::bail;
use anyhow::{Result, ensure};
use eframe::egui::{
    self, Align, Button, Color32, CursorIcon, Frame, Id, Layout, Rect, RichText, Sense,
    TextureHandle, Ui, UiBuilder, cache::FramePublisher, vec2,
};
use parchment_core::widgets::pdf::{Note, State};

pub(crate) mod excerpt;
mod search;
pub(crate) mod text;
pub(crate) use search::{Preview, reveal};

pub(crate) fn is_pdf(file: &crate::model::Attachment) -> bool {
    file.name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf"))
        || file
            .bytes
            .header()
            .is_ok_and(|b| b.windows(5).any(|w| w == b"%PDF-"))
}

use super::{Event, FileSlot, tool};
use crate::{
    menu,
    model::Attachment,
    theme::{self, Icon},
};

fn normalize(page: Rect, selection: Rect) -> Option<[u16; 4]> {
    let r = selection.intersect(page);
    if r.width() < 3.0 || r.height() < 3.0 {
        return None;
    }
    let parts = |x: f32| (10000.0 * x).round() as u16;
    let min = (r.min - page.min) / page.size();
    let max = (r.max - page.min) / page.size();
    Some([parts(min.x), parts(min.y), parts(max.x), parts(max.y)])
}

fn region(page: Rect, bounds: [u16; 4]) -> Rect {
    let [x0, y0, x1, y1] = bounds.map(|v| f32::from(v.min(10000)) / 10000.0);
    Rect::from_two_pos(
        page.min + vec2(x0, y0) * page.size(),
        page.min + vec2(x1, y1) * page.size(),
    )
}

struct Render {
    bytes: crate::model::Media,
    result: OnceLock<Result<(usize, TextureHandle), String>>,
}

type PageCache = FramePublisher<Id, Arc<Render>>;
type Job = (egui::Context, Weak<Render>, usize, u32);

// Limit both runtime and output before handing bytes to the decoder. Closing
// the tab or switching pages abandons the weak ticket and stops the child.
#[cfg(target_os = "linux")]
fn output(command: &mut Command, limit: u64, cancelled: &impl Fn() -> bool) -> Result<Vec<u8>> {
    let mut child = command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Could not start the Poppler PDF tools")?;
    let stream = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stream
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader
                    .join()
                    .map_err(|_| anyhow::anyhow!("PDF reader stopped"))??;
                ensure!(
                    bytes.len() as u64 <= limit,
                    "PDF output exceeds the size limit"
                );
                ensure!(
                    status.success(),
                    "Could not read this PDF. It may be damaged or password-protected."
                );
                return Ok(bytes);
            }
            Ok(None) if !cancelled() && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("PDF processing stopped or timed out");
            }
        }
    }
}

#[cfg(windows)]
mod win_render;
#[cfg(windows)]
use win_render::raster;

#[cfg(target_os = "linux")]
fn raster(
    bytes: &[u8],
    page: usize,
    long_edge: u32,
    cancelled: impl Fn() -> bool,
) -> Result<(usize, Vec<u8>)> {
    // Unlinked on return, including timeout and malformed-input paths.
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(bytes)?;
    let info = output(Command::new("pdfinfo").arg(tmp.path()), 1 << 20, &cancelled)?;
    let count = String::from_utf8_lossy(&info)
        .lines()
        .filter_map(|line| line.strip_prefix("Pages:"))
        .find_map(|s| s.trim().parse::<usize>().ok())
        .context("Missing PDF page count")?;
    ensure!((1..=count).contains(&page), "Page number outside this PDF");
    let png = output(
        Command::new("pdftoppm")
            .args(["-q", "-singlefile", "-scale-to"])
            // Poppler rounds fractional page bounds up to a whole pixel.
            .arg(long_edge.saturating_sub(1).max(1).to_string())
            .args(["-png", "-f"])
            .arg(page.to_string())
            .arg(tmp.path()),
        32 << 20,
        &cancelled,
    )?;
    Ok((count, png))
}

#[cfg(target_os = "android")]
fn android_output(
    bytes: &[u8],
    page: Option<(usize, u32)>,
    limit: u64,
    cancelled: impl Fn() -> bool,
) -> Result<(usize, Vec<u8>)> {
    use std::{io::Seek, os::fd::AsRawFd};
    // PdfRenderer requires a seekable input. Both files are unlinked, and
    // the Java worker duplicates the descriptors before taking ownership.
    ensure!(!cancelled(), "PDF processing cancelled");
    let cache = crate::file_chooser::cache()?;
    let mut input = tempfile::tempfile_in(&cache)?;
    let mut output = tempfile::tempfile_in(&cache)?;
    input.write_all(bytes)?;
    input.rewind()?;
    let request = serde_json::json!({
        "input": input.as_raw_fd(),
        "output": output.as_raw_fd(),
        "page": page.map(|(number, _)| number),
        "edge": page.map(|(_, edge)| edge),
        "maxPages": text::MAX_PAGES,
        "limit": limit,
    });
    let response = crate::android::call("pdf", &request.to_string())?;
    ensure!(!cancelled(), "PDF processing cancelled");
    ensure!(
        response != "unsupported",
        "PDF text search requires Android 15 or later"
    );
    let count = response
        .parse::<usize>()
        .context("Missing PDF page count")?;
    ensure!(count > 0, "Empty PDF");
    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "PDF output exceeds the size limit"
    );
    Ok((count, bytes))
}

fn render(
    bytes: &[u8],
    page: usize,
    long_edge: u32,
    cancelled: impl Fn() -> bool,
) -> Result<(usize, egui::ColorImage)> {
    #[cfg(not(target_os = "android"))]
    let (count, png) = raster(bytes, page, long_edge, cancelled)?;
    #[cfg(target_os = "android")]
    let (count, png) = android_output(bytes, Some((page, long_edge)), 40 << 20, cancelled)?;
    let rgba = crate::images::decode(&png, long_edge)?.into_rgba8();
    Ok((
        count,
        egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            &rgba,
        ),
    ))
}

fn worker() -> mpsc::SyncSender<Job> {
    let (send, receive) = mpsc::sync_channel::<Job>(24);
    std::thread::spawn(move || {
        for (ctx, ticket, page, long_edge) in receive {
            let Some(bytes) = ticket.upgrade().map(|r| r.bytes.clone()) else {
                continue;
            };
            let decoded = bytes
                .load()
                .and_then(|bytes| render(&bytes, page, long_edge, || ticket.strong_count() == 0));
            if let Some(item) = ticket.upgrade() {
                let result = decoded
                    .map(|(count, image)| {
                        let texture =
                            ctx.load_texture("PDF page", image, egui::TextureOptions::LINEAR);
                        (count, texture)
                    })
                    .map_err(|err| format!("{err:#}"));
                let _ = item.result.set(result);
                ctx.request_repaint();
            }
        }
    });
    send
}

fn load(ui: &Ui, bytes: &crate::model::Media, view: &mut Position) -> Option<Arc<Render>> {
    // Quantize the raster size so resizing a pane doesn't start a new
    // render for every pixel. Only render more detail at high zoom.
    let width = ui.available_width() * ui.pixels_per_point() * f32::from(view.zoom) / 100.;
    let long_edge = if width > 1280. { 3072 } else { 1920 };
    let long_edge = long_edge.min(ui.input(|i| i.max_texture_side) as u32);
    let page = view.page;
    let key = Id::unique(("pdf-render", bytes.identity(), page, long_edge));
    let mut item = ui.memory_mut(|m| m.caches.cache::<PageCache>().get(&key).cloned());
    if item.is_none() {
        let render = Arc::new(Render {
            bytes: bytes.clone(),
            result: OnceLock::new(),
        });
        let queue = ui.data_mut(|d| {
            d.get_temp_mut_or_insert_with(Id::unique("pdf-worker"), worker)
                .clone()
        });
        match queue.try_send((ui.ctx().clone(), Arc::downgrade(&render), page, long_edge)) {
            Err(mpsc::TrySendError::Full(_)) => {
                ui.ctx().request_repaint_after(Duration::from_millis(200));
                return None;
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                let _ = render.result.set(Err("The PDF renderer stopped".into()));
            }
            Ok(()) => {}
        }
        item = Some(render);
    }
    if let Some(item) = &item {
        ui.memory_mut(|m| m.caches.cache::<PageCache>().set(key, item.clone()));
        // A zoom transition can keep showing the previous raster until the
        // sharper one is available, but never mix two different PDF pages.
        if matches!(item.result.get(), Some(Ok(_))) {
            view.last_render = Some((page, key));
        } else if item.result.get().is_none()
            && let Some((previous, old_key)) = view.last_render
            && previous == page
            && old_key != key
            && let Some(old) =
                ui.memory_mut(|m| m.caches.cache::<PageCache>().get(&old_key).cloned())
        {
            ui.memory_mut(|m| m.caches.cache::<PageCache>().set(old_key, old.clone()));
            return Some(old);
        }
    }
    item
}

/// Read-only previews share the viewer's render queue and texture cache,
/// with an independent page number and no changes to the reading position.
pub(crate) fn preview_page(
    ui: &Ui,
    file: &Attachment,
    page: usize,
) -> Result<Option<(usize, TextureHandle)>> {
    ensure!(is_pdf(file), "This file is not a PDF");
    ensure!(page > 0, "PDF page numbers start at 1");
    let mut view = Position {
        page,
        ..Position::default()
    };
    load(ui, &file.bytes, &mut view)
        .and_then(|render| render.result.get().cloned())
        .transpose()
        .map_err(anyhow::Error::msg)
}

// The reading position belongs to the pane, not the document's edit history.
#[derive(Clone)]
struct Position {
    page: usize,
    find: Option<search::Find>,
    count: Option<usize>,
    zoom: u16,
    marking: bool,
    last_render: Option<(usize, Id)>,
}

impl Default for Position {
    fn default() -> Self {
        Self {
            page: 1,
            find: None,
            count: None,
            zoom: 100,
            marking: false,
            last_render: None,
        }
    }
}

fn group(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(theme::palette().sidebar)
        .inner_margin(2)
        .corner_radius(7)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            ui.horizontal(draw);
        });
}

impl Position {
    fn navigation(&mut self, ui: &mut Ui) {
        group(ui, |ui| {
            if tool(
                ui,
                Icon::ChevronLeft,
                "Previous PDF page",
                false,
                self.page > 1,
            )
            .clicked()
            {
                self.page -= 1;
            }
            // A search can open a later page before any raster has loaded.
            let count = self.count.unwrap_or(self.page);
            let number = ui
                .add_sized(
                    [38., 24.],
                    egui::DragValue::new(&mut self.page)
                        .range(1..=count)
                        .update_while_editing(false),
                )
                .accessible_name("PDF page number")
                .on_hover_text("Click to enter a page number");
            crate::editor::block_field(&number);
            let total = self
                .count
                .map_or_else(|| "/ …".to_owned(), |n| format!("/ {n}"));
            ui.add_sized(
                [40., 24.],
                egui::Label::new(
                    RichText::new(&total)
                        .size(12.5)
                        .color(theme::palette().muted),
                )
                .truncate(),
            )
            .on_hover_text(total);
            if tool(
                ui,
                Icon::ChevronRight,
                "Next PDF page",
                false,
                self.page < count,
            )
            .clicked()
            {
                self.page += 1;
            }
        });
    }

    fn zoom_controls(&mut self, ui: &mut Ui) {
        group(ui, |ui| {
            if tool(ui, Icon::Minus, "Zoom out", false, self.zoom > 50).clicked() {
                self.zoom -= 25;
            }
            if ui
                .add_sized(
                    [50., 24.],
                    Button::new(RichText::new(format!("{}%", self.zoom)).size(13.))
                        .frame_when_inactive(false),
                )
                .accessible_name("Fit PDF to width")
                .on_hover_text("Fit to width")
                .clicked()
            {
                self.zoom = 100;
            }
            if tool(ui, Icon::Plus, "Zoom in", false, self.zoom < 300).clicked() {
                self.zoom += 25;
            }
        });
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        file: &Arc<Attachment>,
        locked: bool,
    ) -> (Option<Event>, bool, bool) {
        let mut event = None;
        let mut add_note = false;
        let mut create_excerpt = false;
        let width = ui.available_width();
        let compact = width < 518.;
        let annotations = !locked && width >= 212.;
        let find_button = width >= 150.;
        let controls_width = if compact { 0. } else { 282. };
        let title_width = (width
            - controls_width
            - if annotations { 108. } else { 36. }
            - if find_button { 34. } else { 0. })
        .max(28.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.allocate_ui_with_layout(
                vec2(title_width, if compact { 28. } else { 34. }),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(title_width);
                    ui.add(theme::icon(ui, Icon::FileText, 17.).tint(theme::palette().accent));
                    ui.add(
                        egui::Label::new(
                            RichText::new(&file.name)
                                .font(theme::bold(13.5))
                                .color(theme::palette().ink),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&file.name);
                },
            );
            if !compact {
                self.navigation(ui);
                self.zoom_controls(ui);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                menu::trigger(
                    Button::image(
                        theme::icon(ui, Icon::Ellipsis, 16.).tint(theme::palette().muted),
                    )
                    .min_size(vec2(28., 28.))
                    .frame_when_inactive(false),
                )
                .ui(ui, |ui| {
                    if !find_button && menu::action(ui, Icon::Search, "Find in PDF").clicked() {
                        self.toggle_find();
                        ui.close();
                    }
                    if menu::action(ui, Icon::ExternalLink, "Open externally").clicked() {
                        event = Some(Event::Open(file.clone()));
                        ui.close();
                    }
                    if menu::action(ui, Icon::Download, "Save original…").clicked() {
                        event = Some(Event::Save(file.clone()));
                        ui.close();
                    }
                    if !locked && !annotations {
                        if menu::action(
                            ui,
                            Icon::Glyph("highlighter"),
                            if self.marking {
                                "Stop highlighting"
                            } else {
                                "Highlight"
                            },
                        )
                        .clicked()
                        {
                            self.marking = !self.marking;
                            ui.close();
                        }
                        if menu::action(ui, Icon::Glyph("sticky-note-plus"), "Add note").clicked() {
                            add_note = true;
                            ui.close();
                        }
                    }
                    if !locked {
                        ui.separator();
                        if menu::action(ui, Icon::Glyph("crop"), "Create excerpt…").clicked() {
                            create_excerpt = true;
                            ui.close();
                        }
                        if menu::action(ui, Icon::FolderOpen, "Replace PDF…").clicked() {
                            event = Some(Event::Pick(FileSlot::Pdf));
                            ui.close();
                        }
                    }
                })
                .0
                .accessible_name("PDF options")
                .on_hover_text("PDF options");
                if annotations {
                    add_note = tool(ui, Icon::Glyph("sticky-note-plus"), "Add note", false, true)
                        .clicked();
                    if tool(
                        ui,
                        Icon::Glyph("highlighter"),
                        "Highlight · drag across the page",
                        self.marking,
                        true,
                    )
                    .clicked()
                    {
                        self.marking = !self.marking;
                    }
                }
                if find_button
                    && tool(ui, Icon::Search, "Find in PDF", self.find.is_some(), true).clicked()
                {
                    self.toggle_find();
                }
            });
        });
        if compact {
            if width >= 278. {
                ui.horizontal(|ui| {
                    self.navigation(ui);
                    self.zoom_controls(ui);
                });
            } else {
                self.navigation(ui);
                self.zoom_controls(ui);
            }
        }
        (event, add_note, create_excerpt)
    }
}

fn viewport_height(ui: &Ui) -> f32 {
    let pane = ui
        .clip_rect()
        .height()
        .min(ui.ctx().content_rect().height());
    (pane * 0.72)
        .min(ui.available_width() * 1.32)
        .clamp(264., 820.)
}

pub(super) trait PdfUi {
    fn show(
        &mut self,
        ui: &mut Ui,
        file: &mut Option<Arc<Attachment>>,
        locked: bool,
        block: Option<crate::model::Id>,
    ) -> Option<Event>;
}

impl PdfUi for State {
    fn show(
        &mut self,
        ui: &mut Ui,
        file: &mut Option<Arc<Attachment>>,
        locked: bool,
        block: Option<crate::model::Id>,
    ) -> Option<Event> {
        let Some(file) = file else {
            let icon = theme::icon(ui, Icon::FileText, 18.).tint(theme::palette().accent);
            if locked {
                ui.horizontal(|ui| {
                    ui.add(icon);
                    ui.weak("No PDF attached");
                });
                return None;
            }
            let button = Button::new((
                icon,
                RichText::new("Choose PDF…").font(theme::bold(14.)),
                egui::Atom::grow(),
                theme::icon(ui, Icon::FolderOpen, 16.).tint(theme::palette().muted),
            ))
            .gap(9.)
            .fill(theme::palette().paper)
            .corner_radius(7)
            .min_size(vec2(ui.available_width(), 46.))
            .truncate();
            return ui
                .add(button)
                .accessible_name("Choose PDF")
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
                .then_some(Event::Pick(FileSlot::Pdf));
        };
        let id = ui.make_persistent_id(("pdf-position", file.bytes.identity()));
        let mut view = ui.data(|d| d.get_temp::<Position>(id)).unwrap_or_default();
        if let Some(block) = block {
            view.receive_search(ui.ctx(), block);
        }
        if locked {
            view.marking = false;
        }
        let (mut event, add_note, create_excerpt) = view.toolbar(ui, file, locked);
        if !locked {
            use parchment_core::widgets::pdf::Excerpt;
            if let excerpt::Edit::Apply(page, region) =
                excerpt::crop(ui, file, view.page, Excerpt::FULL, create_excerpt)
            {
                event = Some(Event::InsertExcerpt(Excerpt {
                    source: block,
                    page,
                    region,
                }));
            }
        }
        view.find_bar(ui, file, true);
        let mark = self.viewport(ui, file, &mut view, viewport_height(ui));
        self.annotations(
            ui,
            view.page,
            mark.map(Some).or_else(|| add_note.then_some(None)),
            locked,
        );
        ui.data_mut(|d| d.insert_temp(id, view));
        event
    }
}

trait PageUi {
    fn viewport(
        &self,
        ui: &mut Ui,
        file: &Attachment,
        view: &mut Position,
        height: f32,
    ) -> Option<[u16; 4]>;
    fn sheet(
        &self,
        ui: &mut Ui,
        image: &TextureHandle,
        view: &Position,
        height: f32,
    ) -> Option<[u16; 4]>;
    fn annotations(
        &mut self,
        ui: &mut Ui,
        page: usize,
        add: Option<Option<[u16; 4]>>,
        locked: bool,
    );
}

impl PageUi for State {
    fn viewport(
        &self,
        ui: &mut Ui,
        file: &Attachment,
        view: &mut Position,
        height: f32,
    ) -> Option<[u16; 4]> {
        let mut add = None;
        let id = ui.make_persistent_id(("pdf-view", file.bytes.identity()));

        // The parent is itself a scrollable block editor. Its remaining space
        // can be zero even for a tall visible page. Reserve a definite viewport
        // before constructing the inner scroller, including while rendering.
        let size = vec2(ui.available_width().max(1.), height);
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        if ui.is_rect_visible(area) {
            ui.painter().rect_filled(area, 6, theme::palette().sidebar);
            let mut canvas = ui.new_child(
                UiBuilder::new()
                    .id_salt(id)
                    .max_rect(area)
                    .layout(Layout::top_down(Align::Min)),
            );
            canvas.shrink_clip_rect(area);
            let job = load(&canvas, &file.bytes, view);
            match job.as_ref().and_then(|render| render.result.get()) {
                Some(Ok((count, texture))) => {
                    if view.count != Some(*count) {
                        view.count = Some(*count);
                        // Refresh the toolbar even if the pointer isn't moving.
                        ui.ctx().request_repaint();
                    }
                    add = self.sheet(&mut canvas, texture, view, area.height());
                }
                Some(Err(message)) => {
                    canvas.vertical_centered(|ui| {
                        ui.add_space((area.height() * 0.5 - 45.).max(0.));
                        ui.add(
                            theme::icon(ui, Icon::Glyph("file-exclamation-point"), 22.)
                                .tint(theme::palette().danger),
                        );
                        ui.label(RichText::new("Cannot display this PDF").font(theme::bold(14.)));
                        ui.add(
                            egui::Label::new(
                                RichText::new(message)
                                    .size(13.)
                                    .color(theme::palette().muted),
                            )
                            .wrap(),
                        );
                    });
                }
                None => {
                    egui::Spinner::new().paint_at(
                        &canvas,
                        Rect::from_center_size(area.center(), vec2(20., 20.)),
                    );
                }
            }
        }
        add
    }

    fn sheet(
        &self,
        ui: &mut Ui,
        image: &TextureHandle,
        view: &Position,
        height: f32,
    ) -> Option<[u16; 4]> {
        const INSET: f32 = 8.;
        let mut added = None;
        let mark = Color32::from_rgba_unmultiplied(246, 185, 16, 99);
        egui::ScrollArea::new([view.zoom > 100, true])
            .id_salt(("pdf-sheet", view.page))
            .min_scrolled_width(0.)
            .min_scrolled_height(0.)
            .max_height(height)
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let fit = (viewport.width() - 2. * INSET).max(1.);
                let scaled = fit * f32::from(view.zoom) / 100.;
                let size = vec2(scaled, (scaled / image.aspect_ratio()).clamp(1., 65536.));
                let (space, _) = ui.allocate_exact_size(
                    viewport.size().max(size + egui::Vec2::splat(2. * INSET)),
                    Sense::hover(),
                );
                let rect = Rect::from_center_size(space.center(), size);
                egui::Image::new(image).paint_at(ui, rect);
                for r in self
                    .notes
                    .iter()
                    .filter(|n| n.page == view.page)
                    .filter_map(|n| n.region)
                {
                    ui.painter().rect_filled(region(rect, r), 2.0, mark);
                }
                if view.marking {
                    let hit = ui
                        .interact(
                            rect,
                            ui.make_persistent_id("pdf-highlight"),
                            Sense::click_and_drag(),
                        )
                        .on_hover_cursor(CursorIcon::Crosshair);
                    let drag = hit.id.with("region");
                    if let (Some(delta), Some(end)) =
                        (hit.total_drag_delta(), hit.interact_pointer_pos())
                    {
                        let selection = Rect::from_two_pos(end - delta, end).intersect(rect);
                        ui.painter().rect_filled(selection, 2.0, mark);
                        ui.data_mut(|d| d.insert_temp(drag, selection));
                    }
                    if hit.drag_stopped() {
                        let selection = ui.data_mut(|d| {
                            let old = d.get_temp::<Rect>(drag);
                            d.remove::<Rect>(drag);
                            old
                        });
                        added = selection.and_then(|r| normalize(rect, r));
                    }
                }
            });
        added
    }

    fn annotations(
        &mut self,
        ui: &mut Ui,
        page: usize,
        add: Option<Option<[u16; 4]>>,
        locked: bool,
    ) {
        if let Some(region) = add {
            self.notes.push(Note {
                page,
                region,
                text: String::new(),
            });
        }
        let mut remove = None;
        let len = self.notes.len();
        for (i, note) in self
            .notes
            .iter_mut()
            .enumerate()
            .filter(|(_, n)| n.page == page)
        {
            if locked && note.text.is_empty() {
                continue;
            }
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    let (icon, tint, label) = if note.region.is_some() {
                        ("highlighter", Color32::from_rgb(255, 193, 71), "Highlight")
                    } else {
                        ("sticky-note", theme::palette().muted, "Note")
                    };
                    ui.add(theme::icon(ui, Icon::Glyph(icon), 15.).tint(tint))
                        .on_hover_text(label);
                    if locked {
                        ui.add(egui::Label::new(&note.text).wrap().selectable(true));
                        return;
                    }
                    let field = ui
                        .add(
                            theme::search_field_size(&mut note.text, "Add a comment…", 13.5)
                                .desired_width(
                                    (ui.available_width()
                                        - crate::dialog::ICON_BUTTON_SIZE
                                        - ui.spacing().item_spacing.x)
                                        .max(1.0),
                                ),
                        )
                        .accessible_name(label);
                    if add.is_some() && i + 1 == len {
                        field.request_focus();
                    }
                    crate::editor::block_field(&field);
                    if tool(ui, Icon::X, "Remove annotation", false, true).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            self.notes.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn rendered_page_reserves_reading_space_even_at_the_end_of_the_outer_editor() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let bytes: crate::model::Media = (&b"%PDF-fixture"[..]).into();
        let mut file = Some(Arc::new(Attachment {
            name: "A very long document title with several words and a revision number.pdf".into(),
            bytes: bytes.clone(),
        }));
        let paper = ctx.load_texture(
            "paper",
            egui::ColorImage::filled([350, 520], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let mut state = State::default();
        for width in [760., 518., 302., 210.] {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1100., 900.))),
                    ..Default::default()
                },
                |ui| {
                    let key = Id::unique(("pdf-render", bytes.identity(), 1_usize, 1920_u32));
                    let ready = Arc::new(Render {
                        bytes: bytes.clone(),
                        result: OnceLock::from(Ok((210, paper.clone()))),
                    });
                    ui.memory_mut(|m| m.caches.cache::<PageCache>().set(key, ready));
                    // A nested block has almost no remaining layout height before
                    // children expand it. ScrollArea's 64 pt minimum used to win.
                    let mut block = ui.new_child(
                        UiBuilder::new()
                            .max_rect(Rect::from_min_size(pos2(14., 20.), vec2(width, 10.)))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    state.show(&mut block, &mut file, false, None);
                    assert!(
                        block.min_rect().width() <= width + 1.,
                        "{width} {:?}",
                        block.min_rect()
                    );
                },
            );
            let clip = output
                .shapes
                .iter()
                .find(|s| s.shape.texture_id() == paper.id())
                .expect("PDF page painted inside its viewport")
                .clip_rect;
            assert!(
                clip.height() >= if width >= 518. { 500. } else { 250. },
                "{width} {clip:?}"
            );
            output.drop_without_applying_deltas();
        }
    }

    #[test]
    fn highlights_stay_aligned_across_zoom_and_pane_changes() {
        let sheet = Rect::from_min_size(pos2(20.0, 10.0), vec2(100.0, 200.0));
        let bounds = normalize(
            sheet,
            Rect::from_two_pos(pos2(70.0, 160.0), pos2(30.0, 60.0)),
        )
        .unwrap();
        assert_eq!(bounds, [1000, 2500, 5000, 7500]);
        let enlarged = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 400.0));
        assert_eq!(
            region(enlarged, bounds),
            Rect::from_min_max(pos2(20.0, 100.0), pos2(100.0, 300.0))
        );
        let state = State {
            notes: vec![Note {
                page: 7,
                region: Some(bounds),
                text: "Invoice totals".into(),
            }],
        };
        let data = serde_json::to_string(&state).unwrap();
        assert_eq!(serde_json::from_str::<State>(&data).unwrap(), state);
        assert_eq!(state.search_text(), "Invoice totals");
    }

    #[test]
    fn drawing_a_highlight_commits_once_on_release() {
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "paper",
            egui::ColorImage::filled([100, 100], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let position = Position {
            marking: true,
            ..Default::default()
        };
        let state = State::default();
        let frame = |events| {
            let mut mark = None;
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(300.0);
                    mark = state.sheet(ui, &texture, &position, 260.0);
                },
            )
            .drop_without_applying_deltas();
            mark
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let (a, b) = (pos2(32.0, 45.0), pos2(154.0, 110.0));
        assert_eq!(frame(vec![egui::Event::PointerMoved(a)]), None);
        assert_eq!(frame(vec![button(a, true)]), None);
        assert_eq!(frame(vec![egui::Event::PointerMoved(b)]), None);
        let [x0, y0, x1, y1] = frame(vec![button(b, false)]).unwrap();
        assert!(x1 > x0 && y1 > y0);
        assert_eq!(frame(vec![]), None);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn renders_the_requested_page_offline() -> Result<()> {
        // Not all cargo-only development shells include the runtime helpers.
        #[cfg(target_os = "linux")]
        if ["pdfinfo", "pdftoppm"]
            .iter()
            .any(|bin| Command::new(bin).arg("-v").output().is_err())
        {
            return Ok(());
        }
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in [
            "/Type/Catalog/Pages 2 0 R",
            "/Type/Pages/Kids [3 0 R 4 0 R]/Count 2",
            "/Type/Page/Parent 2 0 R/MediaBox [0 0 200 100]/Resources <<>>",
            "/Type/Page/Parent 2 0 R/MediaBox [0 0 100 200]/Resources <<>>",
        ]
        .iter()
        .enumerate()
        {
            offsets.push(pdf.len());
            writeln!(pdf, "{} 0 obj\n<< {body} >>\nendobj", i + 1)?;
        }
        let start = pdf.len();
        writeln!(pdf, "xref\n0 5\n0000000000 65535 f ")?;
        for pos in offsets {
            writeln!(pdf, "{pos:010} 00000 n ")?;
        }
        writeln!(
            pdf,
            "trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
        )?;
        let (count, image) = render(&pdf, 2, 1800, || false)?;
        assert_eq!(count, 2);
        assert!(image.height() > image.width());
        Ok(())
    }
}
