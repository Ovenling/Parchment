//! Local image drafts belong to one thread. Neither decoding a clipboard
//! image nor reopening a transcript may block the next keystroke.
use super::*;
use egui::{ColorImage, TextureHandle};
use std::sync::OnceLock;

const SIZE: f32 = 58.;
const GAP: f32 = 6.;
pub(super) const ROW_GAP: f32 = 3.;

struct Pending {
    count: usize,
    result: mpsc::Receiver<Result<Vec<String>>>,
}

#[derive(Default)]
pub(in crate::app::ai) struct Draft {
    images: Vec<String>,
    pending: VecDeque<Pending>,
    thumbnails: Thumbnails,
}

impl Draft {
    pub(in crate::app::ai) fn is_empty(&self) -> bool {
        self.images.is_empty() && self.pending.is_empty()
    }

    pub(super) fn can_send(&self, text: &str) -> bool {
        self.pending.is_empty() && (!text.trim().is_empty() || !self.images.is_empty())
    }

    pub(super) fn height(&self) -> f32 {
        if self.is_empty() { 0. } else { SIZE + ROW_GAP }
    }

    pub(super) fn take(&mut self) -> Arc<[String]> {
        debug_assert!(self.pending.is_empty());
        std::mem::take(self).images.into()
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        count: usize,
        load: impl FnOnce() -> Result<Vec<String>> + Send + 'static,
    ) -> Result<()> {
        let used = self.images.len() + self.pending.iter().map(|p| p.count).sum::<usize>();
        ensure!(
            used + count <= context::MAX_IMAGES,
            "Attach up to {} images per message.",
            context::MAX_IMAGES
        );
        let (tx, result) = mpsc::channel();
        let wake = ctx.clone();
        thread::Builder::new()
            .name("chat-images".into())
            .spawn(move || {
                let _ = tx.send(load());
                wake.request_repaint();
            })?;
        self.pending.push_back(Pending { count, result });
        ctx.request_repaint();
        Ok(())
    }

    fn poll(&mut self) -> Result<()> {
        while let Some(next) = self.pending.front() {
            let images = match next.result.try_recv() {
                Err(mpsc::TryRecvError::Empty) => break,
                Err(_) => Err(anyhow::anyhow!("Image import interrupted")),
                Ok(result) => result,
            };
            self.pending.pop_front();
            self.images.extend(images?);
        }
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if self.is_empty() {
            return;
        }
        if self.images.is_empty() {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), SIZE),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_height(SIZE);
                    ui.spinner();
                    ui.weak("Preparing images…");
                },
            );
        } else if let Some(index) = self.thumbnails.show(ui, &self.images, true) {
            self.images.remove(index);
            self.thumbnails.0.remove(index);
            ui.memory_mut(|m| m.request_focus(composer::field_id()));
            ui.ctx().request_repaint();
        }
    }
}

type Preview = Arc<OnceLock<Option<TextureHandle>>>;

#[derive(Default)]
pub(in crate::app::ai) struct Thumbnails(Vec<Preview>);

fn preview(ctx: &egui::Context, url: &str, decode: fn(&str) -> Result<ColorImage>) -> Preview {
    let result = Arc::new(OnceLock::new());
    let weak = Arc::downgrade(&result);
    let ctx = ctx.clone();
    let url = url.to_owned();
    let started = thread::Builder::new()
        .name("chat-preview".into())
        .spawn(move || {
            let pixels = decode(&url).ok();
            if let Some(slot) = weak.upgrade() {
                let texture =
                    pixels.map(|p| ctx.load_texture("chat-image", p, egui::TextureOptions::LINEAR));
                let _ = slot.set(texture);
                ctx.request_repaint();
            }
        });
    if started.is_err() {
        let _ = result.set(None);
    }
    result
}

// Use the existing thumbnail immediately. Decode the larger attachment only
// for the open picture and release it when the modal or conversation closes.
fn lightbox(ui: &Ui, id: egui::Id, clicked: bool, url: &str, thumb: &TextureHandle) {
    type Open = egui::cache::FramePublisher<egui::Id, Preview>;
    let modal = id.with("attached-image");
    let full = if clicked {
        ui.memory_mut(|m| m.surrender_focus(composer::field_id()));
        preview(ui.ctx(), url, images::full_size)
    } else if let Some(full) = ui.memory_mut(|m| m.caches.cache::<Open>().get(&modal).cloned()) {
        full
    } else {
        return;
    };
    let texture = full.get().and_then(Option::as_ref).unwrap_or(thumb);
    if dialog::image_lightbox(ui, modal, texture, "Attached image") {
        ui.memory_mut(|m| m.caches.cache::<Open>().set(modal, full));
    }
}

