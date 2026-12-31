//! Suggestions and diagnostics use the editor's Unicode character offsets.
//! Source strings only become a saved formula when the parent applies them.
use super::*;
use crate::database::formula::Diagnostic;
use egui::{Key, Modifiers, RichText, text_edit::TextEditOutput};
use std::ops::Range;

#[derive(Clone, Default)]
pub(super) struct Menu {
    pub visible: bool,
    selected: usize,
    explicit: bool,
}

struct Prefix {
    range: Range<usize>,
    query: String,
    property: bool,
    has_parenthesis: bool,
}

fn identifier(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prefix(source: &str, cursor: usize, explicit: bool) -> Option<Prefix> {
    let chars: Vec<_> = source.chars().collect();
    let before = chars.get(..cursor)?;
    let mut quoted = false;
    let mut escaped = false;
    let mut bracket = None;
    for (i, &c) in before.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted || bracket.is_some() => escaped = true,
            '"' if bracket.is_none() => quoted = !quoted,
            '[' if !quoted && bracket.is_none() => bracket = Some(i),
            ']' if !quoted => bracket = None,
            _ => {}
        }
    }
    if quoted {
        return None;
    }
    if let Some(start) = bracket {
        let mut end = cursor;
        for (i, &c) in chars.iter().enumerate().skip(cursor) {
            if escaped {
                escaped = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                ']' => {
                    end = i + 1;
                    break;
                }
                '[' | '\n' => break,
                _ => {}
            }
        }
        let query = chars[start + 1..cursor]
            .iter()
            .collect::<String>()
            .replace("\\]", "]")
            .replace("\\\\", "\\")
            .to_lowercase();
        return Some(Prefix {
            range: start..end,
            query,
            property: true,
            has_parenthesis: false,
        });
    }
    let start = before
        .iter()
        .rposition(|c| !identifier(*c))
        .map_or(0, |i| i + 1);
    if start == cursor && !explicit {
        return None;
    }
    let query = before[start..].iter().collect::<String>().to_lowercase();
    if query.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let end = cursor
        + chars[cursor..]
            .iter()
            .take_while(|c| identifier(**c))
            .count();
    Some(Prefix {
        range: start..end,
        query,
        property: false,
        has_parenthesis: chars.get(end) == Some(&'('),
    })
}

struct Suggestion {
    label: String,
    token: String,
    hint: String,
    icon: Icon,
    inside: bool,
}

fn suggestions<'a>(
    prefix: &Prefix,
    fields: &[Property],
    inputs: impl Iterator<Item = &'a Property>,
) -> Vec<Suggestion> {
    let mut matches = Vec::new();
    for field in inputs {
        let name = field.name.to_lowercase();
        if name.contains(&prefix.query) {
            let token = reference_token(field.id, fields);
            matches.push((
                !name.starts_with(&prefix.query),
                Suggestion {
                    icon: super::super::property_icon(field),
                    label: property_label(field, fields),
                    hint: format!("{}  ·  {}", field.kind.label(), token),
                    token,
                    inside: false,
                },
            ));
        }
    }
    if !prefix.property {
        for &(icon, _, functions) in FUNCTIONS {
            for &(label, hint) in functions {
                let Some((name, _)) = label.split_once('(') else {
                    continue;
                };
                if !name.to_lowercase().starts_with(&prefix.query) {
                    continue;
                }
                matches.push((
                    false,
                    Suggestion {
                        icon,
                        label: label.into(),
                        hint: hint.into(),
                        token: if prefix.has_parenthesis {
                            name.into()
                        } else {
                            format!("{name}()")
                        },
                        inside: label.contains('…') && !prefix.has_parenthesis,
                    },
                ));
            }
        }
    }
    matches.sort_by_key(|(suffix, _)| *suffix);
    matches
        .into_iter()
        .map(|(_, suggestion)| suggestion)
        .collect()
}

