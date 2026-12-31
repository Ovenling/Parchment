//! Decode only the opened gallery item. A single buffered frame provides
//! backpressure when playback is paused, and dropping the receiver cancels it.
use super::*;
use crate::gallery_media;
use anyhow::{Result, ensure};
use egui::{ColorImage, TextureHandle, TextureOptions};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

struct Frame {
    pixels: ColorImage,
    delay: Duration,
}

fn decode(item: &Item, format: Format, mut publish: impl FnMut(Frame) -> bool) -> Result<()> {
    let bytes = item.image.bytes.load()?;
    if let Format::Video(_demuxer) = format {
        #[cfg(target_os = "linux")]
        return gallery_media::movie::decode(&bytes, _demuxer, false, |pixels| {
            publish(Frame {
                pixels,
                delay: gallery_media::movie::DELAY,
            })
        });
        #[cfg(not(target_os = "linux"))]
        anyhow::bail!("Open this video in the system player.");
    }
    loop {
        let mut count = 0;
        for frame in gallery_media::frames(&bytes)? {
            let frame = frame?;
            let (n, d) = frame.delay().numer_denom_ms();
            let delay = Duration::from_secs_f64((n as f64 / d as f64 / 1000.).clamp(0.02, 60.));
            let image = frame.into_buffer();
            let image = if image.width().max(image.height()) > 2048 {
                image::DynamicImage::ImageRgba8(image)
                    .thumbnail(2048, 2048)
                    .into_rgba8()
            } else {
                image
            };
            let pixels = ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                &image,
            );
            count += 1;
            if !publish(Frame { pixels, delay }) {
                return Ok(());
            }
        }
        ensure!(count > 0, "No frames");
        if count == 1 {
            return Ok(());
        }
    }
}

#[derive(Clone)]
struct Player {
    receiver: Arc<Mutex<mpsc::Receiver<Result<Frame>>>>,
    texture: Option<TextureHandle>,
    deadline: f64,
    paused: bool,
    ended: bool,
    failed: bool,
}

impl Player {
    fn start(ui: &Ui, item: &Item, format: Format) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let item = item.clone();
        let _ = std::thread::Builder::new()
            .name("gallery-preview".into())
            .spawn(move || {
                // The context owns the receiver. Holding the context here
                // would keep a paused decoder alive after closing the window.
                let result = decode(&item, format, |frame| tx.send(Ok(frame)).is_ok());
                if let Err(e) = result {
                    let _ = tx.send(Err(e));
                }
            });
        Self {
            receiver: Arc::new(Mutex::new(rx)),
            texture: None,
            deadline: 0.,
            paused: ui.style().animation_time <= 0.,
            ended: false,
            failed: false,
        }
    }

    fn update(&mut self, ui: &Ui) {
        if self.ended || self.paused && self.texture.is_some() {
            return;
        }
        let now = ui.input(|i| i.time);
        if now < self.deadline {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(self.deadline - now));
            return;
        }
        match self.receiver.lock().unwrap().try_recv() {
            Ok(Ok(frame)) => {
                if let Some(texture) = &mut self.texture {
                    texture.set(frame.pixels, TextureOptions::LINEAR);
                } else {
                    self.texture = Some(ui.ctx().load_texture(
                        "Gallery frame",
                        frame.pixels,
                        TextureOptions::LINEAR,
                    ));
                }
                self.deadline = now + frame.delay.as_secs_f64();
                if !self.paused {
                    ui.ctx().request_repaint_after(frame.delay);
                }
            }
            Ok(Err(_)) => {
                self.ended = true;
                self.failed = true;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.ended = true;
                self.failed = self.texture.is_none();
            }
            Err(mpsc::TryRecvError::Empty) => {
                ui.ctx().request_repaint_after(Duration::from_millis(20));
            }
        }
    }
}

