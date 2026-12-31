//! Files and inline images share the caption editor and attachment menu.
use std::sync::{Arc, OnceLock, Weak, mpsc};

use eframe::egui::{
    self, Button, Color32, CursorIcon, Key, Rect, Sense, Stroke, TextureHandle, Ui, Vec2,
    cache::FramePublisher, vec2,
};

use super::{find::Highlights, input, picker};
use crate::{
    dialog, menu,
    model::{Attachment, Block, BlockKind, RichText},
    theme::{self, Icon},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MediaAction {
    Save,
    Open,
    Replace,
    Remove,
    Exit,
    SelectPage,
}

// Key by the backing allocation rather than hashing megabytes on every frame.
// Retaining the Arc prevents address reuse, even during undo or replacement.
struct Preview {
    bytes: crate::model::Media,
    texture: OnceLock<Option<TextureHandle>>,
}

type Previews = FramePublisher<usize, Arc<Preview>>;
type Job = (egui::Context, Weak<Preview>);

fn upload(ctx: &egui::Context, image: egui::ColorImage) -> TextureHandle {
    ctx.load_texture(
        "inline-image",
        image,
        egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
    )
}

pub(crate) fn cache(ctx: &egui::Context, bytes: crate::model::Media, preview: egui::ColorImage) {
    let key = bytes.identity();
    let item = Arc::new(Preview {
        bytes,
        texture: OnceLock::from(Some(upload(ctx, preview))),
    });
    ctx.memory_mut(|m| m.caches.cache::<Previews>().set(key, item));
}

fn worker(video: Option<&'static str>) -> mpsc::Sender<Job> {
    let (send, receive) = mpsc::channel::<Job>();
    let _ = std::thread::Builder::new()
        .name("inline-images".into())
        .spawn(move || {
            for (ctx, ticket) in receive {
                let Some(item) = ticket.upgrade() else {
                    continue;
                };
                let texture = item
                    .bytes
                    .load()
                    .and_then(|bytes| {
                        #[cfg(target_os = "linux")]
                        if let Some(video) = video {
                            return crate::gallery_media::movie::poster(&bytes, video);
                        }
                        #[cfg(not(target_os = "linux"))]
                        let _ = video;
                        if matches!(image::guess_format(&bytes), Ok(image::ImageFormat::Gif)) {
                            let frame = crate::gallery_media::frames(&bytes)?
                                .next()
                                .ok_or_else(|| anyhow::anyhow!("Empty GIF"))??;
                            crate::attachments::thumbnail(frame.into_buffer().into())
                        } else {
                            crate::attachments::preview(&bytes)
                        }
                    })
                    .ok()
                    .map(|image| upload(&ctx, image));
                let _ = item.texture.set(texture);
                ctx.request_repaint();
            }
        });
    send
}

pub(crate) fn widget_texture(ui: &Ui, bytes: &crate::model::Media) -> Option<TextureHandle> {
    preview(ui, bytes, false, None)?.texture.get()?.clone()
}

// The gallery already checks the visibility of its viewport. Its neighbors
// have no layout rect of their own, but use the same decode jobs and textures.
pub(crate) fn gallery_texture(
    ui: &Ui,
    bytes: &crate::model::Media,
    video: Option<&'static str>,
) -> std::task::Poll<Option<TextureHandle>> {
    use std::task::Poll;
    let item = preview(ui, bytes, true, video).expect("explicit preview");
    item.texture
        .get()
        .cloned()
        .map_or(Poll::Pending, Poll::Ready)
}

fn preview(
    ui: &Ui,
    bytes: &crate::model::Media,
    open: bool,
    video: Option<&'static str>,
) -> Option<Arc<Preview>> {
    let key = bytes.identity();
    let cached = ui.memory_mut(|m| m.caches.cache::<Previews>().get(&key).cloned());
    // Don't decode an entire photo album on page open.
    let region = Rect::from_min_size(
        ui.next_widget_position(),
        vec2(ui.available_width(), 1200.0),
    );
    if !open && !ui.is_rect_visible(region) {
        return cached;
    }
    let item = cached.unwrap_or_else(|| {
        let item = Arc::new(Preview {
            bytes: bytes.clone(),
            texture: OnceLock::new(),
        });
        let queue = ui.data_mut(|d| {
            d.get_temp_mut_or_insert_with(egui::Id::unique(("inline-image-worker", video)), || {
                worker(video)
            })
            .clone()
        });
        if queue
            .send((ui.ctx().clone(), Arc::downgrade(&item)))
            .is_err()
        {
            let _ = item.texture.set(None);
        }
        item
    });
    ui.memory_mut(|m| m.caches.cache::<Previews>().set(key, item.clone()));
    Some(item)
}

// Remember aspect ratios after offscreen textures have been released. Reserve
// space from the image header while the worker decodes the original.
pub(crate) fn dimensions(
    ui: &Ui,
    bytes: &crate::model::Media,
    ready: Option<&TextureHandle>,
) -> Vec2 {
    type Sizes = FramePublisher<usize, (crate::model::Media, Vec2)>;
    let key = bytes.identity();
    let size = ready
        .map(TextureHandle::size_vec2)
        .or_else(|| ui.memory_mut(|m| m.caches.cache::<Sizes>().get(&key).map(|(_, size)| *size)))
        .or_else(|| {
            // Gallery layout can ask for many offscreen dimensions. Try
            // the small prefix first. Large EXIF headers require more.
            let header = bytes.header().ok()?;
            header_size(header).or_else(|| {
                if header.len() == bytes.len() {
                    return None;
                }
                header_size(&bytes.load().ok()?)
            })
        })
        .unwrap_or(vec2(300.0, 90.0));
    ui.memory_mut(|m| m.caches.cache::<Sizes>().set(key, (bytes.clone(), size)));
    size
}

fn header_size(bytes: &[u8]) -> Option<Vec2> {
    use image::{ImageDecoder, metadata::Orientation};
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    // The worker applies EXIF orientation. Reserve the same shape
    // up front so portrait phone photos fit their masonry tiles.
    let rotated = matches!(
        decoder.orientation(),
        Ok(Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH)
    );
    let (x, y) = if rotated {
        (height, width)
    } else {
        (width, height)
    };
    Some(vec2(x as f32, y as f32))
}

fn image(
    ui: &mut Ui,
    file: &Attachment,
    width: &mut Option<u16>,
    action: &mut Option<MediaAction>,
    locked: bool,
) -> egui::Response {
    // Discard the modal on navigation instead of reopening it when the user
    // next visits this page.
    type Expanded = FramePublisher<egui::Id, bool>;
    let modal = ui.make_persistent_id("preview");
    let open = ui.memory_mut(|m| {
        m.caches
            .cache::<Expanded>()
            .get(&modal)
            .copied()
            .unwrap_or(false)
    });
    let item = preview(ui, &file.bytes, open, None);
    let texture = item.as_ref().and_then(|item| item.texture.get());
    if matches!(texture, Some(None)) {
        return file_button(ui, file, true, action);
    }
    let texture = texture.and_then(Option::as_ref);
    let natural = dimensions(ui, &file.bytes, texture);
    let ratio = natural.x / natural.y;
    let max = ui.available_width().min(ratio * 1200.0).max(1.0);
    let initial = width
        .map_or(natural.x.min(520.0 * ratio), f32::from)
        .min(max);
    let grip_id = ui.make_persistent_id("resize");
    let drag = if locked {
        // Locking a second pane during a resize cancels the local preview.
        ui.data_mut(|d| d.remove::<f32>(grip_id));
        None
    } else {
        ui.data(|d| d.get_temp::<f32>(grip_id))
    };
    let x = drag.unwrap_or(initial).min(max).max(1.0);
    let (rect, response) =
        ui.allocate_exact_size(vec2(x, (x / ratio).clamp(1.0, 1200.0)), Sense::click());
    let Some(texture) = texture else {
        if ui.is_rect_visible(rect) {
            ui.painter().rect_filled(rect, 6, theme::palette().surface);
            egui::Spinner::new()
                .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(18.0)));
        }
        return response;
    };
    egui::Image::new(texture)
        .corner_radius(9)
        .paint_at(ui, rect);
    let response = response
        .on_hover_cursor(CursorIcon::ZoomIn)
        .accessible_name(format!("Preview {}", file.name));
    if open || response.clicked() {
        let keep_open = dialog::image_lightbox(ui, modal, texture, &file.name);
        ui.memory_mut(|m| m.caches.cache::<Expanded>().set(modal, keep_open));
    }
    if locked {
        return response;
    }

    let edge = Rect::from_center_size(
        rect.right_center() - vec2(8.0, 0.0),
        vec2(16.0, rect.height().min(64.0)),
    );
    let grip = ui
        .interact(edge, grip_id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::ResizeHorizontal)
        .accessible_name("Resize image")
        .on_hover_text("Drag to resize · Double-click to reset");
    if response.hovered() || grip.hovered() || grip.has_focus() || grip.dragged() {
        let handle = Rect::from_center_size(edge.center(), vec2(6.0, edge.height().min(38.0)));
        ui.painter()
            .rect_filled(handle.expand(1.0), 4, Color32::from_black_alpha(150));
        ui.painter().rect_filled(
            handle,
            3,
            if grip.dragged() {
                theme::palette().accent
            } else {
                theme::palette().ink
            },
        );
    }
    // Preview the drag locally. Commit just once so a single Undo restores it.
    if let Some(delta) = grip.total_drag_delta() {
        let next = (initial + delta.x).clamp(64.0_f32.min(max), max);
        ui.data_mut(|d| d.insert_temp(grip_id, next));
        ui.ctx().request_repaint();
    } else if let Some(value) = drag {
        ui.data_mut(|d| d.remove::<f32>(grip_id));
        if grip.drag_stopped() {
            *width = Some(value.round().max(1.0) as u16);
        }
    } else if grip.double_clicked() {
        *width = None;
    }
    response
}

