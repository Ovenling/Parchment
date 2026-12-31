//! Advanced search has its own tree. Simple searches stay on the existing
//! FTS/fuzzy path, with adjacent filters retaining their usual semantics.
use super::{Lexeme, Query, Token, tokens};
use anyhow::{Result, anyhow, bail, ensure};
use regex::{Regex, RegexBuilder};
use std::iter::Peekable;

const MAX_BYTES: usize = 8192;
const MAX_TOKENS: usize = 96;
const MAX_DEPTH: usize = 16;
const MAX_PATTERNS: usize = 8;
const PATTERN_BYTES: usize = 2048;
const REGEX_LIMIT: usize = 1024 * 1024;

#[derive(Clone)]
pub(in crate::app::search) enum Expr {
    Text(String),
    Pattern(Regex),
    Filter(Box<Query>),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}

pub(super) fn parse(raw: &str) -> Result<Query> {
    ensure!(
        raw.len() <= MAX_BYTES,
        "Shorten the search to {MAX_BYTES} bytes or less."
    );
    let parts = tokens(raw).take(MAX_TOKENS + 1).collect::<Vec<_>>();
    ensure!(
        parts.len() <= MAX_TOKENS,
        "Use at most {MAX_TOKENS} terms and operators."
    );
    let mut parser = Parser {
        parts: parts.into_iter().peekable(),
        terms: Vec::new(),
        patterns: 0,
    };
    let expression = parser.or(0, false)?;
    ensure!(
        parser.parts.next().is_none(),
        "Remove the extra closing parenthesis."
    );
    Ok(Query {
        text: parser.terms.join(" "),
        expression: Some(Box::new(expression)),
        ..Query::default()
    })
}

struct Parser<'a> {
    parts: Peekable<std::vec::IntoIter<Token<'a>>>,
    terms: Vec<String>,
    patterns: usize,
}

