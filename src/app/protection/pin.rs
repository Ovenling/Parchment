//! One masked editor handles keyboard navigation, pastes and selection for
//! all six positions. Hardware authenticator PINs have their own rules.
use super::*;
use egui::{
    Color32, FontId, Stroke, TextBuffer,
    text::{CharIndex, LayoutJob},
    vec2,
};
use quick::PIN_DIGITS as SLOTS;
use std::{any::TypeId, ops::Range};

#[derive(Default)]
struct Digits {
    value: Secret,
    // Some only when an insertion completed this field during this pass.
    // Further keystrokes in the same frame belong to Confirm PIN in setup.
    completed: Option<Secret>,
}

pub(super) struct Entry {
    pub enter: bool,
    pub completed: Option<Secret>,
}

impl Entry {
    pub fn unlock(self) -> bool {
        self.enter || self.completed.is_some()
    }
}

impl TextBuffer for Digits {
    fn is_mutable(&self) -> bool {
        true
    }
    fn as_str(&self) -> &str {
        &self.value
    }
    fn insert_text(&mut self, text: &str, at: CharIndex) -> usize {
        let text = text.trim();
        if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
            return 0;
        }
        if let Some(next) = &mut self.completed {
            if at.0 == SLOTS && next.len() + text.len() <= SLOTS {
                next.push_str(text);
            }
            return 0;
        }
        // Reject an overlong paste in full, without using a prefix as a PIN.
        if text.len() + self.value.len() > SLOTS {
            return 0;
        }
        let inserted = self.value.insert_text(text, at);
        if self.value.len() == SLOTS {
            self.completed = Some(Secret::default());
        }
        inserted
    }
    fn delete_char_range(&mut self, range: Range<CharIndex>) {
        if !range.is_empty() {
            self.completed = None;
        }
        self.value.delete_char_range(range);
    }
    fn type_id(&self) -> TypeId {
        TypeId::of::<Self>()
    }
}