fn insert(source: &mut String, range: Range<usize>, choice: &Suggestion) -> CCursor {
    let start = CCursor::new(range.start).index;
    source.delete_char_range(start..CCursor::new(range.end).index);
    let count = source.insert_text(&choice.token, start);
    CCursor::new(start.0 + count - usize::from(choice.inside))
}

impl Menu {
    pub(super) fn keys(&mut self, ui: &Ui, id: egui::Id) -> Option<Key> {
        if !ui.memory(|m| m.has_focus(id)) {
            return None;
        }
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::CTRL, Key::Space) {
                self.explicit = true;
                self.visible = true;
                self.selected = 0;
                return Some(Key::Space);
            }
            if !self.visible {
                return None;
            }
            [
                Key::Escape,
                Key::ArrowDown,
                Key::ArrowUp,
                Key::Tab,
                Key::Enter,
            ]
            .into_iter()
            .find(|&key| i.consume_key(Modifiers::NONE, key))
        })
    }

    pub(super) fn show<'a>(
        &mut self,
        ui: &mut Ui,
        key: Option<Key>,
        source: &mut String,
        output: &mut TextEditOutput,
        fields: &[Property],
        inputs: impl Iterator<Item = &'a Property>,
    ) {
        let field = &output.response.response;
        if field.changed() {
            self.selected = 0;
            self.visible = true;
            self.explicit = false;
        }
        if !self.visible {
            return;
        }
        self.visible = false;
        if key == Some(Key::Escape) {
            return;
        }
        let Some(cursor) = output.state.cursor.char_range().filter(|c| c.is_empty()) else {
            return;
        };
        let Some(prefix) = prefix(source, cursor.primary.index.0, self.explicit) else {
            return;
        };
        let candidates = suggestions(&prefix, fields, inputs);
        let count = candidates.len();
        if count == 0 {
            return;
        }
        self.selected = match key {
            Some(Key::ArrowDown) => (self.selected + 1) % count,
            Some(Key::ArrowUp) => (self.selected + count - 1) % count,
            _ => self.selected.min(count - 1),
        };
        if key.is_some() {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        let mut pick = matches!(key, Some(Key::Enter | Key::Tab)).then_some(self.selected);
        if pick.is_none() {
            let width = ui.available_width();
            let list = egui::Frame::new()
                .fill(theme::palette().paper)
                .corner_radius(7)
                .inner_margin(4)
                .show(ui, |ui| {
                    ui.set_width((width - 8.).max(1.));
                    ui.spacing_mut().item_spacing.y = 2.;
                    ui.spacing_mut().interact_size.y = 27.;
                    let mut scroll = egui::ScrollArea::vertical()
                        .max_height(114.)
                        .auto_shrink([false, true]);
                    if field.changed() || key.is_some() {
                        scroll = scroll
                            .vertical_scroll_offset(self.selected.saturating_sub(2) as f32 * 29.);
                    }
                    scroll.show_rows(ui, 27., count, |ui, range| {
                        for i in range {
                            let choice = &candidates[i];
                            let selected = self.selected == i;
                            let tint = if selected {
                                theme::palette().accent
                            } else {
                                theme::palette().muted
                            };
                            let row = Button::new((
                                theme::icon(ui, choice.icon, 14.).tint(tint),
                                RichText::new(&choice.label).size(13.5),
                                egui::Atom::grow(),
                            ))
                            .min_size(egui::vec2(ui.available_width(), 27.))
                            .frame_when_inactive(selected)
                            .selected(selected)
                            .truncate();
                            if ui
                                .add(row)
                                .accessible_name(&choice.label)
                                .on_hover_text(&choice.hint)
                                .clicked()
                            {
                                pick = Some(i);
                            }
                        }
                    });
                })
                .response;
            self.visible = field.has_focus() || list.contains_pointer();
        }
        if let Some(i) = pick {
            self.visible = false;
            let cursor = insert(source, prefix.range, &candidates[i]);
            output
                .state
                .cursor
                .set_char_range(Some(CCursorRange::one(cursor)));
            output.state.clone().store(ui.ctx(), field.id);
            field.request_focus();
            ui.ctx().request_repaint();
        }
    }
}