fn file_button(
    ui: &mut Ui,
    file: &Attachment,
    broken_image: bool,
    action: &mut Option<MediaAction>,
) -> egui::Response {
    let bytes = file.bytes.len();
    let size = if broken_image {
        "Preview unavailable".to_owned()
    } else if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f32 / 1048576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f32 / 1024.0)
    } else {
        format!("{bytes} B")
    };
    let icon = if broken_image {
        Icon::Image
    } else {
        Icon::FileText
    };
    let button = Button::new((
        theme::icon(ui, icon, 19.0).tint(theme::palette().accent),
        egui::RichText::new(&file.name).size(14.5),
        egui::Atom::grow(),
    ))
    .gap(9.0)
    .right_text((
        egui::RichText::new(size)
            .color(theme::palette().muted)
            .size(13.0),
        theme::icon(ui, Icon::Glyph("external-link"), 14.).tint(theme::palette().muted),
    ))
    .corner_radius(10)
    .stroke(Stroke::new(1.0, theme::palette().line))
    .truncate();
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding.x = 12.;
            ui.visuals_mut().widgets.inactive.weak_bg_fill = theme::palette().inspector;
            ui.visuals_mut().widgets.hovered.weak_bg_fill = theme::palette().surface;
            ui.add_sized([ui.available_width(), 46.0], button)
        })
        .inner
        .accessible_name(format!("Open {}", file.name))
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(&file.name);
    if response.clicked() {
        *action = Some(MediaAction::Open);
    }
    response
}

