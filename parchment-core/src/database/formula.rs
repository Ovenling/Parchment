use std::{collections::BTreeSet, fmt::Write as _};

use serde::{Deserialize, Serialize};

use super::{Property, PropertyKind, Value};
use crate::model::Id;

mod eval;

const MAX_SOURCE_BYTES: usize = 16_384;
const MAX_NODES: usize = 256;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Formula {
    // Children precede their parent. The final node is the root of the expression.
    nodes: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Node {
    Number(f64),
    Text(String),
    Bool(bool),
    Blank,
    Reference(Id),
    Call {
        function: Function,
        args: Vec<usize>,
    },
    Unary {
        op: Unary,
        argument: usize,
    },
    Binary {
        op: Binary,
        left: usize,
        right: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Unary {
    Negate,
    Not,
    Abs,
    Round,
}

impl Unary {
    fn name(self) -> &'static str {
        match self {
            Self::Negate => "-",
            Self::Not => "!",
            Self::Abs => "abs",
            Self::Round => "round",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Binary {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Min,
    Max,
    Coalesce,
    Equal,
    NotEqual,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
    And,
    Or,
}

impl Binary {
    // Longer operators come first so <= is read as one token.
    const INFIX: &'static [(&'static str, Self, u8)] = &[
        ("||", Self::Or, 1),
        ("&&", Self::And, 2),
        ("==", Self::Equal, 3),
        ("=", Self::Equal, 3),
        ("!=", Self::NotEqual, 3),
        ("<=", Self::LessEqual, 3),
        (">=", Self::GreaterEqual, 3),
        ("<", Self::Less, 3),
        (">", Self::Greater, 3),
        ("+", Self::Add, 4),
        ("-", Self::Subtract, 4),
        ("*", Self::Multiply, 5),
        ("/", Self::Divide, 5),
        ("%", Self::Modulo, 5),
    ];

    fn infix(self) -> Option<(&'static str, u8)> {
        Self::INFIX
            .iter()
            .find_map(|&(token, op, precedence)| (self == op).then_some((token, precedence)))
    }
    fn name(self) -> &'static str {
        match self {
            Self::Min => "min",
            Self::Max => "max",
            Self::Coalesce => "coalesce",
            op => op.infix().unwrap().0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Function {
    If,
    Title,
    Empty,
    Text,
    Number,
    Upper,
    Lower,
    Trim,
    Length,
    Concat,
    Contains,
    StartsWith,
    EndsWith,
    Replace,
    Substring,
    Today,
    Date,
    DateAdd,
    DateSubtract,
    DateBetween,
    FormatDate,
    Year,
    Month,
    Day,
    Weekday,
}

impl Function {
    const ALL: &'static [(Self, &'static str, usize, usize)] = &[
        (Self::If, "if", 3, 3),
        (Self::Title, "title", 0, 0),
        (Self::Empty, "empty", 1, 1),
        (Self::Text, "text", 1, 1),
        (Self::Number, "number", 1, 1),
        (Self::Upper, "upper", 1, 1),
        (Self::Lower, "lower", 1, 1),
        (Self::Trim, "trim", 1, 1),
        (Self::Length, "length", 1, 1),
        (Self::Concat, "concat", 1, MAX_NODES - 1),
        (Self::Contains, "contains", 2, 2),
        (Self::StartsWith, "startsWith", 2, 2),
        (Self::EndsWith, "endsWith", 2, 2),
        (Self::Replace, "replace", 3, 3),
        (Self::Substring, "substring", 2, 3),
        (Self::Today, "today", 0, 0),
        (Self::Date, "date", 1, 1),
        (Self::DateAdd, "dateAdd", 2, 3),
        (Self::DateSubtract, "dateSubtract", 2, 3),
        (Self::DateBetween, "dateBetween", 2, 3),
        (Self::FormatDate, "formatDate", 2, 2),
        (Self::Year, "year", 1, 1),
        (Self::Month, "month", 1, 1),
        (Self::Day, "day", 1, 1),
        (Self::Weekday, "weekday", 1, 1),
    ];

    fn signature(self) -> &'static (Self, &'static str, usize, usize) {
        Self::ALL.iter().find(|spec| spec.0 == self).unwrap()
    }

    fn check_arity(self, count: usize) -> Result<(), String> {
        let &(_, name, min, max) = self.signature();
        if (min..=max).contains(&count) {
            return Ok(());
        }
        let count = if min == max {
            min.to_string()
        } else {
            format!("{min} to {max}")
        };
        Err(format!("{name}() expects {count} arguments"))
    }
}

impl Formula {
    pub(crate) fn remap_references(&mut self, map: impl Fn(Id) -> Id) {
        for node in &mut self.nodes {
            if let Node::Reference(id) = node {
                *id = map(*id);
            }
        }
    }

    pub fn parse(
        source: &str,
        resolve: impl FnMut(&str) -> Result<Id, String>,
    ) -> Result<Self, String> {
        Self::parse_detailed(source, resolve).map_err(|error| match error.offset {
            Some(at) => format!("{} at character {}", error.message, at + 1),
            None => error.message,
        })
    }

    pub fn parse_detailed(
        source: &str,
        resolve: impl FnMut(&str) -> Result<Id, String>,
    ) -> Result<Self, Diagnostic> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(Diagnostic {
                message: format!("Formula exceeds {MAX_SOURCE_BYTES} bytes"),
                offset: None,
            });
        }
        let mut parser = Parser {
            source,
            position: 0,
            nodes: Vec::new(),
            resolve,
        };
        parser.expression(0, 1)?;
        parser.skip_space();
        if let Some(ch) = parser.peek() {
            return Err(parser.error(format!("Unexpected {ch:?}")));
        }
        let formula = Self {
            nodes: parser.nodes,
        };
        formula
            .validate()
            .map_err(|message| source_error(source, source.len(), message))?;
        Ok(formula)
    }

    pub fn to_source(&self, name: impl Fn(Id) -> Option<String>) -> String {
        if self.validate().is_err() {
            return "<invalid formula>".to_owned();
        }
        let mut result = String::new();
        self.write_source(self.nodes.len() - 1, 0, &name, &mut result);
        result
    }

    pub fn references(&self) -> Vec<Id> {
        if self.validate().is_err() {
            return Vec::new();
        }
        let mut seen = BTreeSet::new();
        self.nodes
            .iter()
            .filter_map(|node| match *node {
                Node::Reference(id) if seen.insert(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    /// Numeric convenience API used by arithmetic-only callers.
    pub fn evaluate(
        &self,
        mut lookup: impl FnMut(Id) -> Result<Option<f64>, String>,
    ) -> Result<Option<f64>, String> {
        match self.evaluate_typed("", |id| lookup(id).map(|value| value.map(Value::Number)))? {
            Some(Value::Number(n)) => Ok(Some(n)),
            None => Ok(None),
            _ => Err("Expected a numeric formula result".into()),
        }
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        let count = self.nodes.len();
        if count == 0 || count > MAX_NODES {
            return Err("Invalid formula size".into());
        }

        let mut used = [false; MAX_NODES];
        let mut depths = [0_usize; MAX_NODES];
        let mut literals = 0;
        for (index, node) in self.nodes.iter().enumerate() {
            let pair;
            let children: &[usize] = match node {
                Node::Number(value) if !value.is_finite() => {
                    return Err("Formula contains a non-finite number".into());
                }
                Node::Text(text) => {
                    literals += text.len();
                    if literals > MAX_SOURCE_BYTES {
                        return Err("Formula text is too long".into());
                    }
                    &[]
                }
                Node::Number(_) | Node::Bool(_) | Node::Blank | Node::Reference(_) => &[],
                Node::Unary { argument, .. } => std::slice::from_ref(argument),
                Node::Binary { left, right, .. } => {
                    pair = [*left, *right];
                    &pair
                }
                Node::Call { function, args } => {
                    function.check_arity(args.len())?;
                    args
                }
            };
            let mut depth = 1_usize;
            for &child in children {
                if child >= index || used[child] {
                    return Err("Invalid formula tree".into());
                }
                used[child] = true;
                depth = depth.max(depths[child] + 1);
            }
            if depth > MAX_DEPTH {
                return Err(format!("Formula exceeds {MAX_DEPTH} nesting levels"));
            }
            depths[index] = depth;
        }
        if used[..count - 1].contains(&false) {
            return Err("Invalid formula tree".into());
        }
        Ok(())
    }

    fn write_source(
        &self,
        index: usize,
        min_precedence: u8,
        name: &impl Fn(Id) -> Option<String>,
        result: &mut String,
    ) {
        let node = &self.nodes[index];
        let precedence = match node {
            Node::Unary {
                op: Unary::Negate | Unary::Not,
                ..
            } => 6,
            Node::Binary { op, .. } => op.infix().map_or(7, |(_, p)| p),
            _ => 7,
        };
        let parenthesize = precedence < min_precedence;
        if parenthesize {
            result.push('(');
        }
        match *node {
            Node::Text(ref s) => result.push_str(&serde_json::to_string(s).unwrap()),
            Node::Bool(value) => result.push_str(if value { "true" } else { "false" }),
            Node::Blank => result.push_str("blank"),
            Node::Call { function, ref args } => {
                result.push_str(function.signature().1);
                result.push('(');
                for (i, &arg) in args.iter().enumerate() {
                    if i != 0 {
                        result.push_str(", ");
                    }
                    self.write_source(arg, 0, name, result);
                }
                result.push(')');
            }
            Node::Number(value) => {
                // Debug formatting retains enough digits to round-trip and uses scientific notation.
                let _ = write!(result, "{value:?}");
            }
            Node::Reference(id) => {
                let property = name(id).unwrap_or_else(|| format!("#{id}"));
                result.push('[');
                for ch in property.chars() {
                    if matches!(ch, ']' | '\\') {
                        result.push('\\');
                    }
                    result.push(ch);
                }
                result.push(']');
            }
            Node::Unary {
                op: op @ (Unary::Negate | Unary::Not),
                argument,
            } => {
                result.push_str(op.name());
                self.write_source(argument, precedence, name, result);
            }
            Node::Unary { op, argument } => {
                result.push_str(op.name());
                result.push('(');
                self.write_source(argument, 0, name, result);
                result.push(')');
            }
            Node::Binary { op, left, right } => {
                if let Some((_, precedence)) = op.infix() {
                    self.write_source(left, precedence, name, result);
                    result.push(' ');
                    result.push_str(op.name());
                    result.push(' ');
                    self.write_source(right, precedence + 1, name, result);
                } else {
                    result.push_str(op.name());
                    result.push('(');
                    self.write_source(left, 0, name, result);
                    result.push_str(", ");
                    self.write_source(right, 0, name, result);
                    result.push(')');
                }
            }
        }
        if parenthesize {
            result.push(')');
        }
    }
}

struct Parser<'a, Resolve> {
    source: &'a str,
    position: usize,
    nodes: Vec<Node>,
    resolve: Resolve,
}

impl<Resolve: FnMut(&str) -> Result<Id, String>> Parser<'_, Resolve> {
    fn expression(&mut self, min_precedence: u8, depth: usize) -> Result<usize, Diagnostic> {
        let mut left = self.primary(depth)?;
        loop {
            self.skip_space();
            let tail = &self.source[self.position..];
            let Some(&(token, op, precedence)) = Binary::INFIX
                .iter()
                .find(|(token, _, _)| tail.starts_with(*token))
            else {
                break;
            };
            if precedence < min_precedence {
                break;
            }
            self.position += token.len();
            let right = self.expression(precedence + 1, depth + 1)?;
            left = self.push(Node::Binary { op, left, right })?;
        }
        Ok(left)
    }

    fn primary(&mut self, depth: usize) -> Result<usize, Diagnostic> {
        self.skip_space();
        if depth > MAX_DEPTH {
            return Err(self.error(format!("Formula exceeds {MAX_DEPTH} nesting levels")));
        }
        match self.peek() {
            Some(ch @ ('-' | '!')) => {
                self.advance();
                let argument = self.primary(depth + 1)?;
                self.push(Node::Unary {
                    op: if ch == '-' { Unary::Negate } else { Unary::Not },
                    argument,
                })
            }
            Some('(') => {
                self.advance();
                let expression = self.expression(0, depth + 1)?;
                self.expect(')')?;
                Ok(expression)
            }
            Some('[') => self.reference(),
            Some('"') => self.string(),
            Some(ch) if ch.is_ascii_digit() || ch == '.' => self.number(),
            Some(ch) if ch.is_ascii_alphabetic() => self.function(depth),
            _ => Err(self.error("Expected a value, property, function, or parenthesis")),
        }
    }

    fn string(&mut self) -> Result<usize, Diagnostic> {
        let start = self.position;
        self.advance();
        loop {
            match self.advance() {
                Some('"') => break,
                Some('\\') => {
                    self.advance();
                }
                Some(_) => {}
                None => return Err(self.error("Expected a closing double quote")),
            }
        }
        let text = serde_json::from_str(&self.source[start..self.position])
            .map_err(|_| source_error(self.source, start, "Invalid quoted string"))?;
        self.push(Node::Text(text))
    }

    fn reference(&mut self) -> Result<usize, Diagnostic> {
        let start = self.position;
        self.advance();
        let mut name = String::new();
        loop {
            match self.advance() {
                Some(']') => break,
                Some('\\') => match self.peek() {
                    Some(escaped @ (']' | '\\')) => {
                        self.advance();
                        name.push(escaped);
                    }
                    _ => return Err(self.error("Use backslash to escape ] or another backslash")),
                },
                Some(ch) => name.push(ch),
                None => return Err(self.error("Expected ']' to end the property reference")),
            }
        }
        let id =
            (self.resolve)(&name).map_err(|message| source_error(self.source, start, message))?;
        self.push(Node::Reference(id))
    }

    fn number(&mut self) -> Result<usize, Diagnostic> {
        let start = self.position;
        self.eat_while(|ch| ch.is_ascii_digit());
        if self.peek() == Some('.') {
            self.advance();
            self.eat_while(|ch| ch.is_ascii_digit());
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.advance();
            if matches!(self.peek(), Some('+' | '-')) {
                self.advance();
            }
            let exponent = self.position;
            self.eat_while(|ch| ch.is_ascii_digit());
            if self.position == exponent {
                return Err(self.error("Expected digits in the exponent"));
            }
        }
        let value = self.source[start..self.position]
            .parse::<f64>()
            .map_err(|_| source_error(self.source, start, "Invalid number"))?;
        if !value.is_finite() {
            return Err(source_error(self.source, start, "Number must be finite"));
        }
        self.push(Node::Number(value))
    }

    fn function(&mut self, depth: usize) -> Result<usize, Diagnostic> {
        let start = self.position;
        self.eat_while(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        let source = self.source;
        let name = &source[start..self.position];
        let lower = name.to_ascii_lowercase();
        let binary = match lower.as_str() {
            "true" | "false" => return self.push(Node::Bool(lower == "true")),
            "blank" => return self.push(Node::Blank),
            "abs" | "round" | "not" => None,
            "min" => Some(Binary::Min),
            "max" => Some(Binary::Max),
            "coalesce" => Some(Binary::Coalesce),
            "and" => Some(Binary::And),
            "or" => Some(Binary::Or),
            _ => {
                let Some(&(function, _, _, _)) = Function::ALL
                    .iter()
                    .find(|(_, keyword, ..)| name.eq_ignore_ascii_case(keyword))
                else {
                    return Err(source_error(
                        source,
                        start,
                        format!("Unknown function {name:?}"),
                    ));
                };
                self.expect('(')?;
                self.skip_space();
                let mut args = Vec::new();
                if self.peek() != Some(')') {
                    loop {
                        args.push(self.expression(0, depth + 1)?);
                        self.skip_space();
                        if self.peek() != Some(',') {
                            break;
                        }
                        self.advance();
                    }
                }
                self.expect(')')?;
                function
                    .check_arity(args.len())
                    .map_err(|message| source_error(source, start, message))?;
                return self.push(Node::Call { function, args });
            }
        };
        self.expect('(')?;
        let left = self.expression(0, depth + 1)?;
        let node = if let Some(op) = binary {
            self.expect(',')?;
            let right = self.expression(0, depth + 1)?;
            Node::Binary { op, left, right }
        } else {
            let op = match lower.as_str() {
                "abs" => Unary::Abs,
                "not" => Unary::Not,
                _ => Unary::Round,
            };
            Node::Unary { op, argument: left }
        };
        self.expect(')')?;
        self.push(node)
    }

    fn push(&mut self, node: Node) -> Result<usize, Diagnostic> {
        let index = self.nodes.len();
        if index == MAX_NODES {
            return Err(self.error(format!("Formula exceeds {MAX_NODES} expression nodes")));
        }
        self.nodes.push(node);
        Ok(index)
    }

    fn expect(&mut self, expected: char) -> Result<(), Diagnostic> {
        self.skip_space();
        if self.peek() != Some(expected) {
            return Err(self.error(format!("Expected {expected:?}")));
        }
        self.advance();
        Ok(())
    }

    fn skip_space(&mut self) {
        self.eat_while(char::is_whitespace);
    }

    fn eat_while(&mut self, matches: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&matches) {
            self.advance();
        }
    }

    fn peek(&self) -> Option<char> {
        self.source[self.position..].chars().next()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.position += ch.len_utf8();
        Some(ch)
    }

    fn error(&self, message: impl std::fmt::Display) -> Diagnostic {
        source_error(self.source, self.position, message)
    }
}

#[derive(Debug)]
pub struct Diagnostic {
    pub message: String,
    /// Zero-based character position for the editor, including Unicode scalars.
    pub offset: Option<usize>,
}

fn source_error(source: &str, position: usize, message: impl std::fmt::Display) -> Diagnostic {
    Diagnostic {
        message: message.to_string(),
        offset: Some(source[..position].chars().count()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(source: &str) -> Result<Formula, String> {
        Formula::parse(source, |name| Err(format!("Unexpected reference {name:?}")))
    }

    fn typed(source: &str) -> Result<Option<Value>, String> {
        let formula = constant(source)?;
        assert_eq!(constant(&formula.to_source(|_| None))?, formula);
        formula.evaluate_typed("Tea", |_| unreachable!())
    }

    #[test]
    fn lazy_branches_comparison_and_unicode_text() {
        for (source, expected) in [
            (
                r#"if(true || 1 / 0 > 1, upper(title()), "other")"#,
                Value::Text("TEA".into()),
            ),
            (
                r#"if(false && (2 % 0 == 3), 1 / 0, 1 + 2 * 3)"#,
                Value::Number(7.0),
            ),
            (
                r#"2 + 2 >= 4 && !false || true == false"#,
                Value::Checkbox(true),
            ),
            (
                r#"blank == blank && 0 != blank && !empty(false)"#,
                Value::Checkbox(true),
            ),
            (r#"length("á👋🏽")"#, Value::Number(2.0)),
            (r#"substring("👋🏽abc", 0, 2)"#, Value::Text("👋🏽a".into())),
            (
                r#"concat(trim(" Milk "), " + ", replace(title(), "a", "a!"))"#,
                Value::Text("Milk + Tea!".into()),
            ),
            (
                r#"contains(lower(title()), "te") && endsWith(title(), "a")"#,
                Value::Checkbox(true),
            ),
            (
                r#"text(number("2.5") * 2) + " g""#,
                Value::Text("5 g".into()),
            ),
            (r#"concat("\\", "\"", "\n")"#, Value::Text("\\\"\n".into())),
        ] {
            assert_eq!(typed(source), Ok(Some(expected)), "{source}");
        }
        assert_eq!(typed("if(empty(blank), blank, 1 / 0)"), Ok(None));
        assert!(typed(r#""abc" * 4"#).is_err());
        assert!(typed("if(true, 0)").is_err());
        assert!(typed(r#"number("NaN")"#).is_err());
        assert!(typed("if(1, true, false)").is_err());
    }

    #[test]
    fn date_arithmetic_clamps_month_ends_and_handles_invalid_values() {
        assert_eq!(
            typed(r#"formatDate(dateAdd(date("2024-01-31"), 1, "month"), "%Y-%m-%d")"#),
            Ok(Some(Value::Text("2024-02-29".into())))
        );
        assert_eq!(
            typed(r#"dateBetween("2024-02-29", "2024-01-31", "months")"#),
            Ok(Some(Value::Number(1.0)))
        );
        assert_eq!(
            typed(r#"dateBetween("2024-01-01", "2024-01-08", "week")"#),
            Ok(Some(Value::Number(-1.0)))
        );
        assert_eq!(
            typed(r#"dateSubtract(date("2024-03-01"), 1) == "2024-02-29""#),
            Ok(Some(Value::Checkbox(true)))
        );
        assert_eq!(
            typed(r#"weekday("2024-01-01") + day("2024-01-09")"#),
            Ok(Some(Value::Number(10.0)))
        );
        for bad in [
            r#"date("2024-02-30")"#,
            r#"dateAdd(today(), 2147483647, "years")"#,
            r#"formatDate(today(), "%Q")"#,
            r#"dateAdd(today(), 0.5)"#,
            r#"dateBetween(today(), today(), "cats")"#,
        ] {
            assert!(typed(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn evaluates_precedence_unary_minus_and_functions() {
        for (source, expected) in [
            ("10 - 2 * 3 - 1", 3.0),
            ("16 / 4 / 2", 2.0),
            ("-(2 + 3) * -4", 20.0),
            ("max(abs(-2), min(round(3.6), 6))", 4.0),
            (".25 + 250E-3", 0.5),
        ] {
            let formula = constant(source).unwrap();
            assert_eq!(
                formula.evaluate(|_| unreachable!()).unwrap(),
                Some(expected)
            );
            assert_eq!(constant(&formula.to_source(|_| None)).unwrap(), formula);
        }
    }

    #[test]
    fn references_round_trip_by_id_through_renames_and_json() {
        let price = Id::from_u128(1);
        let discount = Id::from_u128(2);
        let formula =
            Formula::parse(
                r"[ Prix \] \\ ] - ([Discount] - [ Prix \] \\ ])",
                |name| match name {
                    " Prix ] \\ " => Ok(price),
                    "Discount" => Ok(discount),
                    name => Err(format!("Unknown property {name:?}")),
                },
            )
            .unwrap();
        assert_eq!(formula.references(), vec![price, discount]);
        let stored = serde_json::to_string(&formula).unwrap();
        let reopened: Formula = serde_json::from_str(&stored).unwrap();
        assert_eq!(reopened, formula);
        let source = reopened.to_source(|id| (id == price).then(|| "New price".into()));
        assert_eq!(
            source,
            format!("[New price] - ([#{discount}] - [New price])")
        );
        let parsed = Formula::parse(&source, |name| {
            if name == "New price" {
                return Ok(price);
            }
            name.strip_prefix('#')
                .and_then(|id| Id::parse_str(id).ok())
                .ok_or_else(|| format!("Unknown property {name:?}"))
        })
        .unwrap();
        assert_eq!(reopened, parsed);
        assert_eq!(
            parsed
                .evaluate(|id| Ok(Some(if id == price { 10.0 } else { 4.0 })))
                .unwrap(),
            Some(16.0)
        );
    }

    #[test]
    fn propagates_blanks_and_errors_with_lazy_coalesce() {
        let missing = Id::from_u128(1);
        let invalid = Id::from_u128(2);
        let resolve = |name: &str| match name {
            "Missing" => Ok(missing),
            "Invalid" => Ok(invalid),
            _ => Err("Unknown property".into()),
        };
        let lookup = |id| {
            if id == invalid {
                Err("Dependency error".into())
            } else {
                Ok(None)
            }
        };
        assert_eq!(
            Formula::parse("abs([Missing]) + 1", resolve)
                .unwrap()
                .evaluate(lookup),
            Ok(None)
        );
        assert_eq!(
            Formula::parse("max([Missing], [Invalid])", resolve)
                .unwrap()
                .evaluate(lookup),
            Err("Dependency error".into())
        );
        assert_eq!(
            Formula::parse("coalesce([Missing], 3)", resolve)
                .unwrap()
                .evaluate(lookup),
            Ok(Some(3.0))
        );
        assert_eq!(
            Formula::parse("coalesce(4, [Invalid])", resolve)
                .unwrap()
                .evaluate(lookup),
            Ok(Some(4.0))
        );
        assert_eq!(
            Formula::parse("coalesce([Invalid], 5)", resolve)
                .unwrap()
                .evaluate(lookup),
            Err("Dependency error".into())
        );
    }

    #[test]
    fn reports_syntax_positions_and_non_finite_results() {
        let error = Formula::parse("[é] + )", |_| Ok(Id::nil())).unwrap_err();
        assert!(error.contains("character 7"));
        assert!(
            constant("round(1, 2)")
                .unwrap_err()
                .contains("Expected ')'")
        );
        assert!(constant("min(1)").unwrap_err().contains("Expected ','"));
        assert!(constant("1e+").unwrap_err().contains("exponent"));
        assert!(constant("1e400").unwrap_err().contains("finite"));
        assert_eq!(
            constant("3 / -0").unwrap().evaluate(|_| unreachable!()),
            Err("Division by zero".into())
        );
        assert!(
            constant("1e200 * 1e200")
                .unwrap()
                .evaluate(|_| unreachable!())
                .unwrap_err()
                .contains("non-finite")
        );
    }

    #[test]
    fn bounds_source_and_rejects_invalid_serialized_trees() {
        assert!(
            constant(&" ".repeat(MAX_SOURCE_BYTES + 1))
                .unwrap_err()
                .contains("bytes")
        );
        let deep = format!("{}1{}", "(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH));
        assert!(constant(&deep).unwrap_err().contains("nesting"));
        let many = vec!["1"; MAX_NODES + 1].join(" + ");
        assert!(constant(&many).unwrap_err().contains("nodes"));

        let reused_child = Formula {
            nodes: vec![
                Node::Number(1.0),
                Node::Binary {
                    op: Binary::Add,
                    left: 0,
                    right: 0,
                },
            ],
        };
        let reopened: Formula =
            serde_json::from_str(&serde_json::to_string(&reused_child).unwrap()).unwrap();
        assert!(reopened.evaluate(|_| unreachable!()).is_err());
        assert_eq!(reopened.to_source(|_| None), "<invalid formula>");
    }
}
