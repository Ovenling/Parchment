//! Evaluate formulas with an explicit work stack. A reference may itself
//! invoke a chain of formulas or rollups, independent of expression depth.
use super::*;
use chrono::{Datelike, Days, Local, Months, NaiveDate};
use std::{cmp::Ordering, collections::BTreeMap};
use unicode_segmentation::UnicodeSegmentation;

const MAX_TEXT: usize = 65_536;
type Cell = Option<Value>;

enum Step {
    Visit(usize),
    Unary(Unary),
    Choose { yes: usize, no: usize },
    AfterLeft { op: Binary, right: usize },
    Binary(Binary),
    Call(Function, usize),
}

impl PropertyKind {
    /// Selects, links and files enter expressions as their display text.
    pub fn as_formula_kind(self) -> Self {
        match self {
            Self::Date | Self::Created | Self::Edited => Self::Date,
            Self::Checkbox => Self::Checkbox,
            Self::Formula | Self::Rollup | Self::Number | Self::AutoId => Self::Number,
            _ => Self::Text,
        }
    }
}

impl Property {
    /// Non-computed properties retain their own editor and filter kinds.
    pub fn result_kind(&self, fields: &[Property]) -> PropertyKind {
        match self.kind {
            PropertyKind::Formula => self.formula_kind(fields),
            PropertyKind::Rollup => PropertyKind::Number,
            kind => kind,
        }
    }

    pub fn formula_kind(&self, fields: &[Property]) -> PropertyKind {
        self.formula
            .as_ref()
            .map_or_else(|| self.kind.as_formula_kind(), |f| f.result_kind(fields))
    }
}

impl Formula {
    /// Infer a single, stable column type without running branches or reading
    /// row values. Missing inputs are neutral. Mixed branches become text so
    /// records can still share a sort order and filter controls.
    pub fn result_kind(&self, fields: &[Property]) -> PropertyKind {
        self.infer(fields, &mut BTreeMap::new(), 0)
            .unwrap_or(PropertyKind::Number)
    }

