//! Complete only the visible prefix of an in-flight reply. No invented
//! characters are ever saved, copied as the answer, or sent to the model.
use std::borrow::Cow;

pub(in crate::app::ai) fn parse(text: &str) -> super::Document {
    super::parse(&preview(text))
}

struct Mark {
    ch: char,
    count: usize,
    start: usize,
}

// The normal parser already renders an unfinished fenced block as code.
// Never supply its closing fence: that could activate a partial embed.
fn fence_marker(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start_matches([' ', '\t', '>']);
    let ch @ ('`' | '~') = line.chars().next()? else {
        return None;
    };
    let rest = line.trim_start_matches(ch);
    let count = line.len() - rest.len();
    (count >= 3).then_some((ch, count, rest))
}

fn preview(text: &str) -> Cow<'_, str> {
    let mut fence = None;
    let mut marks = Vec::<Mark>::new();
    let mut destination: Option<(usize, usize)> = None;
    let mut offset = 0;
    for raw in text.split_inclusive('\n') {
        let line = raw.trim_end_matches(['\r', '\n']);
        let start = offset;
        offset += raw.len();
        let marker = fence_marker(line);
        if let Some((ch, count)) = fence {
            if let Some((end, n, tail)) = marker
                && ch == end
                && n >= count
                && tail.trim().is_empty()
            {
                fence = None;
            } else if !raw.ends_with('\n')
                && !line.trim().is_empty()
                && line.trim().len() < count
                && line.trim().chars().all(|c| c == ch)
            {
                // A partial closing fence is not part of the code sample.
                return Cow::Borrowed(&text[..start]);
            }
            continue;
        }
        if let Some((ch, count, _)) = marker {
            fence = Some((ch, count));
            marks.clear();
            destination = None;
            continue;
        }
        if line.trim().is_empty() {
            marks.clear();
            destination = None;
            continue;
        }

        let thematic = matches!(line.trim(), "***" | "___");
        let mut chars = line.char_indices().peekable();
        let mut url = false;
        while let Some((i, ch)) = chars.next() {
            // Match the maximum nesting accepted by the transcript renderer.
            if marks.len() > 48 {
                return Cow::Borrowed(text);
            }
            if ch.is_whitespace() {
                url = false;
            }
            let code = marks.last().filter(|m| m.ch == '`');
            if code.is_none() && ch == '\\' {
                chars.next_if(|(_, c)| c.is_ascii_punctuation());
                continue;
            }
            if let Some((_, depth)) = destination.as_mut() {
                match ch {
                    '(' => *depth += 1,
                    ')' if *depth == 0 => destination = None,
                    ')' => *depth -= 1,
                    _ => {}
                }
                continue;
            }
            if ch == '`' {
                let mut count = 1;
                while chars.next_if(|(_, c)| *c == ch).is_some() {
                    count += 1;
                }
                match code {
                    Some(m) if m.count == count => {
                        marks.pop();
                    }
                    None => marks.push(Mark {
                        ch,
                        count,
                        start: start + i,
                    }),
                    _ => {}
                }
                continue;
            }
            if code.is_some() {
                continue;
            }
            if (ch == ':' && line[i..].starts_with("://"))
                || (ch == 'w' && line[i..].starts_with("www."))
            {
                url = true;
            }
            if !matches!(ch, '*' | '_' | '~' | '[' | ']') {
                continue;
            }
            if ch == ']' {
                if let Some(open) = marks.pop_if(|m| m.ch == '[') {
                    if let Some((index, _)) = chars.next_if(|(_, c)| *c == '(') {
                        destination = Some((start + index, 0));
                    } else if start + i + 1 == text.len()
                        && !text[..open.start].ends_with(']')
                        && !text[..open.start]
                            .chars()
                            .next_back()
                            .is_some_and(char::is_alphanumeric)
                        && !text.contains("]:")
                    {
                        // Avoid flashing the brackets between the ] and (
                        // tokens. Preserve checkboxes and numeric citations.
                        let label = &text[open.start + 1..start + i];
                        if !matches!(label, "x" | "X") && label.contains(char::is_alphabetic) {
                            destination = Some((text.len(), 0));
                        }
                    }
                }
                continue;
            }

            let prior = line[..i].chars().next_back();
            let boundary = prior.is_none_or(|c| c.is_whitespace() || c.is_ascii_punctuation());
            if ch == '[' {
                if !url {
                    marks.push(Mark {
                        ch,
                        count: 1,
                        start: start + i,
                    });
                }
                continue;
            }
            let mut count = 1;
            while chars.next_if(|(_, c)| *c == ch).is_some() {
                count += 1;
            }
            if count > 3 || thematic {
                continue;
            }
            let following = chars.peek().map(|(_, c)| *c);
            if prior.is_some_and(|c| !c.is_whitespace())
                && (ch != '_' || following.is_none_or(|c| !c.is_alphanumeric()))
                && marks.last().is_some_and(|m| m.ch == ch)
            {
                // A token can end halfway through a closing pair, or close
                // several nested styles at once.
                while count > 0
                    && let Some(last) = marks.last_mut().filter(|m| m.ch == ch)
                {
                    let used = count.min(last.count);
                    last.count -= used;
                    count -= used;
                    if last.count == 0 {
                        marks.pop();
                    }
                }
            } else if boundary
                && !url
                && (ch != '~' || count == 2)
                && following.is_none_or(|c| !c.is_whitespace())
            {
                marks.push(Mark {
                    ch,
                    count,
                    start: start + i,
                });
            }
        }
    }

    if marks.is_empty() && destination.is_none() {
        return Cow::Borrowed(text);
    }

    let mut out = if let Some((start, _)) = destination {
        // Render the label, never the unfinished destination. An empty
        // destination is inert in Link::parse, including for workspace IDs.
        format!("{}()", &text[..start])
    } else {
        text.trim_end().to_owned()
    };
    for mark in marks.into_iter().rev() {
        if mark.ch == '['
            && text[..mark.start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        {
            // An indexing expression like items[0 isn't a link until ]( arrives.
            continue;
        }
        if mark.start + mark.count == out.len() {
            // A delimiter with no text yet would render as punctuation.
            out.truncate(mark.start);
            out.truncate(out.trim_end().len());
        } else if mark.ch == '[' {
            out.push_str("]()");
        } else if mark.ch == '`' {
            let trailing = out.len() - out.trim_end_matches('`').len();
            out.extend(std::iter::repeat_n(
                '`',
                mark.count.saturating_sub(trailing),
            ));
        } else {
            out.extend(std::iter::repeat_n(mark.ch, mark.count));
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_nested_styles_and_partial_closing_runs() {
        for (partial, expected) in [
            ("A *word", "A *word*"),
            ("**bold*", "**bold**"),
            ("~~old~", "~~old~~"),
            ("__name", "__name__"),
            ("**bold *italic", "**bold *italic***"),
            (
                "- **Unicode 🌱 and `sum(a, b)",
                "- **Unicode 🌱 and `sum(a, b)`**",
            ),
            ("Use ``x`y", "Use ``x`y``"),
            ("Use ``x`", "Use ``x``"),
            ("Start **", "Start"),
            ("Start `", "Start"),
            ("**trailing space ", "**trailing space**"),
            (
                "An *earlier paragraph\n\n*new",
                "An *earlier paragraph\n\n*new*",
            ),
        ] {
            assert_eq!(preview(partial), expected, "{partial}");
        }
    }

    #[test]
    fn destinations_are_inert_until_the_real_closing_parenthesis() {
        let id = super::super::Id::new_v4();
        let partial = format!("See [Kitchen](parchment://page/{id}");
        assert_eq!(preview("See [Kit"), "See [Kit]()");
        assert_eq!(preview("See [Kitchen]"), "See [Kitchen]()");
        assert_eq!(preview(&partial), "See [Kitchen]()");
        assert!(parse(&partial).references().is_empty());
        assert_eq!(parse(&format!("{partial})")).references(), [id]);
        assert_eq!(
            preview("**See [dish](https://host/a(b)"),
            "**See [dish]()**"
        );
        assert_eq!(preview("See [dish]("), "See [dish]()");
        assert_eq!(preview("See![alt](https://host"), "See![alt]()");
        assert_eq!(preview("[]("), "[]()");
    }

    #[test]
    fn leaves_code_fences_and_literal_syntax_alone() {
        let id = super::super::Id::new_v4();
        let card = format!("```parchment\n{{\"kind\":\"page\",\"id\":\"{id}\"}}");
        assert_eq!(parse(&card).embeds().count(), 0);
        assert_eq!(parse(&format!("{card}\n``")).embeds().count(), 0);
        for text in [
            "```rust\nlet x = [1, 2];\n**literal",
            "~~~markdown\n[label](https://host",
            "`[link](url) *x [`",
            r"\*literal \`code \[label](example",
            "https://example.org/_path/*x",
            "items[0",
            "items[key]",
            "Source [1]",
            "- [x]",
            "x * y = 5 and some_name",
            "***",
            "**closed** [label](https://host/one(two))",
            "- [ ] item",
        ] {
            assert_eq!(preview(text), text);
        }
    }
}
