//! A formula keeps its original source in the text buffer. Shape one
//! unbreakable space per formula and restore a caret stop per source character
//! before using the galley for selection, search, links or IME positioning.
use super::*;
use egui::{Shape, Vec2, epaint::text::ByteRangeExt};
use std::ops::Range;

#[derive(Debug)]
struct Span {
    bytes: Range<usize>,
    chars: Range<usize>,
}

fn spans(source: &str) -> Vec<Span> {
    let mut found = Vec::new();
    let mut start = None;
    let mut escaped = false;
    let mut previous = None;
    for (index, (byte, ch)) in source.char_indices().enumerate() {
        if ch == '\n' {
            start = None;
        }
        if ch == '$' && !escaped {
            let next = source[byte + 1..].chars().next();
            let adjacent = previous == Some('$') || next == Some('$');
            if let Some((b, c)) = start.take()
                && !adjacent
                && !previous.is_some_and(char::is_whitespace)
                && !next.is_some_and(|c| c.is_ascii_digit())
            {
                found.push(Span {
                    bytes: b..byte + 1,
                    chars: c..index + 1,
                });
            } else if !adjacent && next.is_some_and(|c| !c.is_whitespace()) {
                start = Some((byte, index));
            }
        }
        escaped = ch == '\\' && !escaped;
        previous = Some(ch);
    }
    found
}

fn protected(marks: &Marks) -> bool {
    marks.code || marks.link.is_some() || marks.footnote.is_some()
}

struct Formula {
    source: Span,
    size: Vec2,
    shapes: Vec<Shape>,
    format: TextFormat,
}

fn copy_text(job: &LayoutJob, display: &mut LayoutJob, range: Range<usize>) {
    let first = job
        .sections
        .partition_point(|s| s.byte_range.as_usize().end <= range.start);
    for s in &job.sections[first..] {
        let part = s.byte_range.as_usize();
        if part.start >= range.end {
            break;
        }
        let mut format = s.format.clone();
        format.valign = egui::Align::Center;
        display.append(
            &job.text[part.start.max(range.start)..part.end.min(range.end)],
            0.,
            format,
        );
    }
}

pub(crate) fn layout(
    ui: &Ui,
    job: LayoutJob,
    text: &RichText,
    caret: Option<usize>,
) -> (Arc<Galley>, Arc<[Shape]>) {
    let mut formulas = Vec::new();
    if job.text.contains('$') {
        // Adjacent runs with the same appearance can be coalesced by egui.
        // Check protected source runs independently of layout sections.
        let mut pos = 0;
        let literal: Vec<_> = text
            .runs
            .iter()
            .filter_map(|run| {
                let start = pos;
                pos += run.text.len();
                protected(&run.marks).then_some(start..pos)
            })
            .collect();
        for span in spans(&job.text) {
            // Leave the entire source visible if the user is editing it.
            if caret.is_some_and(|c| span.chars.start < c && c < span.chars.end) {
                continue;
            }
            let i = literal.partition_point(|r| r.end <= span.bytes.start);
            if literal.get(i).is_some_and(|r| r.start < span.bytes.end) {
                continue;
            }
            let first = job
                .sections
                .partition_point(|s| s.byte_range.as_usize().end <= span.bytes.start);
            let format = &job.sections[first].format;
            let source = &job.text[span.bytes.start + 1..span.bytes.end - 1];
            if let Some((size, shapes)) =
                crate::widgets::inline_equation(ui, source, format.font_id.size, format.color)
                && size.x + 6. <= job.wrap.max_width
            {
                formulas.push(Formula {
                    source: span,
                    size,
                    shapes,
                    format: format.clone(),
                });
            }
        }
    }
    if formulas.is_empty() {
        return (ui.fonts_mut(|f| f.layout_job(job)), Arc::default());
    }
    // A tab is a single whitespace glyph whose advance scales with its font.
    // Measure the configured font, including its tab size, rather than assuming
    // a fixed width. This gives the line breaker one atomic item per formula.
    let advance = ui
        .fonts_mut(|f| {
            f.layout_no_wrap(
                "\t".to_owned(),
                FontId::monospace(32.),
                Color32::TRANSPARENT,
            )
        })
        .rows[0]
        .glyphs[0]
        .advance_width
        / 32.;
    let mut display = LayoutJob {
        wrap: job.wrap.clone(),
        first_row_min_height: job.first_row_min_height,
        ..Default::default()
    };
    let mut before = 0;
    for formula in &formulas {
        copy_text(&job, &mut display, before..formula.source.bytes.start);
        let mut format = formula.format.clone();
        format.font_id = FontId::monospace((formula.size.x + 6.) / advance);
        format.color = Color32::TRANSPARENT;
        format.valign = egui::Align::Center;
        format.line_height = Some(format.line_height.unwrap_or(0.).max(formula.size.y + 4.));
        display.append("\t", 0., format);
        before = formula.source.bytes.end;
    }
    copy_text(&job, &mut display, before..job.text.len());
    let mut galley = ui.fonts_mut(|f| f.layout_job(display));
    let mut formulas = formulas.into_iter().peekable();
    let mut shapes = Vec::new();
    let mut offset = 0;
    let placed = Arc::make_mut(&mut galley);
    for line in &mut placed.rows {
        if formulas
            .peek()
            .is_none_or(|f| f.source.chars.start >= offset + line.glyphs.len())
        {
            offset += line.char_count_including_newline().0;
            continue;
        }
        let center_y = line.rect().center().y;
        let row = Arc::make_mut(&mut line.row);
        for glyph in std::mem::take(&mut row.glyphs) {
            if formulas
                .peek()
                .is_some_and(|f| f.source.chars.start == offset)
            {
                let mut formula = formulas.next().unwrap();
                let pos = vec2(
                    line.pos.x + glyph.pos.x + (glyph.advance_width - formula.size.x) * 0.5,
                    center_y - formula.size.y * 0.5,
                );
                for shape in &mut formula.shapes {
                    shape.translate(pos);
                }
                shapes.extend(formula.shapes);
                let width = glyph.advance_width / formula.source.chars.len() as f32;
                for (i, ch) in job.text[formula.source.bytes].chars().enumerate() {
                    let mut cell = glyph;
                    cell.chr = ch;
                    cell.pos.x += i as f32 * width;
                    cell.advance_width = width;
                    row.glyphs.push(cell);
                }
                offset = formula.source.chars.end;
            } else {
                row.glyphs.push(glyph);
                offset += 1;
            }
        }
        offset += usize::from(line.ends_with_newline);
    }
    placed.job = Arc::new(job);
    (galley, shapes.into())
}