impl Thumbnails {
    pub(super) fn show(&mut self, ui: &mut Ui, images: &[String], editable: bool) -> Option<usize> {
        let count = images.len().min(context::MAX_IMAGES);
        if count == 0 {
            return None;
        }
        let side = ((ui.available_width() + GAP) / count as f32 - GAP).clamp(20., SIZE);
        let (row, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), SIZE), egui::Sense::hover());
        if !ui.is_rect_visible(row) {
            return None;
        }
        // Keep the text field and Send button IDs stable as individual
        // thumbnails finish loading in the middle of a press.
        let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt("image-strip").max_rect(row));
        let mut remove = None;
        for (index, url) in images.iter().take(count).enumerate() {
            if index == self.0.len() {
                self.0.push(preview(ui.ctx(), url, images::thumbnail));
            }
            let rect = Rect::from_min_size(
                row.min + vec2(index as f32 * (side + GAP), 0.),
                vec2(side, side),
            );
            ui.painter().rect_filled(rect, 6., theme::palette().sidebar);
            match self.0[index].get() {
                Some(Some(texture)) => {
                    let size = texture.size_vec2();
                    let target = size * (side / size.max_elem());
                    egui::Image::from_texture(texture)
                        .corner_radius(5)
                        .paint_at(ui, Rect::from_center_size(rect.center(), target));
                    let response = ui
                        .interact(
                            rect,
                            ui.make_persistent_id(("image", texture.id())),
                            egui::Sense::click(),
                        )
                        .accessible_name(format!("Preview image {}", index + 1))
                        .on_hover_cursor(egui::CursorIcon::ZoomIn);
                    lightbox(ui, response.id, response.clicked(), url, texture);
                }
                Some(None) => {
                    theme::icon(ui, Icon::Glyph("image-off"), 18.).paint_at(ui, rect.shrink(7.));
                }
                None => {
                    egui::Spinner::new().size(16.).paint_at(ui, rect);
                }
            }
            if editable {
                // Keep a tap on the centre of a thumbnail clear of Remove.
                let hit = (side * 0.48).min(if theme::touch(ui.ctx()) { 28. } else { 21. });
                let at = rect.right_top() + vec2(-hit * 0.5 + 2., hit * 0.5 - 2.);
                ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                ui.spacing_mut().interact_size = vec2(hit, hit);
                let button = Button::image(theme::icon(ui, Icon::Glyph("x"), 13.))
                    .fill(theme::palette().control)
                    .corner_radius(12);
                if ui
                    .place(Rect::from_center_size(at, vec2(hit, hit)), button)
                    .accessible_name(format!("Remove image {}", index + 1))
                    .on_hover_text("Remove image")
                    .clicked()
                {
                    remove = Some(index);
                }
            }
        }
        remove
    }
}

impl Notebook {
    pub(super) fn receive_chat_images(&mut self, ui: &Ui) {
        if let Err(e) = self.ai.photos.poll() {
            self.status = Some(Notice::error("Couldn’t attach image", format!("{e:#}")));
            ui.ctx().request_repaint();
        }
        if !ui.memory(|m| m.has_focus(composer::field_id())) {
            return;
        }
        let mut pasted = Vec::<Arc<ColorImage>>::new();
        ui.input_mut(|i| {
            i.events.retain(|event| {
                if let egui::Event::PasteImage(image) = event {
                    pasted.push(image.clone());
                    return false;
                }
                true
            })
        });
        if !pasted.is_empty()
            && let Err(e) = self.ai.photos.start(ui.ctx(), pasted.len(), move || {
                pasted.iter().map(|image| images::pasted(image)).collect()
            })
        {
            self.status = Some(Notice::error("Couldn’t paste image", e.to_string()));
        }
    }

    pub(super) fn chat_image_drop(&mut self, ui: &Ui, frame: &egui::Response) {
        #[cfg(target_os = "android")]
        crate::app::android::image_target(
            ui.ctx(),
            frame,
            composer::field_id(),
            self.ai.threads.current(),
        );
        let Some((pos, paths)) = &self.file_drag else {
            return;
        };
        let over = pos.is_some_and(|pos| {
            frame.interact_rect.contains(pos) && ui.ctx().layer_id_at(pos) == Some(frame.layer_id)
        });
        if !over {
            return;
        }
        ui.painter().rect_stroke(
            frame.rect,
            10.,
            egui::Stroke::new(1.5, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
        if !paths.is_empty() {
            let (_, paths) = self.file_drag.take().unwrap();
            if let Err(e) = self
                .ai
                .photos
                .start(ui.ctx(), paths.len(), move || images::dropped(paths))
            {
                self.status = Some(Notice::error("Couldn’t attach image", e.to_string()));
            }
            self.ai.focus = true;
        }
    }
}