pub(super) fn diagnostic(ui: &mut Ui, output: &TextEditOutput, source: &str, error: &Diagnostic) {
    let mut label = error.message.clone();
    if let Some(at) = error.offset {
        let before: String = source.chars().take(at).collect();
        let line = before.matches('\n').count() + 1;
        let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
        label = format!("Line {line}, column {column}  ·  {label}");
        if output.galley.text() == source {
            let start = output.galley.pos_from_cursor(CCursor::new(at));
            let width = source
                .chars()
                .skip(at)
                .take_while(|c| identifier(*c))
                .count()
                .max(1);
            let end = output.galley.pos_from_cursor(CCursor::new(at + width));
            let x = output.galley_pos.x + start.left();
            let right = if end.top() == start.top() {
                output.galley_pos.x + end.right()
            } else {
                x + 8.
            };
            ui.painter().with_clip_rect(output.text_clip_rect).hline(
                x..=right.max(x + 7.),
                output.galley_pos.y + start.bottom() - 1.,
                egui::Stroke::new(1.5, theme::palette().danger),
            );
        }
    }
    ui.add(
        egui::Label::new(
            RichText::new(label)
                .size(13.)
                .color(theme::palette().danger),
        )
        .wrap(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Collection;

    #[test]
    fn cursor_completions_escape_references_and_preserve_neighbors() {
        let mut db = Collection::new("Costs");
        db.add_property("Café ]", PropertyKind::Number);
        let mut source = String::from("1 + [Ca] / 2");
        let p = prefix(&source, 7, false).unwrap();
        let choices = suggestions(&p, &db.properties, db.properties.iter());
        let cursor = insert(&mut source, p.range, &choices[0]);
        assert_eq!(source, r"1 + [Café \]] / 2");
        assert_eq!(cursor.index.0, source.chars().count() - 4);
        assert!(prefix(r#""upper"#, 6, false).is_none());
        let mut source = String::from("1 + ro");
        let p = prefix(&source, source.len(), false).unwrap();
        let choice = suggestions(&p, &[], std::iter::empty()).pop().unwrap();
        let cursor = insert(&mut source, p.range, &choice);
        assert_eq!(source, "1 + round()");
        assert_eq!(cursor.index.0, source.len() - 1);
    }

    #[test]
    fn inline_errors_use_character_offsets_and_the_menu_covers_each_function_example() {
        let error =
            Formula::parse_detailed("\"é\" +\n[Bad]", |_| Err("Missing".into())).unwrap_err();
        assert_eq!(error.offset, Some(6));
        assert_eq!(error.message, "Missing");
        for (_, _, group) in FUNCTIONS {
            for &(name, example) in *group {
                assert!(
                    Formula::parse(example, |_| unreachable!()).is_ok(),
                    "invalid {name}"
                );
            }
        }
    }

    #[test]
    fn keyboard_completion_uses_the_selected_field_and_keeps_focus() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut db = Collection::new("Costs");
        db.add_property("Budget", PropertyKind::Number);
        db.add_property("Building", PropertyKind::Text);
        let id = egui::Id::unique("formula-typing");
        let mut state = Menu::default();
        let mut source = String::new();
        let mut frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(270.);
                    if source.is_empty() {
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                    let k = state.keys(ui, id);
                    let mut output = TextEdit::multiline(&mut source).id(id).show(ui);
                    state.show(
                        ui,
                        k,
                        &mut source,
                        &mut output,
                        &db.properties,
                        db.properties.iter(),
                    );
                },
            )
            .drop_without_applying_deltas();
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(vec![]);
        frame(vec![egui::Event::Text("[Bu".into())]);
        frame(vec![key(Key::ArrowDown)]);
        frame(vec![key(Key::Enter)]);
        frame(vec![egui::Event::Text(" + 1".into())]);
        assert_eq!(source, "[Building] + 1");
        assert!(ctx.memory(|m| m.has_focus(id)));
    }
}
