//! Keep the PNG and texture only while the block is on screen. Replacing a
//! design invalidates the result immediately, including its copy/save actions.
use super::{Attachment, State, render::Render as _};
use eframe::egui::{self, TextureHandle, Ui, cache::FramePublisher};
use std::sync::{Arc, OnceLock, Weak, mpsc};

pub(super) struct Output {
    pub texture: TextureHandle,
    pub file: Arc<Attachment>,
    pub details: String,
}

impl Output {
    pub(super) fn copy(&self, ctx: &egui::Context) {
        // Copy at export resolution, even when the preview is scaled down.
        if let Ok(bytes) = self.file.bytes.load()
            && let Ok(decoded) = image::load_from_memory(&bytes)
        {
            let rgba = decoded.into_rgba8();
            ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                &rgba,
            ));
        }
    }
}

pub(super) struct Preview {
    pub state: State,
    cell: Option<Arc<Attachment>>,
    logo: Option<Arc<Attachment>>,
    pub result: OnceLock<Result<Output, String>>,
}

impl Preview {
    fn build(&self, ctx: &egui::Context) -> anyhow::Result<Output> {
        let (png, matrix) = self
            .state
            .render(self.cell.as_deref(), self.logo.as_deref())?;
        let texture = ctx.load_texture(
            "QR code",
            crate::attachments::preview(&png)?,
            // Preserve hard module edges when enlarging a small export.
            egui::TextureOptions {
                magnification: egui::TextureFilter::Nearest,
                ..egui::TextureOptions::LINEAR
            },
        );
        Ok(Output {
            texture,
            file: Arc::new(Attachment {
                name: "qr-code.png".into(),
                bytes: png.into(),
            }),
            details: format!(
                "Version {} · {} × {} · {:?}",
                matrix.version, matrix.side, matrix.side, matrix.level
            ),
        })
    }
}

type Job = (egui::Context, Weak<Preview>);
type Cache = FramePublisher<egui::Id, Arc<Preview>>;

fn worker() -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        for (ctx, ticket) in rx {
            if let Some(item) = ticket.upgrade() {
                let output = item.build(&ctx).map_err(|e| e.to_string());
                let _ = item.result.set(output);
                ctx.request_repaint();
            }
        }
    });
    tx
}

fn same(a: Option<&Arc<Attachment>>, b: Option<&Arc<Attachment>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

pub(super) fn get(
    ui: &Ui,
    state: &State,
    cell: Option<&Arc<Attachment>>,
    logo: Option<&Arc<Attachment>>,
) -> Option<Arc<Preview>> {
    if state.value.is_empty()
        || !ui.is_rect_visible(egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(ui.available_width(), 900.),
        ))
    {
        return None;
    }
    let id = ui.scope_id();
    let cached = ui.memory_mut(|m| m.caches.cache::<Cache>().get(&id).cloned());
    let entry = cached
        .filter(|p| p.state == *state && same(p.cell.as_ref(), cell) && same(p.logo.as_ref(), logo))
        .unwrap_or_else(|| {
            let item = Arc::new(Preview {
                state: state.clone(),
                cell: cell.cloned(),
                logo: logo.cloned(),
                result: OnceLock::new(),
            });
            let queue = ui.data_mut(|d| {
                d.get_temp_mut_or_insert_with(egui::Id::unique("qr-worker"), worker)
                    .clone()
            });
            if queue
                .send((ui.ctx().clone(), Arc::downgrade(&item)))
                .is_err()
            {
                let _ = item.result.set(Err("Unable to render QR code".into()));
            }
            item
        });
    ui.memory_mut(|m| m.caches.cache::<Cache>().set(id, entry.clone()));
    Some(entry)
}
