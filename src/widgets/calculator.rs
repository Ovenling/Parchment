//! A line-oriented scratchpad. Expressions only see earlier results and local
//! variables. No scripts or access to the operating system.
use crate::theme::{self, Icon};
use eframe::egui::{self, FontId, Rect, Sense, Ui};
use parchment_core::widgets::calculator::State;
use std::collections::BTreeMap;

const HELP: &str = "Use ans for the previous result or $1 for line 1.\nOperators   +  −  *  /  ^  %\nFunctions   sqrt, abs, round, min, max, sin, cos, tan, log, ln\nAngles in radians · # starts a comment";

pub(super) trait CalculatorUi {
    fn show(&mut self, ui: &mut Ui);
    fn expressions(&mut self, ui: &mut Ui, width: f32);
}

impl CalculatorUi for State {
    fn show(&mut self, ui: &mut Ui) {
        egui::Frame::new()
            .fill(theme::palette().paper)
            .corner_radius(7)
            .inner_margin(9)
            .show(ui, |ui| {
                let width = ui.available_width();
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Expression")
                            .font(theme::bold(12.0))
                            .color(theme::palette().muted),
                    );
                    if width > 172.0 {
                        ui.add(
                            theme::icon(ui, Icon::Glyph("circle-question-mark"), 14.0)
                                .tint(theme::palette().muted),
                        )
                        .on_hover_text(HELP);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new("Result")
                                    .font(theme::bold(12.0))
                                    .color(theme::palette().muted),
                            )
                            .truncate(),
                        )
                        .on_hover_text("Click any result to copy it");
                    });
                });
                ui.separator();
                self.expressions(ui, width);
            });
    }

    fn expressions(&mut self, ui: &mut Ui, width: f32) {
        let column = (width * 0.33).min(152.0);
        egui::ScrollArea::vertical()
            .id_salt("calculations")
            .max_height(288.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let right = ui.max_rect().right();
                let font = FontId::monospace(14.0);
                let hint = if width < 250.0 {
                    "x = 20\nx * 5\nans + 8"
                } else {
                    "price = 120\nprice * 15%\nprice + ans"
                };
                let field = egui::TextEdit::multiline(&mut self.source)
                    .font(font.clone())
                    .desired_rows(3)
                    .desired_width((ui.available_width() - column - 20.0).max(1.0))
                    .hint_text(egui::RichText::new(hint).font(font))
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 2)))
                    .char_limit(16_384)
                    .show(ui);
                crate::editor::block_field(&field.response);
                ui.painter().vline(
                    right - column - 10.0,
                    field.response.rect.y_range(),
                    egui::Stroke::new(1.0, theme::palette().line),
                );
                let mut results = calculate(&self.source).into_iter();
                for (i, row) in field.galley.rows.iter().enumerate() {
                    // Align the result with the last visual row of a wrapped line.
                    if !(row.ends_with_newline || i + 1 == field.galley.rows.len()) {
                        continue;
                    }
                    let Some(Some(result)) = results.next() else {
                        continue;
                    };
                    let y = field.galley_pos.y + row.rect().center().y;
                    let rect = Rect::from_center_size(
                        egui::pos2(right - column * 0.5, y),
                        egui::vec2(column, row.size.y),
                    );
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let ok = result.is_ok();
                    let (label, color) = match result {
                        Ok(value) => (display(value), theme::palette().accent),
                        Err(message) => (message, theme::palette().danger),
                    };
                    let mut job = egui::text::LayoutJob::simple_singleline(
                        label.clone(),
                        FontId::monospace(13.5),
                        color,
                    );
                    job.wrap = egui::text::TextWrapping::truncate_at_width(column);
                    let text = ui.fonts_mut(|f| f.layout_job(job));
                    ui.painter().galley(
                        rect.right_center() - egui::vec2(text.size().x, text.size().y * 0.5),
                        text,
                        color,
                    );
                    let response = ui.interact(
                        rect,
                        ui.make_persistent_id(("answer", i)),
                        if ok { Sense::click() } else { Sense::hover() },
                    );
                    if ok {
                        if response
                            .on_hover_text(format!("{label} · Click to copy"))
                            .on_hover_cursor(egui::CursorIcon::Copy)
                            .clicked()
                        {
                            ui.ctx().copy_text(label);
                        }
                    } else {
                        response.on_hover_text(label);
                    }
                }
            });
    }
}

fn display(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    if !(1e-8..1e13).contains(&value.abs()) {
        return format!("{value:e}");
    }
    format!("{value:.10}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

type Answer = Result<f64, String>;

fn calculate(source: &str) -> Vec<Option<Answer>> {
    let mut names = BTreeMap::from([
        ("pi", std::f64::consts::PI),
        ("π", std::f64::consts::PI),
        ("e", std::f64::consts::E),
    ]);
    let mut results = Vec::new();
    for line in source.split('\n') {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            results.push(None);
            continue;
        }
        let (name, text) = match line.split_once('=') {
            Some((name, text)) => (Some(name.trim()), text),
            None => (None, line),
        };
        if let Some(name) = name
            && (name.is_empty()
                || name.starts_with(char::is_numeric)
                || !name.chars().all(identifier_char)
                || matches!(name, "ans" | "pi" | "π" | "e"))
        {
            results.push(Some(Err("Invalid name".into())));
            continue;
        }
        let mut parser = Parser {
            rest: text,
            names: &names,
            lines: &results,
        };
        let answer = parser.expression(0, 0).and_then(|n| {
            if parser.rest.trim().is_empty() {
                Ok(n)
            } else {
                Err("Unexpected input".into())
            }
        });
        if let Ok(n) = answer {
            names.insert("ans", n);
            if let Some(name) = name {
                names.insert(name, n);
            }
        } else if let Some(name) = name {
            // A reassignment sees the previous value, but later lines must
            // not silently use it after a broken expression.
            names.remove(name);
        }
        results.push(Some(answer));
    }
    results
}

fn identifier_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

struct Parser<'a> {
    rest: &'a str,
    names: &'a BTreeMap<&'a str, f64>,
    lines: &'a [Option<Answer>],
}

