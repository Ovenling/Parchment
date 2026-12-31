//! Math-mode LaTeX laid out as native egui text and vector rules. The parser
//! only accepts mathematical notation and never invokes a TeX interpreter.
use crate::theme::{self, Icon};
use eframe::egui::{self, FontFamily, FontId, Shape, Stroke, Ui, pos2, vec2};
use parchment_core::widgets::equation::State;

pub(super) trait EquationUi {
    fn show(&mut self, ui: &mut Ui);
    fn edit_source(&mut self, ui: &mut Ui, id: egui::Id);
}

impl EquationUi for State {
    fn show(&mut self, ui: &mut Ui) {
        let id = ui.make_persistent_id("math-source");
        // Keep the source at the top so the caret stays put when the
        // preview changes height or an incomplete expression becomes valid.
        let editing = self.source.trim().is_empty() || ui.memory(|m| m.has_focus(id));
        if editing {
            self.edit_source(ui, id);
        }
        if !self.source.trim().is_empty() {
            match render(ui, &self.source) {
                Ok(mut piece) => {
                    // Center the expression at its natural size. Long formulas
                    // pan inside the card without widening the writing column.
                    let width = ui.available_width().max(1.0);
                    egui::ScrollArea::both()
                        .id_salt("math-preview")
                        .max_width(width)
                        .max_height(280.0)
                        .min_scrolled_width(1.0)
                        .min_scrolled_height((piece.height() + 20.0).clamp(46.0, 280.0))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let size = vec2(
                                (piece.width + 12.0).max(width),
                                (piece.height() + 20.0).max(46.0),
                            );
                            let (_, rect) = ui.allocate_space(size);
                            let response =
                                ui.interact(rect, id.with("preview"), egui::Sense::click());
                            if response.hovered() && !editing {
                                ui.painter().rect_filled(rect, 6, theme::palette().control);
                            }
                            let center = rect.center()
                                - vec2(piece.width * 0.5, piece.height() * 0.5 - piece.up);
                            for shape in &mut piece.shapes {
                                shape.translate(center.to_vec2());
                            }
                            ui.painter().extend(piece.shapes);
                            if response
                                .accessible_name("Edit equation")
                                .on_hover_cursor(egui::CursorIcon::Text)
                                .on_hover_text("Click to edit LaTeX")
                                .clicked()
                            {
                                ui.memory_mut(|m| m.request_focus(id));
                                ui.ctx().request_repaint();
                            }
                        });
                }
                Err(error) => {
                    if !editing {
                        self.edit_source(ui, id);
                    }
                    ui.horizontal(|ui| {
                        ui.add(
                            theme::icon(ui, Icon::Glyph("circle-exclamation-point"), 15.0)
                                .tint(theme::palette().danger),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(error)
                                    .size(13.0)
                                    .color(theme::palette().danger),
                            )
                            .wrap(),
                        );
                    });
                }
            }
        }
    }

    fn edit_source(&mut self, ui: &mut Ui, id: egui::Id) {
        let finish = ui.memory(|m| m.has_focus(id))
            && ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || (!i.modifiers.shift
                        && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            });
        let mono = FontId::monospace(14.0);
        let field = ui
            .add(
                egui::TextEdit::multiline(&mut self.source)
                    .id(id)
                    .font(mono.clone())
                    .frame(
                        egui::Frame::new()
                            .fill(theme::palette().paper)
                            .corner_radius(6)
                            .inner_margin(egui::Margin::symmetric(9, 8)),
                    )
                    .desired_rows(1)
                    .hint_text(
                        egui::RichText::new(if ui.available_width() < 300.0 {
                            "Type LaTeX…"
                        } else {
                            r"Type LaTeX, e.g. \sqrt{x^2 + y^2}"
                        })
                        .font(mono),
                    )
                    .char_limit(4096)
                    .desired_width(f32::INFINITY),
            )
            .accessible_name("LaTeX source");
        crate::editor::block_field(&field);
        if finish {
            field.surrender_focus();
        }
        if finish || field.changed() || field.lost_focus() {
            ui.ctx().request_repaint();
        }
    }
}