    fn infer(
        &self,
        fields: &[Property],
        cache: &mut BTreeMap<Id, Option<PropertyKind>>,
        depth: usize,
    ) -> Option<PropertyKind> {
        use PropertyKind as K;
        if depth >= MAX_DEPTH || self.validate().is_err() {
            return None;
        }
        let merge = |a: Option<K>, b: Option<K>| match (a, b) {
            (Some(x), Some(y)) if x != y => Some(K::Text),
            _ => a.or(b),
        };
        let mut kinds = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let kind = match *node {
                Node::Reference(id) => {
                    if let Some(&kind) = cache.get(&id) {
                        kind
                    } else {
                        // A cyclic reference need not be evaluated at runtime
                        // (e.g. an unused branch of if). Treat it as unknown.
                        cache.insert(id, None);
                        let kind = fields.iter().find(|p| p.id == id).and_then(|p| {
                            if let Some(inner) = &p.formula {
                                inner.infer(fields, cache, depth + 1)
                            } else {
                                Some(p.kind.as_formula_kind())
                            }
                        });
                        cache.insert(id, kind);
                        kind
                    }
                }
                Node::Blank => None,
                Node::Text(_) => Some(K::Text),
                Node::Bool(_) | Node::Unary { op: Unary::Not, .. } => Some(K::Checkbox),
                Node::Binary {
                    op: Binary::Coalesce,
                    left,
                    right,
                } => merge(kinds[left], kinds[right]),
                Node::Binary {
                    op: Binary::Add,
                    left,
                    ..
                } => kinds[left],
                Node::Binary {
                    op:
                        Binary::And
                        | Binary::Or
                        | Binary::Equal
                        | Binary::NotEqual
                        | Binary::Less
                        | Binary::Greater
                        | Binary::LessEqual
                        | Binary::GreaterEqual,
                    ..
                } => Some(K::Checkbox),
                Node::Call { function, ref args } => match function {
                    Function::If => merge(kinds[args[1]], kinds[args[2]]),
                    Function::Empty
                    | Function::Contains
                    | Function::StartsWith
                    | Function::EndsWith => Some(K::Checkbox),
                    Function::Today
                    | Function::Date
                    | Function::DateAdd
                    | Function::DateSubtract => Some(K::Date),
                    Function::Length
                    | Function::Year
                    | Function::Month
                    | Function::Day
                    | Function::Weekday
                    | Function::DateBetween
                    | Function::Number => Some(K::Number),
                    _ => Some(K::Text),
                },
                _ => Some(K::Number),
            };
            kinds.push(kind);
        }
        kinds.pop().flatten()
    }

    pub fn evaluate_typed(
        &self,
        title: &str,
        mut lookup: impl FnMut(Id) -> Result<Cell, String>,
    ) -> Result<Cell, String> {
        self.validate()?;
        let mut pending = vec![Step::Visit(self.nodes.len() - 1)];
        let mut values = Vec::new();
        while let Some(step) = pending.pop() {
            if let Step::Visit(index) = step
                && let Node::Reference(id) = self.nodes[index]
            {
                values.push(lookup(id)?);
            } else {
                self.step(title, step, &mut pending, &mut values)?;
            }
            match values.last() {
                Some(Some(Value::Number(n))) if !n.is_finite() => {
                    return Err("Formula produced a non-finite number".into());
                }
                Some(Some(Value::Text(s))) if s.len() > MAX_TEXT => {
                    return Err("Formula result exceeds 64 KiB".into());
                }
                _ => {}
            }
        }
        Ok(values.pop().unwrap())
    }

    fn step(
        &self,
        title: &str,
        step: Step,
        pending: &mut Vec<Step>,
        values: &mut Vec<Cell>,
    ) -> Result<(), String> {
        match step {
            Step::Visit(index) => match self.nodes[index] {
                Node::Number(n) => values.push(Some(Value::Number(n))),
                Node::Text(ref s) => values.push(Some(Value::Text(s.clone()))),
                Node::Bool(b) => values.push(Some(Value::Checkbox(b))),
                Node::Blank => values.push(None),
                Node::Reference(_) => unreachable!(),
                Node::Unary { op, argument } => {
                    pending.push(Step::Unary(op));
                    pending.push(Step::Visit(argument));
                }
                Node::Binary { op, left, right } => {
                    pending.push(Step::AfterLeft { op, right });
                    pending.push(Step::Visit(left));
                }
                Node::Call {
                    function: Function::If,
                    ref args,
                } => {
                    pending.push(Step::Choose {
                        yes: args[1],
                        no: args[2],
                    });
                    pending.push(Step::Visit(args[0]));
                }
                Node::Call { function, ref args } => {
                    pending.push(Step::Call(function, args.len()));
                    pending.extend(args.iter().rev().copied().map(Step::Visit));
                }
            },
            Step::Choose { yes, no } => {
                let test = values.pop().unwrap();
                pending.push(Step::Visit(if boolean(&test)? { yes } else { no }));
            }
            Step::AfterLeft { op, right } => {
                let left = values.last().unwrap();
                match op {
                    Binary::Coalesce if left.is_some() => return Ok(()),
                    Binary::Coalesce => {
                        values.pop();
                    }
                    Binary::And | Binary::Or if boolean(left)? == (op == Binary::Or) => {
                        *values.last_mut().unwrap() = Some(Value::Checkbox(op == Binary::Or));
                        return Ok(());
                    }
                    _ => pending.push(Step::Binary(op)),
                }
                pending.push(Step::Visit(right));
            }
            Step::Unary(op) => {
                let arg = values.pop().unwrap();
                let result = match op {
                    Unary::Not => Some(Value::Checkbox(!boolean(&arg)?)),
                    _ => arg
                        .as_ref()
                        .map(|value| {
                            number(value).map(|n| {
                                Value::Number(match op {
                                    Unary::Negate => -n,
                                    Unary::Abs => n.abs(),
                                    Unary::Round => n.round(),
                                    Unary::Not => unreachable!(),
                                })
                            })
                        })
                        .transpose()?,
                };
                values.push(result);
            }
            Step::Binary(op) => {
                let right = values.pop().unwrap();
                let left = values.pop().unwrap();
                values.push(binary(op, left, right)?);
            }
            Step::Call(function, count) => {
                let base = values.len() - count;
                let value = call(function, &values[base..], title)?;
                values.truncate(base);
                values.push(value);
            }
        }
        Ok(())
    }
}