pub(super) struct Selected {
    block: usize,
    range: Range<usize>,
    pub wrapped: bool,
}

pub(super) fn selection(page: &Page, selection: Option<Selection>) -> Option<Selected> {
    let selection = selection?;
    if page.locked || selection.structural() {
        return None;
    }
    let ((i, start), (last, end)) = bounds(page, selection)?;
    if i != last || start == end || plain_text(page.blocks[i].kind) {
        return None;
    }
    let block = &page.blocks[i];
    let slice = block.text.slice(start..end);
    if slice.runs.iter().any(|r| protected(&r.marks)) {
        return None;
    }
    let plain = slice.plain();
    if plain.trim() != plain || plain.contains('\n') {
        return None;
    }
    let source = block.text.plain();
    for span in spans(&source) {
        if span.chars == (start..end)
            || span.chars == (start.saturating_sub(1)..end + 1) && start > 0
        {
            return Some(Selected {
                block: i,
                range: span.chars,
                wrapped: true,
            });
        }
        if start < span.chars.end && end > span.chars.start {
            return None;
        }
    }
    (!plain.contains('$')).then_some(Selected {
        block: i,
        range: start..end,
        wrapped: false,
    })
}

impl Selected {
    pub(super) fn toggle(self, editor: &mut Editor, page: &mut Page) {
        let block = &mut page.blocks[self.block];
        let Range { start, end } = self.range;
        let next = if self.wrapped {
            block.text.replace(end - 1..end, RichText::default());
            block.text.replace(start..start + 1, RichText::default());
            end - 2
        } else {
            let dollar = RichText::with_marks("$", block.text.marks_at(start + 1));
            block.text.replace(end..end, dollar.clone());
            block.text.replace(start..start, dollar);
            end + 2
        };
        editor.set_point(block.id, next, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_escaped_delimiters_currency_code_and_incomplete_math_literal() {
        for source in [
            r"Start \$x$ here",
            "Bought $5 and $8 items",
            "$$x$$",
            "$x +\ny$",
            "$x + y",
        ] {
            assert!(spans(source).is_empty(), "{source}");
        }
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            let text = RichText::with_marks(
                "$a^2$",
                Marks {
                    code: true,
                    ..Default::default()
                },
            );
            let (_, shapes) =
                super::super::layout(ui, BlockKind::Paragraph, &text, 300., false, None);
            assert!(shapes.is_empty());
            for source in [
                r"$\notacommand{a}$",
                r"$\frac{x}$",
                "$a+b+c+d+e+f+g+h+i+j+k+l+m+n+o+p$",
            ] {
                let (galley, shapes) = super::super::layout(
                    ui,
                    BlockKind::Paragraph,
                    &RichText::from_plain(source),
                    130.,
                    false,
                    None,
                );
                assert!(shapes.is_empty());
                assert_eq!(galley.text(), source);
            }
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn equation_wraps_as_one_and_preserves_original_character_positions() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            let before = "Δ one two three ";
            let math = r"$\frac{a^2}{\sqrt{b}}$";
            let source = format!("{before}{math} end");
            let mut text = RichText::from_plain(&source);
            let start = before.chars().count();
            let end = start + math.chars().count();
            text.format(start + 2..end - 1, |m| m.bold = true);
            let (mut galley, shapes) =
                super::super::layout(ui, BlockKind::Paragraph, &text, 145., false, None);
            assert!(!shapes.is_empty());
            assert_eq!(galley.text(), source);
            assert_eq!(
                galley
                    .rows
                    .iter()
                    .flat_map(|r| r.glyphs.iter().map(|g| g.chr))
                    .collect::<String>(),
                source
            );
            let first = galley.layout_from_cursor(CCursor::new(start + 1));
            assert_eq!(
                first.row,
                galley.layout_from_cursor(CCursor::new(end - 1)).row
            );
            let r = &galley.rows[first.row];
            assert!(r.size.y > 30.);
            let hit = galley
                .pos_from_cursor(CCursor::new(start + 1))
                .union(galley.pos_from_cursor(CCursor::new(end - 1)))
                .center();
            let caret = galley.cursor_from_pos(hit.to_vec2()).index.0;
            assert!((start + 1..end).contains(&caret));
            egui::text_selection::visuals::paint_text_selection(
                &mut galley,
                ui.visuals(),
                &CCursorRange::two(CCursor::new(start), CCursor::new(end)),
                None,
            );
            let (raw, shapes) =
                super::super::layout(ui, BlockKind::Paragraph, &text, 145., false, Some(caret));
            assert!(shapes.is_empty());
            assert_eq!(raw.text(), source);
            let (_, after) =
                super::super::layout(ui, BlockKind::Paragraph, &text, 145., false, Some(end));
            assert!(!after.is_empty());
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn inline_toggle_retains_marks_and_leaves_the_caret_after_the_result() {
        let mut editor = Editor::default();
        let mut page = Page::new("Proof");
        let id = page.blocks[0].id;
        page.blocks[0].text = RichText::from_plain("π x_1 end");
        page.blocks[0].text.format(2..3, |m| m.bold = true);
        let original = page.blocks[0].text.clone();
        editor.set_point(id, 2, false);
        editor.set_point(id, 5, true);
        selection(&page, editor.selection)
            .unwrap()
            .toggle(&mut editor, &mut page);
        assert_eq!(page.blocks[0].text.plain(), "π $x_1$ end");
        assert_eq!(editor.selection.unwrap().focus.offset, 7);
        editor.set_point(id, 2, true);
        let span = selection(&page, editor.selection).unwrap();
        assert!(span.wrapped);
        span.toggle(&mut editor, &mut page);
        assert_eq!(page.blocks[0].text, original);
    }

    #[test]
    fn moving_the_caret_into_one_equation_exposes_only_that_source() {
        let mut editor = Editor::default();
        let mut page = Page::new("Area");
        let text = "$a$ and $b$";
        page.blocks[0].text = RichText::from_plain(text);
        let id = page.blocks[0].id;
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut draw = |offset, edits: Vec<Event>| {
            editor.set_point(id, offset, false);
            editor.request_focus = true;
            ctx.run_ui(
                egui::RawInput {
                    events: edits,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(320.);
                    editor.show(ui, &mut page, &[], false, |_, _| {});
                },
            )
            .drop_without_applying_deltas();
            editor.layouts[&id].equations.len()
        };
        assert_eq!(draw(0, vec![]), 2);
        assert_eq!(draw(2, vec![Event::Text("^2".into())]), 1);
        assert!(draw(5, vec![]) > 2);
        assert_eq!(page.blocks[0].text.plain(), "$a^2$ and $b$");
    }
}