impl<'a> Parser<'a> {
    fn take(&mut self, c: char) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix(c) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn consume(&mut self, accept: impl Fn(char) -> bool) -> &'a str {
        let start = self.rest;
        self.rest = start.trim_start_matches(accept);
        &start[..start.len() - self.rest.len()]
    }

    fn expression(&mut self, min: u8, depth: usize) -> Answer {
        if depth > 48 {
            return Err("Too deeply nested".into());
        }
        let mut n = if self.take('-') || self.take('−') {
            -self.expression(3, depth + 1)?
        } else if self.take('+') {
            self.expression(3, depth + 1)?
        } else {
            self.atom(depth)?
        };
        loop {
            if !n.is_finite() {
                return Err("Out of range".into());
            }
            self.rest = self.rest.trim_start();
            if self.take('%') {
                n /= 100.0;
                continue;
            }
            let Some(op) = self.rest.chars().next() else {
                break;
            };
            let (left, right) = match op {
                '+' | '-' | '−' => (1, 2),
                '*' | '/' | '×' | '÷' => (2, 3),
                '^' => (4, 4),
                _ => break,
            };
            if left < min {
                break;
            }
            self.rest = &self.rest[op.len_utf8()..];
            let rhs = self.expression(right, depth + 1)?;
            n = match op {
                '+' => n + rhs,
                '-' | '−' => n - rhs,
                '*' | '×' => n * rhs,
                '^' => n.powf(rhs),
                _ if rhs == 0.0 => return Err("Division by zero".into()),
                _ => n / rhs,
            };
        }
        Ok(n)
    }

    fn atom(&mut self, depth: usize) -> Answer {
        if self.take('(') {
            let n = self.expression(0, depth + 1)?;
            if !self.take(')') {
                return Err("Missing )".into());
            }
            return Ok(n);
        }
        if self.take('$') {
            let line = self.consume(|c| c.is_ascii_digit()).parse::<usize>().ok();
            return line
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| self.lines.get(i)?.as_ref()?.as_ref().ok().copied())
                .ok_or_else(|| "Invalid line".into());
        }
        if self
            .rest
            .starts_with(|c: char| c.is_ascii_digit() || c == '.')
        {
            let start = self.rest;
            self.consume(|c| c.is_ascii_digit());
            if self.take_decimal('.') {
                self.consume(|c| c.is_ascii_digit());
            }
            if self.take_decimal('e') || self.take_decimal('E') {
                if !self.take_decimal('+') {
                    self.take_decimal('-');
                }
                self.consume(|c| c.is_ascii_digit());
            }
            return start[..start.len() - self.rest.len()]
                .parse()
                .map_err(|_| "Invalid number".into());
        }
        let name = self.consume(identifier_char);
        if name.is_empty() {
            return Err("Expected a value".into());
        }
        if !self.take('(') {
            return self
                .names
                .get(name)
                .copied()
                .ok_or_else(|| format!("Unknown {name}"));
        }
        let x = self.expression(0, depth + 1)?;
        let y = if self.take(',') {
            Some(self.expression(0, depth + 1)?)
        } else {
            None
        };
        if !self.take(')') {
            return Err("Missing )".into());
        }
        Ok(match (name, y) {
            ("sqrt", None) => x.sqrt(),
            ("abs", None) => x.abs(),
            ("round", None) => x.round(),
            ("ln", None) => x.ln(),
            ("log", None) => x.log10(),
            ("sin", None) => x.sin(),
            ("cos", None) => x.cos(),
            ("tan", None) => x.tan(),
            ("min", Some(y)) => x.min(y),
            ("max", Some(y)) => x.max(y),
            _ => return Err(format!("Check {name}(…)")),
        })
    }

    // Whitespace terminates numbers, including scientific notation.
    fn take_decimal(&mut self, c: char) -> bool {
        if let Some(rest) = self.rest.strip_prefix(c) {
            self.rest = rest;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_comments_and_relative_and_absolute_results() {
        let rows = calculate("price = 120\n# mark up\nprice × 15%\n$1 + ans\nmax(1, ans/2)");
        assert_eq!(
            rows,
            [
                Some(Ok(120.0)),
                None,
                Some(Ok(18.0)),
                Some(Ok(138.0)),
                Some(Ok(69.0))
            ]
        );
        assert_eq!(
            calculate("-2^2 + 2^3^2\nsqrt(9) + sin(pi/2)\n.5e-2"),
            [Some(Ok(508.0)), Some(Ok(4.0)), Some(Ok(0.005))]
        );
        assert_eq!(display(0.1 + 0.2), "0.3");
        assert_eq!(calculate("x = 4\nx = x + 1\nx * 3")[2], Some(Ok(15.0)));
    }

    #[test]
    fn errors_stay_local_and_nesting_is_bounded() {
        let rows = calculate("a=3\na=4/0\na+1\n$7\nsqrt(-1)\n2 x\n5\n$0\n1e400");
        for i in [1, 2, 3, 4, 5, 7, 8] {
            assert!(rows[i].as_ref().unwrap().is_err());
        }
        assert_eq!(rows[6], Some(Ok(5.0)));
        assert!(calculate(&"(".repeat(20_000))[0].as_ref().unwrap().is_err());
    }
}