fn number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(n) => Ok(*n),
        _ => Err("Expected a number. Use number() to convert text.".into()),
    }
}
fn boolean(value: &Cell) -> Result<bool, String> {
    match value {
        Some(Value::Checkbox(b)) => Ok(*b),
        None => Ok(false),
        _ => Err("Expected a checkbox or comparison".into()),
    }
}
fn string(value: &Value) -> Result<&str, String> {
    match value {
        Value::Text(text) => Ok(text),
        _ => Err("Expected text. Use text() to format a value.".into()),
    }
}
fn date(value: &Value) -> Result<NaiveDate, String> {
    if let Value::Text(text) = value {
        NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
            .map_err(|_| "Expected a YYYY-MM-DD date".into())
    } else {
        value.date().ok_or_else(|| "Expected a date".into())
    }
}

fn compare(left: &Value, right: &Value) -> Result<Ordering, String> {
    if left.date().is_some() || right.date().is_some() {
        return Ok(date(left)?.cmp(&date(right)?));
    }
    left.compare(right, &[])
        .ok_or_else(|| "Comparison requires two values of the same type".into())
}

fn binary(op: Binary, left: Cell, right: Cell) -> Result<Cell, String> {
    use Binary::*;
    if matches!(op, And | Or) {
        // Only reached when the left side didn't already determine the result.
        return Ok(Some(Value::Checkbox(boolean(&right)?)));
    }
    if matches!(op, Equal | NotEqual) && (left.is_none() || right.is_none()) {
        return Ok(Some(Value::Checkbox(
            (left.is_none() == right.is_none()) == (op == Equal),
        )));
    }
    let Some((left, right)) = left.zip(right) else {
        return Ok(None);
    };
    let result = match op {
        Equal | NotEqual | Less | LessEqual | Greater | GreaterEqual => {
            let order = compare(&left, &right)?;
            Value::Checkbox(match op {
                Equal => order.is_eq(),
                NotEqual => order.is_ne(),
                Less => order.is_lt(),
                LessEqual => order.is_le(),
                Greater => order.is_gt(),
                GreaterEqual => order.is_ge(),
                _ => unreachable!(),
            })
        }
        Add if matches!(left, Value::Text(_)) => {
            Value::Text(format!("{}{}", string(&left)?, string(&right)?))
        }
        _ => {
            let (a, b) = (number(&left)?, number(&right)?);
            Value::Number(match op {
                Add => a + b,
                Subtract => a - b,
                Multiply => a * b,
                Divide | Modulo if b == 0.0 => return Err("Division by zero".into()),
                Divide => a / b,
                Modulo => a % b,
                Min => a.min(b),
                Max => a.max(b),
                _ => unreachable!(),
            })
        }
    };
    Ok(Some(result))
}

fn integer(v: &Value) -> Result<i32, String> {
    let n = number(v)?;
    if n.fract() != 0.0 || n < i32::MIN as f64 || n > i32::MAX as f64 {
        return Err("Expected a whole number in range".into());
    }
    Ok(n as i32)
}

fn shifted(start: NaiveDate, amount: i32, unit: &str) -> Result<NaiveDate, String> {
    let n = u64::from(amount.unsigned_abs());
    let date = match unit {
        "day" | "week" => {
            let days = Days::new(if unit == "week" { n * 7 } else { n });
            if amount < 0 {
                start.checked_sub_days(days)
            } else {
                start.checked_add_days(days)
            }
        }
        "month" | "year" => {
            let months = Months::new(
                u32::try_from(if unit == "year" { n * 12 } else { n })
                    .map_err(|_| "Date out of range")?,
            );
            if amount < 0 {
                start.checked_sub_months(months)
            } else {
                start.checked_add_months(months)
            }
        }
        _ => return Err("Choose days, weeks, months or years".into()),
    };
    date.ok_or_else(|| "Date out of range".into())
}

fn between(a: NaiveDate, b: NaiveDate, unit: &str) -> Result<i64, String> {
    match unit {
        "day" => Ok((a - b).num_days()),
        "week" => Ok((a - b).num_weeks()),
        "month" | "year" => {
            let (start, end) = (a.min(b), a.max(b));
            let mut n =
                (end.year() - start.year()) * 12 + end.month() as i32 - start.month() as i32;
            if shifted(start, n, "month")? > end {
                n -= 1;
            }
            if unit == "year" {
                n /= 12;
            }
            Ok(i64::from(if a < b { -n } else { n }))
        }
        _ => Err("Choose days, weeks, months or years".into()),
    }
}