fn actions(ui: &mut Ui, action: &mut Option<MediaAction>, locked: bool) {
    for (icon, label, op) in [
        (Icon::ExternalLink, "Open externally", MediaAction::Open),
        (Icon::Download, "Save as…", MediaAction::Save),
    ] {
        if menu::action(ui, icon, label).clicked() {
            *action = Some(op);
            ui.close();
        }
    }
    if locked {
        return;
    }
    if menu::action(ui, Icon::FolderOpen, "Replace…").clicked() {
        *action = Some(MediaAction::Replace);
        ui.close();
    }
    ui.separator();
    if menu::danger(ui, Icon::Trash2, "Remove from page").clicked() {
        *action = Some(MediaAction::Remove);
        ui.close();
    }
}

fn caption(
    ui: &mut Ui,
    block: &mut Block,
    action: &mut Option<MediaAction>,
    locked: bool,
    marks: &Highlights,
) {
    let id = ui.make_persistent_id(if locked { "read-caption" } else { "caption" });
    let focus = ui.memory(|m| m.has_focus(id));
    if input::select_page_from_field(ui, id) {
        *action = Some(MediaAction::SelectPage);
    } else if focus
        && ui.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, Key::Enter)
                || input.consume_key(egui::Modifiers::NONE, Key::Escape)
        })
    {
        if locked {
            ui.memory_mut(|m| m.surrender_focus(id));
        } else {
            *action = Some(MediaAction::Exit);
        }
    }
    let mut value = block.text.plain();
    // &str is egui's immutable TextBuffer, so selection and Copy still work.
    let mut read_only;
    let edit = if locked {
        read_only = value.as_str();
        egui::TextEdit::singleline(&mut read_only)
            .align(egui::Align2::LEFT_CENTER)
            .font(egui::FontId::proportional(13.5))
    } else {
        theme::search_field_size(&mut value, "Add a caption…", 13.5)
    };
    let output = edit
        .id(id)
        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(5, 4)))
        .text_color(if focus {
            theme::palette().ink
        } else {
            theme::palette().muted
        })
        .desired_width((ui.available_width() - 38.0).max(1.0))
        .show(ui);
    marks.paint_field(ui, block.id, &output);
    let field = output
        .response
        .response
        .accessible_name("Attachment caption");
    if !locked && field.changed() {
        block.text = RichText::from_plain(value);
    }
    if field.has_focus() {
        picker::remember_local_undo(ui, &field);
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            )
        });
    }
    if action.is_some() {
        field.surrender_focus();
    }
}

