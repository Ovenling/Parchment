//! Image clipboard and drag events are meaningful only for a live chat
//! composer. A change of chat, modal dialog or suspension cancels the read.
use super::{Event, Id, call, egui};
use std::sync::{Arc, mpsc};

#[derive(Clone, Copy, PartialEq)]
struct Target {
    field: egui::Id,
    layer: egui::LayerId,
    thread: Option<Id>,
    rect: egui::Rect,
    focused: bool,
}

fn slot() -> egui::Id {
    egui::Id::unique("android-image-target")
}

pub(in crate::app) fn image_target(
    ctx: &egui::Context,
    frame: &egui::Response,
    field: egui::Id,
    thread: Option<Id>,
) {
    let target = Target {
        field,
        layer: frame.layer_id,
        thread,
        rect: frame.interact_rect,
        focused: ctx.memory(|m| m.has_focus(field)),
    };
    ctx.data_mut(|d| d.insert_temp(slot(), Some(target)));
}

struct Pending {
    key: String,
    result: mpsc::Receiver<anyhow::Result<Vec<Arc<egui::ColorImage>>>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = call("releaseImages", &self.key);
    }
}

#[derive(Default)]
pub(super) struct Input {
    target: Option<Target>,
    generation: i32,
    pending: Option<Pending>,
}

impl Input {
    pub(super) fn update(&mut self, ctx: &egui::Context, suspended: bool) {
        let next = ctx.data_mut(|d| d.remove_temp::<Option<Target>>(slot()).flatten());
        if ctx.will_discard() && !suspended {
            return;
        }
        // On a phone the chat itself can own the top modal layer.
        let next = next.filter(|t| {
            !suspended && t.rect.is_positive() && ctx.memory(|m| m.allows_interaction(t.layer))
        });
        if next == self.target {
            return;
        }
        if self.target.map(|t| (t.field, t.thread, t.layer))
            != next.map(|t| (t.field, t.thread, t.layer))
        {
            self.pending = None;
            self.generation = self.generation.wrapping_add(1);
        }
        self.target = next;
        let payload = next.map_or_else(
            || "[]".to_owned(),
            |t| {
                let scale = ctx.pixels_per_point();
                let (a, b) = (t.rect.min * scale, t.rect.max * scale);
                serde_json::json!([self.generation, t.focused, a.x, a.y, b.x, b.y]).to_string()
            },
        );
        let _ = call("imageTarget", &payload);
    }

    pub(super) fn receive(&mut self, ctx: &egui::Context, data: &str) {
        let Ok((key, generation, count, x, y)) =
            serde_json::from_str::<(String, i32, i32, i32, i32)>(data)
        else {
            return;
        };
        let (tx, result) = mpsc::channel();
        let pending = Pending {
            key: key.clone(),
            result,
        };
        let Some(target) = self.target else { return };
        if self.pending.is_some() || self.generation != generation || !(1..=4).contains(&count) {
            return;
        }
        if x == -1 && y == -1 {
            if !ctx.memory(|m| m.has_focus(target.field)) {
                return;
            }
        } else {
            let at = egui::pos2(x as f32, y as f32) / ctx.pixels_per_point();
            if !target.rect.contains(at) || ctx.layer_id_at(at) != Some(target.layer) {
                return;
            }
            ctx.memory_mut(|m| m.request_focus(target.field));
        }
        let wake = ctx.clone();
        if std::thread::Builder::new()
            .name("android-chat-image".into())
            .spawn(move || {
                let images = (0..count)
                    .map(|i| crate::android::read_image(&key, i).map(Arc::new))
                    .collect();
                let _ = tx.send(images);
                wake.request_repaint();
            })
            .is_ok()
        {
            self.pending = Some(pending);
        } else {
            let _ = call("error", "Couldn’t start image import.");
        }
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context, events: &mut Vec<Event>) {
        let (Some(target), Some(pending)) = (self.target, self.pending.as_ref()) else {
            return;
        };
        let result = match pending.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("Image import interrupted.")),
            Ok(result) => result,
        };
        self.pending = None;
        if !ctx.memory(|m| m.has_focus(target.field)) {
            return;
        }
        match result {
            Ok(images) => events.extend(images.into_iter().map(Event::PasteImage)),
            Err(error) => {
                let _ = call("error", &error.to_string());
            }
        }
    }
}