fn call(function: Function, args: &[Cell], title: &str) -> Result<Cell, String> {
    use Function::*;
    // Most functions propagate blanks. empty() and formatting are explicit
    // ways to deal with missing inputs, including an empty string.
    match function {
        Empty => {
            return Ok(Some(Value::Checkbox(
                args[0].as_ref().is_none_or(|v| !v.is_filled()),
            )));
        }
        Text | Concat => {
            let mut output = String::new();
            for value in args.iter().flatten() {
                output.push_str(&value.display(&[]));
                if output.len() > MAX_TEXT {
                    return Err("Formula result exceeds 64 KiB".into());
                }
            }
            return Ok(Some(Value::Text(output)));
        }
        _ if args.iter().any(Option::is_none) => return Ok(None),
        _ => {}
    }
    // Node validation checks function arity, including for deserialized trees.
    let arg = |i: usize| args[i].as_ref().unwrap();
    let text = |i| string(arg(i));
    let result = match function {
        If | Empty | Text | Concat => unreachable!(),
        Title => Value::Text(title.to_owned()),
        Number => match arg(0) {
            Value::Number(n) => Value::Number(*n),
            Value::Checkbox(b) => Value::Number(if *b { 1.0 } else { 0.0 }),
            v => Value::Number(
                string(v)?
                    .trim()
                    .parse()
                    .map_err(|_| "Cannot convert text to a number")?,
            ),
        },
        Upper => Value::Text(text(0)?.to_uppercase()),
        Lower => Value::Text(text(0)?.to_lowercase()),
        Trim => Value::Text(text(0)?.trim().to_owned()),
        Length => Value::Number(text(0)?.graphemes(true).count() as f64),
        Contains => Value::Checkbox(text(0)?.contains(text(1)?)),
        StartsWith => Value::Checkbox(text(0)?.starts_with(text(1)?)),
        EndsWith => Value::Checkbox(text(0)?.ends_with(text(1)?)),
        Substring => {
            let index = |i| {
                usize::try_from(integer(arg(i))?)
                    .map_err(|_| "Expected a nonnegative text index".to_owned())
            };
            let start = index(1)?;
            let end = if args.len() == 3 {
                index(2)?
            } else {
                usize::MAX
            };
            Value::Text(
                text(0)?
                    .graphemes(true)
                    .skip(start)
                    .take(end.saturating_sub(start))
                    .collect(),
            )
        }
        Replace => {
            let (s, pattern, replacement) = (text(0)?, text(1)?, text(2)?);
            if pattern.is_empty() {
                return Err("Enter text to replace".into());
            }
            let extra = replacement.len().saturating_sub(pattern.len());
            if extra > 0 && s.matches(pattern).count() > (MAX_TEXT - s.len()) / extra {
                return Err("Formula result exceeds 64 KiB".into());
            }
            Value::Text(s.replace(pattern, replacement))
        }
        Today => Value::Date(Local::now().date_naive()),
        Date => Value::Date(date(arg(0))?),
        Year => Value::Number(date(arg(0))?.year() as f64),
        Month => Value::Number(f64::from(date(arg(0))?.month())),
        Day => Value::Number(f64::from(date(arg(0))?.day())),
        Weekday => Value::Number(f64::from(date(arg(0))?.weekday().number_from_monday())),
        FormatDate => {
            let mut formatted = String::new();
            let pattern = text(1)?;
            if pattern.len() > 512 {
                return Err("Date format is too long".into());
            }
            write!(formatted, "{}", date(arg(0))?.format(pattern))
                .map_err(|_| "Invalid date format. Try %Y-%m-%d.")?;
            Value::Text(formatted)
        }
        DateAdd | DateSubtract | DateBetween => {
            let unit = if args.len() == 3 { text(2)? } else { "days" };
            let unit = unit.trim().to_ascii_lowercase();
            let unit = unit.strip_suffix('s').unwrap_or(&unit);
            let start = date(arg(0))?;
            if function == DateBetween {
                Value::Number(between(start, date(arg(1))?, unit)? as f64)
            } else {
                let amount = integer(arg(1))?;
                let amount = if function == DateSubtract {
                    amount.checked_neg().ok_or("Date out of range")?
                } else {
                    amount
                };
                Value::Date(shifted(start, amount, unit)?)
            }
        }
    };
    Ok(Some(result))
}
