//! One set of row offsets drives virtualization, cell placement, spreadsheet
//! selection and keyboard scrolling. Only opted-in text columns need measuring.
use super::*;
use std::{ops::Range, sync::Arc};

pub(super) const SUMMARY_GUTTER: f32 = 24.;
pub(super) const TEXT_MARGIN: i8 = 3;

pub(super) fn galley(ui: &Ui, kind: PropertyKind, text: &str, width: f32) -> Arc<egui::Galley> {
    let font = if kind == PropertyKind::AiSummary {
        egui::FontId::proportional(14.)
    } else {
        egui::TextStyle::Body.resolve(ui.style())
    };
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        font.clone(),
        theme::palette().ink,
        width.max(1.),
    );
    job.keep_trailing_whitespace = true;
    for section in &mut job.sections {
        section.format.line_height = Some((font.size * 1.36).round());
    }
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

type Heights = egui::cache::FramePublisher<u64, f32>;

pub(super) struct Rows {
    count: usize,
    /// Empty when the regular fixed-height path can be used.
    offsets: Vec<f32>,
}

impl Rows {
    pub(super) fn measure<'a>(
        ui: &Ui,
        db: &Collection,
        rows: &[Id],
        groups: Option<&grouping::Groups>,
        columns: impl Iterator<Item = (&'a Property, f32)>,
    ) -> Self {
        let count = groups.map_or(rows.len(), |g| g.lines.len());
        let mut result = Self {
            count,
            offsets: Vec::new(),
        };
        let columns: Vec<_> = columns
            .filter(|(p, _)| p.wrap_text)
            .filter_map(|(p, width)| {
                let gutter = match p.kind {
                    PropertyKind::AiSummary => SUMMARY_GUTTER,
                    PropertyKind::Text => 2. * f32::from(TEXT_MARGIN),
                    _ => return None,
                };
                Some((p, (width - gutter).max(1.)))
            })
            .collect();
        if columns.is_empty() {
            return result;
        }
        // Published heights contain neither text nor galleys. Edits, resizing
        // and zoom change the key. Removed rows expire on the following frame.
        let style = egui::epaint::util::hash((
            ui.ctx().pixels_per_point().to_bits(),
            egui::TextStyle::Body.resolve(ui.style()),
        ));
        result.offsets.reserve(count + 1);
        let mut top = 0.;
        result.offsets.push(top);
        for line in 0..count {
            let mut height = ROW_HEIGHT;
            let row = groups.map_or(Some(line), |g| g.lines[line]);
            if let Some(row) = row {
                let values = &db.records[&rows[row]];
                for &(p, width) in &columns {
                    let Some(Value::Text(text)) = values.get(&p.id) else {
                        continue;
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let key = egui::epaint::util::hash((
                        style,
                        p.kind == PropertyKind::AiSummary,
                        width.to_bits(),
                        text,
                    ));
                    let cached = ui.memory_mut(|m| m.caches.cache::<Heights>().get(&key).copied());
                    let measured = cached
                        .unwrap_or_else(|| galley(ui, p.kind, text, width).size().y.ceil() + 16.);
                    ui.memory_mut(|m| m.caches.cache::<Heights>().set(key, measured));
                    height = height.max(measured);
                }
            }
            top += height;
            result.offsets.push(top);
        }
        result
    }

    pub(super) fn top(&self, i: usize) -> f32 {
        self.offsets
            .get(i)
            .copied()
            .unwrap_or(i as f32 * ROW_HEIGHT)
    }

    pub(super) fn height(&self, i: usize) -> f32 {
        self.top(i + 1) - self.top(i)
    }

    pub(super) fn at(&self, y: f32) -> usize {
        let i = if self.offsets.is_empty() {
            (y / ROW_HEIGHT) as usize
        } else {
            self.offsets
                .partition_point(|&top| top <= y)
                .saturating_sub(1)
        };
        i.min(self.count.saturating_sub(1))
    }

    pub(super) fn show(
        &self,
        ui: &mut Ui,
        area: ScrollArea,
        draw: impl FnOnce(&mut Ui, Range<usize>),
    ) {
        if self.offsets.is_empty() {
            area.show_rows(ui, ROW_HEIGHT, self.count, draw);
            return;
        }
        area.show_viewport(ui, |ui, viewport| {
            ui.set_height(self.top(self.count));
            let start = self.at(viewport.top());
            let end = (self.at(viewport.bottom()) + 2).min(self.count);
            let rect = ui.max_rect();
            let visible = egui::Rect::from_x_y_ranges(
                rect.x_range(),
                rect.top() + self.top(start)..=rect.top() + self.top(end),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(visible), |ui| {
                ui.skip_ahead_auto_ids(start);
                draw(ui, start..end);
            });
        });
    }
}
