//! Code shares the page editor's selection, clipboard, IME and undo history.
//! Its line-oriented commands operate on scalar offsets, like egui's CCursor.

use super::*;

const INDENT: &str = "    ";

impl Editor {
    pub(super) fn code_newline(&mut self, page: &mut Page) {
        let Some(((i, at), _)) = self.selection.and_then(|s| bounds(page, s)) else {
            return;
        };
        let prefix = page.blocks[i].text.slice(0..at).plain();
        let line = prefix.rsplit('\n').next().unwrap_or_default();
        let mut insert = String::from("\n");
        insert.extend(line.chars().take_while(|c| matches!(c, ' ' | '\t')));
        if line.trim_end().ends_with(['{', '(', '[']) {
            insert.push_str(INDENT);
        }
        self.insert_text(page, &insert);
    }

    pub(super) fn indent_code(&mut self, page: &mut Page, i: usize, outdent: bool) {
        let Some(selection) = self.selection else {
            return;
        };
        let Some(((first, start), (last, end))) = bounds(page, selection) else {
            return;
        };
        if first != i || last != i {
            return;
        }
        let block = &mut page.blocks[i];
        if start == end && !outdent {
            let prefix = block.text.slice(0..start).plain();
            let column = prefix.chars().rev().take_while(|&c| c != '\n').count();
            self.insert_text(page, &INDENT[column % INDENT.len()..]);
            return;
        }

        // A selection ending at the start of the next line excludes that line.
        let source = block.text.plain();
        let mut result = String::with_capacity(source.len());
        let mut new_start = start;
        let mut new_end = end;
        let mut pos = 0;
        for (n, line) in source.split('\n').enumerate() {
            if n != 0 {
                result.push('\n');
            }
            let line_end = pos + line.chars().count();
            let selected = line_end >= start && (pos < end || start == end && pos == end);
            if selected && outdent {
                let removed = if line.starts_with('\t') {
                    1
                } else {
                    line.as_bytes()
                        .iter()
                        .take(INDENT.len())
                        .take_while(|&&b| b == b' ')
                        .count()
                };
                new_start -= removed.min(start.saturating_sub(pos));
                new_end -= removed.min(end.saturating_sub(pos));
                result.push_str(&line[removed..]);
            } else {
                if selected {
                    result.push_str(INDENT);
                    if pos <= start {
                        new_start += INDENT.len();
                    }
                    new_end += INDENT.len();
                }
                result.push_str(line);
            }
            pos = line_end + 1;
        }
        block.text = RichText::from_plain(result);
        let (anchor, focus) = if selection.anchor.offset > selection.focus.offset {
            (new_end, new_start)
        } else {
            (new_start, new_end)
        };
        self.set_point(block.id, anchor, false);
        self.set_point(block.id, focus, true);
    }
}