pub(super) fn field(
    ui: &mut Ui,
    label: &'static str,
    secret: &mut Secret,
    focus: bool,
    height: f32,
) -> Entry {
    let id = egui::Id::unique(("workspace-secret", label));
    if focus {
        // A previous confirmation may have left a selection at another slot.
        egui::text_edit::TextEditState::default().store(ui.ctx(), id);
    }
    let width = ui.available_width();
    let gap = if width < 280. { 6. } else { 10. };
    let step = (width + gap) / SLOTS as f32;
    let mut digits = Digits {
        value: std::mem::take(secret),
        completed: None,
    };
    // Only the digit count enters the text layout cache. A single hidden
    // text box spaces its cursor stops to match the visible positions.
    let mut layout = |ui: &Ui, text: &dyn TextBuffer, _: f32| {
        ui.fonts_mut(|fonts| {
            let font = FontId::monospace(16.);
            let advance = fonts.glyph_width(&font, ' ');
            let mut job = LayoutJob::simple_singleline(
                " ".repeat(text.as_str().len()),
                font,
                Color32::TRANSPARENT,
            );
            job.sections[0].format.extra_letter_spacing = step - advance;
            fonts.layout_job(job)
        })
    };
    let edit = ui
        .scope(|ui| {
            ui.set_opacity(0.);
            // Only the visible caret below should schedule blink repaints.
            ui.visuals_mut().text_cursor.blink = false;
            TextEdit::singleline(&mut digits)
                .id(id)
                .interactive(ui.is_enabled())
                .password(true)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .desired_width(width)
                .min_size(vec2(width, height))
                .layouter(&mut layout)
                .show(ui)
        })
        .inner;
    *secret = digits.value;
    #[cfg(target_os = "android")]
    if edit.response.response.has_focus() {
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::unique("android-pin-input"), true));
    }
    // TextEdit also inserts tentative IME text into its buffer. Only the
    // committed digits may start an unlock or move focus to confirmation.
    if digits.completed.is_some()
        && ui.input(|i| {
            i.events.iter().rev().find_map(|event| match event {
                egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => Some(!text.is_empty()),
                egui::Event::Ime(egui::ImeEvent::Commit(_))
                | egui::Event::Text(_)
                | egui::Event::Paste(_) => Some(false),
                _ => None,
            }) == Some(true)
        })
    {
        digits.completed = None;
    }
    let response = edit.response.response.accessible_name(label);
    // Request focus only after processing this field, so moving from New
    // PIN to Confirm PIN cannot replay the same keystrokes in both fields.
    let enter = finish_field(ui, &response, focus);
    let focused = ui.is_enabled() && response.has_focus();
    let cursor = edit
        .cursor_range
        .map_or(secret.len(), |r| r.primary.index.0)
        .min(secret.len());
    let selection = edit.cursor_range.map(|r| r.as_sorted_char_range());
    // Keep only the blink origin, independent of the masked text and its undo history.
    let blink = id.with("caret-blink");
    let show_caret = focused
        && cursor == secret.len()
        && cursor < SLOTS
        && selection.as_ref().is_none_or(Range::is_empty);
    if !show_caret || focus || response.gained_focus() || response.changed() || response.clicked() {
        ui.data_mut(|data| data.remove::<f64>(blink));
    }
    let cell_width = step - gap;
    let pointer = ui.input(|i| i.pointer.hover_pos());
    for index in 0..SLOTS {
        let cell = egui::Rect::from_min_size(
            response.rect.min + vec2(step * index as f32, 0.),
            vec2(cell_width, response.rect.height()),
        );
        let selected = focused
            && selection
                .as_ref()
                .is_some_and(|s| s.contains(&CharIndex(index)));
        let active = focused && cursor.min(SLOTS - 1) == index;
        let hover = response.hovered() && pointer.is_some_and(|p| cell.contains(p));
        let border = if selected || active {
            theme::palette().accent
        } else if hover {
            theme::palette().control_outline
        } else {
            theme::palette().line
        };
        let fill = if selected {
            theme::palette().nav_selection
        } else if active {
            theme::palette().tint
        } else {
            theme::palette().paper
        };
        ui.painter().rect(
            cell,
            8,
            fill,
            Stroke::new(if active { 1.5 } else { 1. }, border),
            egui::StrokeKind::Inside,
        );
        if index < secret.len() {
            ui.painter()
                .circle_filled(cell.center(), 5., theme::palette().ink);
        } else if active && show_caret {
            let now = ui.input(|i| i.time);
            let start = ui.data_mut(|data| *data.get_temp_mut_or(blink, now));
            egui::text_selection::visuals::paint_text_cursor(
                ui,
                ui.painter(),
                egui::Rect::from_center_size(cell.center(), vec2(0., 16.)),
                now - start,
            );
        }
    }
    Entry {
        enter,
        completed: digits.completed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_caret_blinks_while_idle_and_restarts_on_input_and_focus() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut prompt = Unlock::new(Path::new("test.sqlite3"), [0; 16]);
        prompt.status.pin = true;
        prompt.mode = Prompt::Pin;
        let mut frame = |time, focused, events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    focused,
                    events,
                    ..Default::default()
                },
                |ui| assert!(prompt.show(ui.ctx(), Footer::Switch(&mut false)).is_none()),
            );
            let caret = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == theme::palette().accent
                        && points[0].x == points[1].x
                        && (points[0].distance(points[1]) - 16.).abs() < 0.1 =>
                {
                    Some(points[0].x)
                }
                _ => None,
            });
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            output.drop_without_applying_deltas();
            (caret, delay)
        };
        // Let the modal settle before measuring its painted cursor.
        frame(0., true, vec![]);
        frame(0.05, true, vec![]);
        let first = frame(0.25, true, vec![]).0.unwrap();
        let (hidden, delay) = frame(0.75, true, vec![]);
        assert!(hidden.is_none());
        assert!(delay <= Duration::from_millis(500));
        assert_eq!(frame(1.1, true, vec![]).0, Some(first));
        assert!(frame(1.7, true, vec![]).0.is_none());
        let second = frame(1.8, true, vec![egui::Event::Text("7".into())])
            .0
            .unwrap();
        assert!(second > first);
        assert_eq!(frame(2.1, true, vec![]).0, Some(second));
        assert!(frame(2.4, true, vec![]).0.is_none());
        assert!(frame(2.5, false, vec![]).0.is_none());
        assert_eq!(frame(2.6, true, vec![]).0, Some(second));
    }

    #[test]
    fn six_slots_allow_partial_entry_and_keep_leading_zeros() {
        let mut number = Digits::default();
        assert_eq!(number.insert_text("0012", CharIndex(0)), 4);
        assert_eq!(number.insert_text("a", CharIndex(1)), 0);
        assert_eq!(number.insert_text("345", CharIndex(4)), 0);
        assert_eq!(number.as_str(), "0012");
        assert!(number.completed.is_none());
        assert_eq!(number.insert_text("34", CharIndex(4)), 2);
        assert_eq!(number.as_str(), "001234");
        assert!(number.completed.is_some());
        number.delete_char_range(CharIndex(1)..CharIndex(3));
        assert_eq!(number.as_str(), "0234");
        assert!(number.completed.is_none());
    }

    #[test]
    fn typing_or_pasting_the_sixth_digit_submits_once() {
        use egui::{Event, RawInput};
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut value = Secret::default();
        let frame = |value: &mut Secret, focus, events| {
            let mut submitted = false;
            let mut output = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(354.);
                    submitted |= field(ui, "Enter PIN", value, focus, 52.).unlock();
                },
            );
            output.textures_delta.clear();
            let boxes=output.shapes.iter().filter(|s|matches!(&s.shape,egui::Shape::Rect(r) if (r.rect.height()-52.).abs()<1. && r.rect.width()<60.)).count();
            assert_eq!(boxes, SLOTS);
            submitted
        };
        let key = |key, modifiers| Event::Key {
            key,
            modifiers,
            physical_key: None,
            pressed: true,
            repeat: false,
        };
        assert!(!frame(&mut value, true, vec![]));
        for invalid in ["0123456", "0123ab"] {
            assert!(!frame(
                &mut value,
                false,
                vec![Event::Paste(invalid.into())]
            ));
            assert!(value.is_empty());
        }
        for digit in ["0", "1", "2", "3", "4"] {
            assert!(!frame(&mut value, false, vec![Event::Text(digit.into())]));
        }
        assert!(frame(&mut value, false, vec![Event::Text("5".into())]));
        assert_eq!(&**value, "012345");
        assert!(!frame(&mut value, false, vec![]));
        assert!(!frame(&mut value, false, vec![Event::Text("7".into())]));
        assert!(frame(
            &mut value,
            false,
            vec![
                key(Key::Backspace, Modifiers::NONE),
                Event::Text("7".into()),
            ],
        ));
        assert_eq!(&**value, "012347");
        assert!(!frame(
            &mut value,
            false,
            vec![key(Key::A, Modifiers::COMMAND), Event::Paste("0001".into())],
        ));
        assert_eq!(&**value, "0001");
        assert!(frame(
            &mut value,
            false,
            vec![
                key(Key::A, Modifiers::COMMAND),
                Event::Paste("000123".into())
            ],
        ));
        assert_eq!(&**value, "000123");
        assert!(!frame(&mut value, false, vec![]));
        assert!(!frame(
            &mut value,
            false,
            vec![
                key(Key::A, Modifiers::COMMAND),
                Event::Ime(egui::ImeEvent::Preedit {
                    text: "123456".into(),
                    active_range_chars: None,
                }),
            ],
        ));
        assert!(frame(
            &mut value,
            false,
            vec![Event::Ime(egui::ImeEvent::Commit("123457".into()))],
        ));
        assert_eq!(&**value, "123457");
    }
}