impl Parser<'_> {
    // Precedence from weakest to strongest: OR, explicit or implicit AND,
    // then NOT. Track polarity so only positive literals feed highlighting.
    fn or(&mut self, depth: usize, negative: bool) -> Result<Expr> {
        let mut left = self.and(depth, negative)?;
        while self.parts.next_if(|t| t.kind == Lexeme::Or).is_some() {
            let right = self.and(depth, negative)?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self, depth: usize, negative: bool) -> Result<Expr> {
        let mut left = self.operand(depth, negative)?;
        while let Some(next) = self.parts.peek() {
            match next.kind {
                Lexeme::Close | Lexeme::Or => break,
                Lexeme::And => {
                    self.parts.next();
                }
                _ => {}
            }
            let right = self.operand(depth, negative)?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn operand(&mut self, depth: usize, negative: bool) -> Result<Expr> {
        ensure!(
            depth <= MAX_DEPTH,
            "Use at most {MAX_DEPTH} nested groups or NOT operators."
        );
        let Some(t) = self.parts.next() else {
            bail!("Enter a search term after the operator or opening parenthesis.");
        };
        match t.kind {
            Lexeme::And | Lexeme::Or => bail!("Enter a search term before AND or OR."),
            Lexeme::Close => bail!("Enter a search term before the closing parenthesis."),
            Lexeme::Not => Ok(Expr::Not(Box::new(self.operand(depth + 1, !negative)?))),
            Lexeme::Open => {
                let group = self.or(depth + 1, negative)?;
                ensure!(
                    self.parts.next_if(|t| t.kind == Lexeme::Close).is_some(),
                    "Add a closing parenthesis to finish the group."
                );
                Ok(group)
            }
            Lexeme::Text => {
                ensure!(t.closed, "Close the quotation mark to finish your search.");
                ensure!(
                    !t.value.trim().is_empty(),
                    "Enter text between the quotation marks."
                );
                if !negative {
                    self.terms.push(t.value.clone());
                }
                Ok(Expr::Text(t.value))
            }
            Lexeme::Pattern { flags, delimiter } => {
                self.patterns += 1;
                ensure!(
                    self.patterns <= MAX_PATTERNS,
                    "Use at most {MAX_PATTERNS} regular expressions."
                );
                if !t.closed {
                    match delimiter {
                        Some('/') => bail!("Close the regular expression with /."),
                        _ => bail!("Close the regular expression with a quotation mark."),
                    }
                }
                Ok(Expr::Pattern(compile(&t.value, flags)?))
            }
            Lexeme::Filter(mut name) => {
                let mut query = Query::default();
                let mut filter = t;
                // type:task type:code means either kind. An explicit AND
                // instead leaves two independent predicates in the tree.
                loop {
                    ensure!(
                        filter.closed,
                        "Close the quotation mark to finish your search."
                    );
                    query.operator(&name.to_ascii_lowercase(), &filter.value, filter.quoted)?;
                    let Some(Lexeme::Filter(next)) = self.parts.peek().map(|t| t.kind) else {
                        break;
                    };
                    name = next;
                    filter = self.parts.next().unwrap();
                }
                Ok(Expr::Filter(Box::new(query)))
            }
        }
    }
}

fn compile(pattern: &str, flags: &str) -> Result<Regex> {
    ensure!(!pattern.is_empty(), "Enter a regular expression.");
    ensure!(
        pattern.len() <= PATTERN_BYTES,
        "Shorten the regular expression to {PATTERN_BYTES} bytes or less."
    );
    let mut builder = RegexBuilder::new(pattern);
    for (i, flag) in flags.char_indices() {
        ensure!(
            !flags[..i].contains(flag),
            "The regular expression flag {flag} is repeated."
        );
        match flag {
            'i' => builder.case_insensitive(true),
            'm' => builder.multi_line(true),
            's' => builder.dot_matches_new_line(true),
            'x' => builder.ignore_whitespace(true),
            _ => bail!("Unknown regular expression flag {flag}. Use i, m, s or x."),
        };
    }
    builder
        .nest_limit(64)
        .size_limit(REGEX_LIMIT)
        .dfa_size_limit(REGEX_LIMIT)
        .build()
        .map_err(|err| {
            // The full parser diagnostic repeats the entire input. Keep the
            // actionable explanation small enough for the search dialog.
            let diagnostic = err.to_string();
            let reason = diagnostic.lines().last().unwrap_or("invalid syntax");
            anyhow!(
                "Invalid regular expression: {}",
                reason.trim_start_matches("error: ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::super::{Source, is_advanced, operators};
    use super::*;

    fn tree(raw: &str) -> Result<Expr> {
        let query = Query::parse(raw)?;
        assert!(query.advanced());
        Ok(*query.expression.unwrap())
    }

    #[test]
    fn plain_search_keeps_literal_words_urls_and_filter_alternatives() -> Result<()> {
        let raw = r#"and or not NOT-now ORANGE pre-AND https://example.org/foo_(bar)/a-b "/path" "OR" type:task hello type:code"#;
        assert!(!is_advanced(raw));
        let query = Query::parse(raw)?;
        assert!(!query.advanced());
        assert!(query.sources == [Source::Task, Source::Code]);
        assert_eq!(
            query.text,
            "and or not NOT-now ORANGE pre-AND https://example.org/foo_(bar)/a-b /path OR hello"
        );
        Ok(())
    }

    #[test]
    fn precedence_quotes_and_implicit_conjunction() -> Result<()> {
        let raw = r#""red OR blue" OR rust NOT android AND (linux OR ios)"#;
        assert_eq!(Query::parse(raw)?.text, "red OR blue rust linux ios");
        let Expr::Or(phrase, rhs) = tree(raw)? else {
            panic!()
        };
        assert!(matches!(*phrase, Expr::Text(s) if s == "red OR blue"));
        let Expr::And(implicit, grouped) = *rhs else {
            panic!()
        };
        assert!(matches!(*grouped, Expr::Or(_, _)));
        let Expr::And(left, right) = *implicit else {
            panic!()
        };
        assert!(matches!(*left, Expr::Text(s) if s == "rust"));
        assert!(matches!(*right, Expr::Not(_)));
        let nested = Query::parse("NOT (apple OR NOT pear) berry /peach/i")?;
        assert_eq!(nested.text, "pear berry");
        Ok(())
    }

    #[test]
    fn filter_runs_are_grouped_until_an_operator() -> Result<()> {
        let raw = r#"(type:task type:code in:"New (year)") OR type:page AND type:title"#;
        let Expr::Or(grouped, separate) = tree(raw)? else {
            panic!()
        };
        let Expr::Filter(q) = *grouped else { panic!() };
        assert!(!q.advanced());
        assert!(q.sources == [Source::Task, Source::Code]);
        assert!(q.locations[0].exact && q.locations[0].named("New (year)"));
        let Expr::And(page, title) = *separate else {
            panic!()
        };
        assert!(matches!(*page, Expr::Filter(q) if q.pages && q.sources.is_empty()));
        assert!(matches!(*title, Expr::Filter(q) if !q.pages && q.sources == [Source::Title]));
        Ok(())
    }

    #[test]
    fn only_real_filters_have_chip_ranges() {
        let raw = r#"🍐 (in:  "Café (2026)" OR type:) AND /a\/ type:task is:done/i OR regex:"is:open on:today" (type: is:done)"#;
        let chips = operators(raw);
        let spans = chips
            .iter()
            .map(|op| (&raw[op.range.clone()], op.valid))
            .collect::<Vec<_>>();
        assert_eq!(
            spans,
            [
                (r#"in:  "Café (2026)""#, true),
                ("type:", false),
                ("type: ", false),
                ("is:done", true)
            ]
        );
        assert_eq!(chips[1].value_start, chips[1].range.end);
        assert_eq!(chips[2].range.end, chips[3].range.start);
        assert!(operators(r#"/unfinished is:done type:page"#).is_empty());
        assert!(operators(r#"regex:"in:work is:done"#).is_empty());
    }

    #[test]
    fn regex_forms_respect_escaping_flags_and_inner_parentheses() -> Result<()> {
        for (raw, yes, no) in [
            (r#"/foo\/bar/i"#, "FOO/bar", "foobar"),
            (r#"/foo[/]bar/"#, "foo/bar", "Foo/bar"),
            (r#"/^foo . bar$/imsx"#, "other\nFOO\nBAR\nmore", "foobar"),
            (r#"regex:\bfoo\d+\b"#, "foo42", "foo42a"),
            (r#"(regex:^PRJ-(\d+)$)"#, "PRJ-42", "PRJ-a"),
            (
                r#"regex:"a \"quoted\" word""#,
                r#"a "quoted" word"#,
                "a quoted word",
            ),
            (r#"REGEX: "a\\b \d+""#, r#"a\b 3"#, "ab 3"),
        ] {
            let Expr::Pattern(re) = tree(raw)? else {
                panic!("{raw}")
            };
            assert!(re.is_match(yes), "{raw}");
            assert!(!re.is_match(no), "{raw}");
        }
        Ok(())
    }

    #[test]
    fn incomplete_invalid_and_excessive_expressions_are_rejected() {
        for raw in [
            "OR apple",
            "apple AND",
            "NOT",
            "apple AND OR pear",
            "apple OR ()",
            "(apple",
            "apple)",
            "apple OR type:",
            "NOT is:unknown",
            "NOT \"oops",
            "NOT \"\"",
            "regex:",
            "regex:\"no",
            "/foo",
            "/(abc/",
            "//",
            "/a/g",
            "/a/ii",
            "/x{10000000}/",
        ] {
            assert!(Query::parse(raw).is_err(), "{raw}");
        }
        for raw in [
            "NOT ".repeat(MAX_DEPTH + 1) + "apple",
            "(".repeat(MAX_DEPTH + 1) + "apple" + &")".repeat(MAX_DEPTH + 1),
            "apple OR ".repeat(MAX_TOKENS / 2) + "pear",
            "/apple/ ".repeat(MAX_PATTERNS + 1),
            format!("/{}/", "a".repeat(PATTERN_BYTES + 1)),
            format!("apple OR {}", "a".repeat(MAX_BYTES)),
        ] {
            assert!(Query::parse(&raw).is_err());
        }
    }
}
