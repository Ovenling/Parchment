//! Grammar initialization and matching can be slow. Paint the new text now,
//! then replace its colors when the editor's single worker finishes.
use std::sync::{OnceLock, Weak, mpsc};

use eframe::egui::epaint::text::ByteRangeExt;

use super::*;

struct Request {
    ctx: egui::Context,
    palette: theme::Palette,
    language: Language,
    text: String,
    font: FontId,
    result: OnceLock<LayoutJob>,
}

pub(super) struct Pending(Arc<Request>);

impl Pending {
    pub(super) fn ready(&self) -> Option<LayoutJob> {
        self.0.result.get().cloned()
    }
}

#[derive(Default)]
pub(super) struct Worker {
    queue: Option<mpsc::Sender<Weak<Request>>>,
}

impl Worker {
    pub(super) fn layout(
        &mut self,
        ui: &Ui,
        language: Language,
        text: String,
        font: FontId,
        previous: Option<&LayoutJob>,
        composing: bool,
    ) -> (LayoutJob, Option<Pending>) {
        if !crate::syntax::can_highlight(language, &text) {
            return (crate::syntax::highlight(Language::Plain, &text, font), None);
        }
        let preview = draft(&text, font.clone(), previous);
        let pending = if composing {
            None
        } else {
            self.submit(ui, language, text, font)
        };
        (preview, pending)
    }

    fn submit(
        &mut self,
        ui: &Ui,
        language: Language,
        text: String,
        font: FontId,
    ) -> Option<Pending> {
        if self.queue.is_none() {
            let (send, receive) = mpsc::channel::<Weak<Request>>();
            std::thread::Builder::new()
                .name("syntax".into())
                .spawn(move || {
                    for ticket in receive {
                        // Edits replace the row's ticket. Skip obsolete work during
                        // rapid typing and never install colors for an older draft.
                        let Some(request) = ticket.upgrade() else {
                            continue;
                        };
                        let job = theme::with_palette(request.palette, || {
                            crate::syntax::highlight(
                                request.language,
                                &request.text,
                                request.font.clone(),
                            )
                        });
                        let _ = request.result.set(job);
                        request.ctx.request_repaint();
                    }
                })
                .ok()?;
            self.queue = Some(send);
        }
        let request = Arc::new(Request {
            ctx: ui.ctx().clone(),
            palette: theme::palette(),
            language,
            text,
            font,
            result: OnceLock::new(),
        });
        self.queue.as_ref()?.send(Arc::downgrade(&request)).ok()?;
        Some(Pending(request))
    }
}

// Retain highlighting around the changed range so a keystroke doesn't flash
// the entire block to one color. Keep all cuts on UTF-8 character boundaries.
fn draft(text: &str, font: FontId, previous: Option<&LayoutJob>) -> LayoutJob {
    let Some(old) = previous else {
        return crate::syntax::highlight(Language::Plain, text, font);
    };
    let common = |a: &str, b: &str| a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let prefix = text.floor_char_boundary(common(text, &old.text));
    let end = text[prefix..]
        .bytes()
        .rev()
        .zip(old.text[prefix..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = text.len() - text.ceil_char_boundary(text.len() - end);
    let mut job = LayoutJob::default();
    let append_range = |job: &mut LayoutJob, start: usize, end: usize| {
        for section in &old.sections {
            let range = section.byte_range.as_usize();
            let left = range.start.max(start);
            let right = range.end.min(end);
            if left < right {
                job.append(&old.text[left..right], 0.0, section.format.clone());
            }
        }
    };
    append_range(&mut job, 0, prefix);
    let plain = crate::syntax::highlight(Language::Plain, &text[prefix..text.len() - suffix], font);
    job.append(&plain.text, 0.0, plain.sections[0].format.clone());
    append_range(&mut job, old.text.len() - suffix, old.text.len());
    job
}

#[test]
fn pending_drafts_preserve_unicode_and_unmodified_tokens() {
    let font = FontId::monospace(14.0);
    let old = crate::syntax::highlight(Language::Rust, "let tree = \"🌳\";", font.clone());
    for new in [
        "let tree = \"🌴\";",
        "let дерево = \"🌳\";",
        "let tree;",
        "🌳",
        "",
    ] {
        let job = draft(new, font.clone(), Some(&old));
        assert_eq!(job.text, new);
        if new.starts_with("let") {
            assert_eq!(job.sections[0].format, old.sections[0].format);
        }
    }
}