type Math = Result<Piece, String>;

/// Coordinates are relative to the math axis (the bar of a fraction).
#[derive(Default)]
struct Piece {
    width: f32,
    up: f32,
    down: f32,
    shapes: Vec<Shape>,
}

impl Piece {
    fn height(&self) -> f32 {
        self.up + self.down
    }

    fn put(&mut self, mut piece: Piece, x: f32, y: f32) {
        self.width = self.width.max(x + piece.width);
        self.up = self.up.max(piece.up - y);
        self.down = self.down.max(piece.down + y);
        for shape in &mut piece.shapes {
            shape.translate(vec2(x, y));
        }
        self.shapes.append(&mut piece.shapes);
    }

    fn rule(&mut self, x1: f32, x2: f32, y: f32, size: f32) {
        self.shapes.push(Shape::line_segment(
            [pos2(x1, y), pos2(x2, y)],
            stroke(size),
        ));
    }
}

fn stroke(size: f32) -> Stroke {
    Stroke::new((size * 0.065).max(1.0), theme::palette().ink)
}

fn render(ui: &Ui, input: &str) -> Math {
    render_at(ui, input, 21.)
}

/// Inline content is measured at the surrounding text size. Return the
/// geometry relative to the top left of its reserved place in the line.
pub(crate) fn inline_equation(
    ui: &Ui,
    input: &str,
    size: f32,
    color: egui::Color32,
) -> Option<(egui::Vec2, Vec<Shape>)> {
    let mut piece = render_at(ui, input, size).ok()?;
    for shape in &mut piece.shapes {
        shape.translate(vec2(0., piece.up));
        if color != theme::palette().ink {
            egui::epaint::shape_transform::adjust_colors(shape, move |c| {
                if *c == theme::palette().ink {
                    *c = color;
                }
            });
        }
    }
    Some((vec2(piece.width, piece.height()), piece.shapes))
}

fn render_at(ui: &Ui, input: &str, size: f32) -> Math {
    let source = input.trim();
    let source = [("$$", "$$"), ("$", "$"), (r"\[", r"\]"), (r"\(", r"\)")]
        .into_iter()
        .find_map(|(l, r)| source.strip_prefix(l)?.strip_suffix(r))
        .unwrap_or(source);
    let mut tex = Tex {
        ui,
        rest: source,
        tokens: 0,
    };
    let piece = tex.row(size, 0)?;
    if !tex.rest.is_empty() {
        return Err("Unexpected closing delimiter".into());
    }
    if piece.shapes.is_empty() {
        return Err("Enter an expression".into());
    }
    Ok(piece)
}

struct Tex<'a> {
    ui: &'a Ui,
    rest: &'a str,
    tokens: usize,
}

impl<'a> Tex<'a> {
    fn take(&mut self, c: char) -> bool {
        if let Some(rest) = self.rest.strip_prefix(c) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn next(&mut self) -> Result<char, String> {
        let c = self.rest.chars().next().ok_or("Missing an argument")?;
        self.rest = &self.rest[c.len_utf8()..];
        Ok(c)
    }

    fn word(&mut self) -> &'a str {
        let start = self.rest;
        self.rest = self
            .rest
            .trim_start_matches(|c: char| c.is_ascii_alphabetic());
        &start[..start.len() - self.rest.len()]
    }