pub(super) fn show(
    ui: &mut Ui,
    block: &mut Block,
    locked: bool,
    marks: &Highlights,
) -> Option<MediaAction> {
    let mut action = None;
    let width = ui.available_width();
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = vec2(4.0, 1.0);
        if let Some(file) = block.attachment.as_deref() {
            let response = match &mut block.kind {
                BlockKind::Image { width } => image(ui, file, width, &mut action, locked),
                _ => file_button(ui, file, false, &mut action),
            };
            menu::context(&response).show(|ui| actions(ui, &mut action, locked));
            ui.set_width(response.rect.width().max(200.0).min(width));
        } else if locked {
            ui.weak("Attachment unavailable");
        } else if ui.button("Replace unavailable attachment…").clicked() {
            action = Some(MediaAction::Replace);
        }
        ui.horizontal(|ui| {
            caption(ui, block, &mut action, locked, marks);
            if locked && block.attachment.is_none() {
                return;
            }
            ui.spacing_mut().button_padding = vec2(4.0, 2.0);
            let button =
                Button::image(theme::icon(ui, Icon::Ellipsis, 16.0).tint(theme::palette().muted))
                    .frame_when_inactive(false);
            menu::trigger(button)
                .ui(ui, |ui| actions(ui, &mut action, locked))
                .0
                .accessible_name("Attachment options")
                .on_hover_text("Attachment options");
        });
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Event;

    #[test]
    fn portrait_photo_reserves_the_rotated_size_before_texture_upload() -> anyhow::Result<()> {
        use image::{ImageEncoder, codecs::jpeg::JpegEncoder};
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new(&mut jpeg);
        // Little-endian TIFF directory with EXIF orientation 6.
        encoder.set_exif_metadata(vec![
            73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ])?;
        encoder.encode_image(&image::RgbImage::new(120, 60))?;
        let bytes = crate::model::Media::from(jpeg);
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            assert_eq!(dimensions(ui, &bytes, None), vec2(60., 120.));
        })
        .drop_without_applying_deltas();
        Ok(())
    }

    #[test]
    fn resize_previews_without_mutating_and_commits_on_release() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let file = Attachment {
            name: "Picture.png".into(),
            bytes: vec![42].into(),
        };
        cache(
            &ctx,
            file.bytes.clone(),
            egui::ColorImage::filled([320, 160], Color32::WHITE),
        );
        let frame = |width: &mut Option<u16>, events| {
            let mut rect = Rect::NOTHING;
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(240.0);
                    rect = image(ui, &file, width, &mut None, false).rect;
                },
            )
            .drop_without_applying_deltas();
            rect
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut width = None;
        let original = frame(&mut width, vec![]);
        assert_eq!(original.size(), vec2(240.0, 120.0));
        let start = original.right_center() - vec2(8.0, 0.0);
        let end = start - vec2(80.0, 0.0);
        assert_eq!(
            frame(&mut width, vec![Event::PointerMoved(start)]),
            original
        );
        frame(&mut width, vec![button(start, true)]);
        frame(&mut width, vec![Event::PointerMoved(end)]);
        assert_eq!(frame(&mut width, vec![]).size(), vec2(160.0, 80.0));
        assert_eq!(width, None);
        frame(&mut width, vec![button(end, false)]);
        assert_eq!(width, Some(160));
    }

    #[test]
    fn locked_caption_ignores_typing_and_paste() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut block = Block::of(BlockKind::File);
        block.text = RichText::from_plain("Saved caption");
        for events in [
            vec![],
            vec![Event::Text("one".into()), Event::Paste("two".into())],
        ] {
            let mut action = None;
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let id = ui.make_persistent_id("read-caption");
                    ui.memory_mut(|m| m.request_focus(id));
                    caption(ui, &mut block, &mut action, true, &Highlights::default());
                },
            )
            .drop_without_applying_deltas();
            assert_eq!(action, None);
            assert_eq!(block.text.plain(), "Saved caption");
        }
    }

    #[test]
    fn caption_selects_text_then_hands_a_second_select_all_to_the_page() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut block = Block::of(BlockKind::File);
        block.text = RichText::from_plain("Old caption");
        let frame = |block: &mut Block, events| {
            let mut action = None;
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(220.0);
                    let id = ui.make_persistent_id("caption");
                    ui.memory_mut(|m| m.request_focus(id));
                    caption(ui, block, &mut action, false, &Highlights::default());
                },
            )
            .drop_without_applying_deltas();
            action
        };
        let key = |pressed| Event::Key {
            key: Key::A,
            physical_key: None,
            modifiers: egui::Modifiers::COMMAND,
            pressed,
            repeat: false,
        };
        frame(&mut block, vec![]);
        assert_eq!(frame(&mut block, vec![key(true), key(false)]), None);
        frame(&mut block, vec![Event::Text("New".into())]);
        assert_eq!(block.text.plain(), "New");
        assert_eq!(frame(&mut block, vec![key(true), key(false)]), None);
        assert_eq!(
            frame(&mut block, vec![key(true), key(false)]),
            Some(MediaAction::SelectPage)
        );
    }
}