pub(super) fn show(
    ui: &mut Ui,
    item: &Item,
    format: Format,
    opening: Option<(Zoom, f32)>,
) -> Option<Event> {
    let mut action = None;
    let video = matches!(format, Format::Video(_));
    let id = ui.make_persistent_id(("playback", item.id, item.image.bytes.identity()));
    type Players = FramePublisher<egui::Id, Player>;
    let preview = !video || cfg!(target_os = "linux");
    let mut player = preview.then(|| {
        ui.memory_mut(|m| m.caches.cache::<Players>().get(&id).cloned())
            .unwrap_or_else(|| Player::start(ui, item, format))
    });
    if let Some(p) = &mut player {
        p.update(ui);
    }
    ui.horizontal_wrapped(|ui| {
        if let Some((_, t)) = opening {
            ui.multiply_opacity(egui::remap_clamp(t, 0.6..=1., 0.0..=1.));
        }
        if let Some(p) = &mut player
            && !p.failed
        {
            let (icon, label) = if p.ended {
                ("rotate-ccw", "Replay")
            } else if p.paused {
                ("play", "Play")
            } else {
                ("pause", "Pause")
            };
            if tool(ui, Icon::Glyph(icon), label, false, true).clicked() {
                if p.ended {
                    *p = Player::start(ui, item, format);
                    p.paused = false;
                } else {
                    p.paused = !p.paused;
                    p.deadline = 0.;
                }
                ui.ctx().request_repaint();
            }
            if video {
                ui.weak("Muted preview");
            }
        }
        if video && ui.button("Open in video player").clicked() {
            action = Some(Event::Open(item.image.clone()));
        }
        if tool(ui, Icon::Download, "Save original…", false, true).clicked() {
            action = Some(Event::Save(item.image.clone()));
        }
    });
    let rect = ui.available_rect_before_wrap();
    let texture = player.as_ref().and_then(|p| p.texture.as_ref());
    let poster = if texture.is_none() && player.as_ref().is_some_and(|p| !p.failed) {
        match super::poster(ui, item, format) {
            Poll::Ready(poster) => poster,
            Poll::Pending => None,
        }
    } else {
        None
    };
    let texture = texture.or(poster.as_ref());
    if let Some((zoom, t)) = opening {
        zoom.paint(ui, rect, texture, true, t);
    } else if let Some(texture) = texture {
        let size = texture.size_vec2();
        let dest = Rect::from_center_size(rect.center(), size * (rect.size() / size).min_elem());
        egui::Image::new(texture).paint_at(ui, dest);
    } else if player.as_ref().is_some_and(|p| !p.failed) {
        ui.centered_and_justified(|ui| ui.spinner());
    } else {
        ui.vertical_centered(|ui| {
            ui.add_space((rect.height() * 0.4).max(0.));
            ui.add(
                theme::icon(
                    ui,
                    if video {
                        Icon::Glyph("film")
                    } else {
                        Icon::Image
                    },
                    40.,
                )
                .tint(theme::palette().muted),
            );
            ui.label(&item.image.name);
            if video {
                ui.weak("Use the system player for this video.");
            } else {
                ui.weak("Animation unavailable.");
            }
        });
    }
    if let Some(p) = player {
        ui.memory_mut(|m| m.caches.cache::<Players>().set(id, p));
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Attachment;

    #[test]
    fn animation_presents_each_frame_and_stops_when_the_viewer_closes() -> Result<()> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for red in [25, 145] {
                encoder.encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(8, 8, image::Rgba([red, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(90, 1),
                ))?;
            }
        }
        let item = Item::new(Arc::new(Attachment {
            name: "loop.gif".into(),
            bytes: bytes.into(),
        }));
        let mut frames = vec![];
        decode(&item, Format::of(&item.image), |frame| {
            frames.push((frame.pixels.pixels[0].r(), frame.delay.as_millis()));
            frames.len() < 3
        })?;
        assert_eq!(frames, [(25, 90), (145, 90), (25, 90)]);
        Ok(())
    }
}