    fn literal(&mut self) -> Result<&'a str, String> {
        self.rest = self.rest.trim_start();
        let (text, rest) = self
            .rest
            .strip_prefix('{')
            .and_then(|s| s.split_once('}'))
            .ok_or("Expected {text}")?;
        self.rest = rest;
        Ok(text)
    }

    fn glyph(&self, s: &str, font: FontId) -> Piece {
        let text = self
            .ui
            .painter()
            .layout_no_wrap(s.to_owned(), font, theme::palette().ink);
        let width = text.size().x;
        let half = text.size().y * 0.5;
        Piece {
            width,
            up: half,
            down: half,
            shapes: vec![Shape::galley(pos2(0.0, -half), text, theme::palette().ink)],
        }
    }

    fn row(&mut self, size: f32, depth: usize) -> Math {
        let mut row = Piece::default();
        loop {
            self.rest = self.rest.trim_start();
            if self.rest.is_empty()
                || self.rest.starts_with(['}', '&'])
                || self.rest.starts_with(r"\\")
                || self.rest.starts_with(r"\end{")
                || self
                    .rest
                    .strip_prefix(r"\right")
                    .is_some_and(|s| !s.starts_with(|c: char| c.is_ascii_alphabetic()))
            {
                break;
            }
            if self.take('%') {
                self.rest = self.rest.split_once('\n').map_or("", |(_, rest)| rest);
                continue;
            }
            let limits = [r"\sum", r"\prod", r"\lim", r"\bigcup", r"\bigcap"]
                .iter()
                .any(|s| self.rest.starts_with(s));
            let mut base = self.atom(size, depth)?;
            let mut upper = None;
            let mut lower = None;
            loop {
                self.rest = self.rest.trim_start();
                let slot = if self.take('^') {
                    &mut upper
                } else if self.take('_') {
                    &mut lower
                } else {
                    break;
                };
                if slot.is_some() {
                    return Err("Group repeated scripts with braces".into());
                }
                *slot = Some(self.atom((size * 0.7).max(9.0), depth + 1)?);
            }
            let x = base.width + size * 0.05;
            let up = base.up;
            let down = base.down;
            let mut item = Piece::default();
            if limits {
                let width = upper
                    .iter()
                    .chain(lower.iter())
                    .fold(base.width, |w, p| w.max(p.width));
                let left = (width - base.width) * 0.5;
                item.put(base, left, 0.0);
                if let Some(p) = upper {
                    let (x, y) = ((width - p.width) * 0.5, -up - p.down);
                    item.put(p, x, y);
                }
                if let Some(p) = lower {
                    let (x, y) = ((width - p.width) * 0.5, down + p.up);
                    item.put(p, x, y);
                }
            } else {
                if let Some(p) = upper {
                    let y = -(up * 0.8).max(p.down + 1.0);
                    base.put(p, x, y);
                }
                if let Some(p) = lower {
                    let y = (down * 0.8).max(p.up + 1.0);
                    base.put(p, x, y);
                }
                item = base;
            }
            row.put(item, row.width, 0.0);
        }
        Ok(row)
    }

    fn atom(&mut self, size: f32, depth: usize) -> Math {
        self.tokens += 1;
        if depth > 28 || self.tokens > 1600 {
            return Err("Expression is too complex".into());
        }
        self.rest = self.rest.trim_start();
        let c = self.next()?;
        if c == '{' {
            let group = self.row(size, depth + 1)?;
            if !self.take('}') {
                return Err("Missing }".into());
            }
            return Ok(group);
        }
        if matches!(c, '}' | '_' | '^' | '&') {
            return Err("Expected a base or a group".into());
        }
        if c != '\\' {
            let font = if c.is_ascii_alphabetic() {
                FontId::new(size, FontFamily::Name("Italic".into()))
            } else {
                FontId::proportional(size)
            };
            let label = match c {
                '+' | '-' | '=' | '<' | '>' => format!(" {} ", if c == '-' { '−' } else { c }),
                _ => c.to_string(),
            };
            return Ok(self.glyph(&label, font));
        }
        let name = self.word();
        let small = (size * 0.88).max(9.0);
        let font = FontId::proportional(size);
        match name {
            "" => {
                let escaped = self.next()?;
                let spacing = match escaped {
                    ',' => 0.18,
                    ':' => 0.22,
                    ';' | ' ' => 0.3,
                    '!' => 0.0,
                    _ => return Ok(self.glyph(&escaped.to_string(), font)),
                };
                Ok(Piece {
                    width: spacing * size,
                    ..Default::default()
                })
            }
            "frac" | "dfrac" | "tfrac" | "binom" => {
                let a = self.atom(small, depth + 1)?;
                let b = self.atom(small, depth + 1)?;
                let mut out = Piece::default();
                let width = a.width.max(b.width) + size * 0.38;
                let (x, y) = ((width - a.width) * 0.5, -a.down - size * 0.12);
                out.put(a, x, y);
                let (x, y) = ((width - b.width) * 0.5, b.up + size * 0.12);
                out.put(b, x, y);
                out.width = width;
                if name == "binom" {
                    return Ok(self.fenced(out, "(", ")", size));
                }
                out.rule(0.0, width, 0.0, size);
                Ok(out)
            }
            "sqrt" => {
                let index = if self.take('[') {
                    let (index, rest) = self.rest.split_once(']').ok_or("Missing ]")?;
                    self.rest = rest;
                    Some(self.glyph(index, FontId::proportional(size * 0.55)))
                } else {
                    None
                };
                let inner = self.atom(size, depth + 1)?;
                let left = index
                    .as_ref()
                    .map_or(0.0, |i| (i.width - size * 0.32).max(0.0));
                let y = -inner.up - size * 0.07;
                let bottom = inner.down * 0.8;
                let mut out = Piece::default();
                out.put(inner, left + size * 0.74, 0.0);
                out.up = -y + 1.0;
                if let Some(index) = index {
                    out.put(index, 0.0, y * 0.42);
                }
                out.shapes.push(Shape::line(
                    vec![
                        pos2(left, 0.0),
                        pos2(left + size * 0.16, -size * 0.08),
                        pos2(left + size * 0.36, bottom),
                        pos2(left + size * 0.65, y),
                        pos2(out.width + 1.0, y),
                    ],
                    stroke(size),
                ));
                out.width += size * 0.13;
                Ok(out)
            }
            "bar" | "overline" | "underline" | "hat" | "vec" => {
                let mut inner = self.atom(size, depth + 1)?;
                let y = if name == "underline" {
                    inner.down += 2.0;
                    inner.down - 1.0
                } else {
                    inner.up += 3.0;
                    -inner.up + 2.0
                };
                let w = inner.width;
                if name == "hat" {
                    inner.shapes.push(Shape::line(
                        vec![pos2(0.0, y + 1.0), pos2(w / 2.0, y - 2.0), pos2(w, y + 1.0)],
                        stroke(size),
                    ));
                } else {
                    inner.rule(0.0, w, y, size);
                    if name == "vec" {
                        inner.shapes.push(Shape::line(
                            vec![pos2(w - 4.0, y - 3.0), pos2(w, y), pos2(w - 4.0, y + 3.0)],
                            stroke(size),
                        ));
                    }
                }
                Ok(inner)
            }
            "begin" => self.matrix(size, depth + 1),
            "left" => {
                let left = self.delimiter()?;
                let inner = self.row(size, depth + 1)?;
                self.rest = self.rest.strip_prefix(r"\right").ok_or(r"Missing \right")?;
                let right = self.delimiter()?;
                Ok(self.fenced(inner, &left, &right, size))
            }
            "text" | "mathrm" | "operatorname" | "mathbf" | "mathit" | "mathbb" => {
                let text = self.literal()?;
                let font = match name {
                    "mathbf" => theme::bold(size),
                    "mathit" => FontId::new(size, FontFamily::Name("Italic".into())),
                    _ => font,
                };
                let text = if name == "mathbb" {
                    match text {
                        "R" => "ℝ",
                        "N" => "ℕ",
                        "Z" => "ℤ",
                        "C" => "ℂ",
                        "Q" => "ℚ",
                        _ => text,
                    }
                } else {
                    text
                };
                Ok(self.glyph(text, font))
            }
            "quad" | "qquad" => Ok(Piece {
                width: if name == "quad" { size } else { size * 2.0 },
                ..Default::default()
            }),
            "limits" | "displaystyle" | "textstyle" => Ok(Piece::default()),
            "sin" | "cos" | "tan" | "log" | "ln" | "exp" | "lim" | "max" | "min" | "det"
            | "arcsin" | "arccos" | "arctan" | "cot" | "sec" | "csc" => Ok(self.glyph(name, font)),
            _ => {
                let s = symbol(name).ok_or_else(|| format!(r"Unsupported command \{name}"))?;
                let big = matches!(
                    name,
                    "int" | "sum" | "prod" | "oint" | "iint" | "iiint" | "bigcup" | "bigcap"
                );
                Ok(self.glyph(
                    s,
                    if big {
                        FontId::proportional(size * 1.45)
                    } else {
                        font
                    },
                ))
            }
        }
    }

    fn delimiter(&mut self) -> Result<String, String> {
        self.rest = self.rest.trim_start();
        if self.take('\\') {
            let word = self.word();
            if !word.is_empty() {
                return symbol(word)
                    .map(str::to_owned)
                    .ok_or("Unknown delimiter".into());
            }
        }
        Ok(self.next()?.to_string())
    }

    fn fenced(&self, mut inner: Piece, left: &str, right: &str, size: f32) -> Piece {
        let font = FontId::proportional(inner.height().max(size).min(110.0));
        if right != "." {
            let x = inner.width;
            inner.put(self.glyph(right, font.clone()), x, 0.0);
        }
        if left == "." {
            return inner;
        }
        let mut result = self.glyph(left, font);
        result.put(inner, result.width, 0.0);
        result
    }

    fn matrix(&mut self, size: f32, depth: usize) -> Math {
        let env = self.literal()?;
        let fences = match env {
            "matrix" | "aligned" => (".", "."),
            "pmatrix" => ("(", ")"),
            "bmatrix" => ("[", "]"),
            "vmatrix" => ("|", "|"),
            "cases" => ("{", "."),
            _ => return Err(format!("Unsupported environment {env}")),
        };
        let mut rows = Vec::new();
        let mut widths = Vec::<f32>::new();
        loop {
            let mut cells = Vec::new();
            loop {
                if rows.len() >= 32 || cells.len() >= 32 {
                    return Err("Matrix exceeds 32 rows or columns".into());
                }
                let cell = self.row(size, depth)?;
                if widths.len() == cells.len() {
                    widths.push(0.0);
                }
                widths[cells.len()] = widths[cells.len()].max(cell.width);
                cells.push(cell);
                if !self.take('&') {
                    break;
                }
            }
            let up = cells.iter().map(|p| p.up).fold(0.0, f32::max);
            let down = cells.iter().map(|p| p.down).fold(0.0, f32::max);
            rows.push((cells, up, down));
            if let Some(rest) = self.rest.strip_prefix(r"\\") {
                self.rest = rest;
                continue;
            }
            self.rest = self.rest.strip_prefix(r"\end").ok_or(r"Expected \end{…}")?;
            if self.literal()? != env {
                return Err("Mismatched environments".into());
            }
            break;
        }
        let mut y = -rows
            .iter()
            .map(|(_, up, down)| up + down + 3.0)
            .sum::<f32>()
            * 0.5;
        let mut out = Piece::default();
        for (cells, up, down) in rows {
            y += up;
            let mut x = 0.0;
            for (i, cell) in cells.into_iter().enumerate() {
                let offset = if env == "cases" || env == "aligned" && i % 2 == 1 {
                    0.0
                } else if env == "aligned" {
                    widths[i] - cell.width
                } else {
                    (widths[i] - cell.width) * 0.5
                };
                out.put(cell, x + offset, y);
                x += widths[i] + if env == "aligned" { 0.0 } else { size * 0.6 };
            }
            y += down + 3.0;
        }
        Ok(self.fenced(out, fences.0, fences.1, size))
    }
}

fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ε",
        "varepsilon" => "ϵ",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "vartheta" => "ϑ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "φ",
        "varphi" => "ϕ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "cdot" => " · ",
        "times" => " × ",
        "div" => " ÷ ",
        "pm" => " ± ",
        "mp" => " ∓ ",
        "ast" => " ∗ ",
        "circ" => " ∘ ",
        "le" | "leq" => " ≤ ",
        "ge" | "geq" => " ≥ ",
        "ne" | "neq" => " ≠ ",
        "approx" => " ≈ ",
        "equiv" => " ≡ ",
        "propto" => " ∝ ",
        "sim" => " ∼ ",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "sum" => "∑",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "prod" => "∏",
        "bigcup" | "cup" => "∪",
        "bigcap" | "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "in" => " ∈ ",
        "notin" => " ∉ ",
        "subset" => " ⊂ ",
        "subseteq" => " ⊆ ",
        "supset" => " ⊃ ",
        "supseteq" => " ⊇ ",
        "forall" => "∀",
        "exists" => "∃",
        "neg" => "¬",
        "land" | "wedge" => " ∧ ",
        "lor" | "vee" => " ∨ ",
        "to" | "rightarrow" => " → ",
        "leftarrow" => " ← ",
        "leftrightarrow" => " ↔ ",
        "Rightarrow" | "implies" => " ⇒ ",
        "Leftrightarrow" | "iff" => " ⇔ ",
        "mapsto" => " ↦ ",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lbrace" => "{",
        "rbrace" => "}",
        "vert" => "|",
        "Vert" => "‖",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "ldots" | "dots" => "…",
        "cdots" => "⋯",
        "degree" => "°",
        "perp" => "⊥",
        "angle" => "∠",
        "ell" => "ℓ",
        "hbar" => "ℏ",
        "prime" => "′",
        "bullet" => "•",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_expression_to_edit_and_return_to_preview() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut state = State { source: "x".into() };
        let frame = |state: &mut State, events| {
            let mut focused = false;
            let mut center = egui::Pos2::ZERO;
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(280.0);
                    state.show(ui);
                    let id = ui.make_persistent_id("math-source");
                    center = ui
                        .ctx()
                        .read_response(id.with("preview"))
                        .expect("rendered formula")
                        .interact_rect
                        .center();
                    focused = ui.memory(|m| m.has_focus(id));
                },
            )
            .drop_without_applying_deltas();
            (center, focused)
        };
        let (pos, focused) = frame(&mut state, vec![]);
        assert!(!focused);
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut state, vec![egui::Event::PointerMoved(pos)]);
        frame(&mut state, vec![click(true)]);
        assert!(frame(&mut state, vec![click(false)]).1);
        frame(&mut state, vec![egui::Event::Text("y".into())]);
        assert!(state.source.contains('y'));
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(!frame(&mut state, vec![enter]).1);
        assert!(!state.source.contains('\n'));
    }

    #[test]
    fn math_layout_stacks_and_rejects_incomplete_or_unsafe_commands() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            let base = render(ui, "x").unwrap();
            let quadratic = render(ui, r"$$x=\frac{-b\pm\sqrt{b^2-4ac}}{2a}$$").unwrap();
            assert!(quadratic.height() > base.height() * 1.8);
            assert!(render(ui, r"\sum_{k=0}^n k").unwrap().height() > base.height() * 2.0);
            let matrix = render(ui, r"\begin{pmatrix} 1&2 \\ \alpha&\beta \end{pmatrix}").unwrap();
            assert!(matrix.height() > 2.0 * base.height());
            assert!(render(ui, r"\left( \frac{a}{b} \right)").is_ok());
            for bad in [
                r"\frac{a}",
                r"\sqrt{",
                r"\input{a}",
                r"\begin{matrix}a",
                r"\left(",
                r"a^2^3",
            ] {
                assert!(render(ui, bad).is_err());
            }
            assert!(render(ui, &"{".repeat(1000)).is_err());
        })
        .drop_without_applying_deltas();
    }
}
