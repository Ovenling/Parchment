use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub text: String,
    pub bold: bool,
    pub align: Align,
    pub tint: Option<[u8; 3]>,
    pub color: Option<[u8; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub row: usize,
    pub column: usize,
    pub rows: usize,
    pub columns: usize,
}

impl Span {
    pub fn contains(self, row: usize, column: usize) -> bool {
        (self.row..self.row + self.rows).contains(&row)
            && (self.column..self.column + self.columns).contains(&column)
    }

    pub fn intersects(self, other: Span) -> bool {
        self.row < other.row + other.rows
            && other.row < self.row + self.rows
            && self.column < other.column + other.columns
            && other.column < self.column + self.columns
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub widths: Vec<Option<u16>>,
    pub rows: Vec<Vec<Cell>>,
    pub merged: Vec<Span>,
}

impl Default for State {
    fn default() -> Self {
        let mut rows = vec![vec![Cell::default(); 3]; 3];
        for cell in &mut rows[0] {
            cell.bold = true;
            cell.tint = Some([42, 46, 54]);
        }
        Self {
            widths: vec![None; 3],
            rows,
            merged: Vec::new(),
        }
    }
}

impl State {
    /// External tables can have short rows. The editor needs a nonempty
    /// rectangle, including when the document only supplied a header.
    pub fn replace_text_rows(&mut self, mut rows: Vec<Vec<String>>) {
        if rows.is_empty() {
            rows.push(Vec::new());
        }
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
        let rows = rows
            .into_iter()
            .enumerate()
            .map(|(i, mut row)| {
                row.resize(columns, String::new());
                row.into_iter()
                    .map(|text| Cell {
                        text,
                        bold: i == 0,
                        tint: (i == 0).then_some([42, 46, 54]),
                        ..Cell::default()
                    })
                    .collect()
            })
            .collect();
        *self = Self {
            widths: vec![None; columns],
            rows,
            merged: Vec::new(),
        };
    }

    pub fn text_rows(&self) -> impl Iterator<Item = Vec<&str>> {
        self.rows
            .iter()
            .map(|row| row.iter().map(|c| c.text.as_str()).collect())
    }

    pub fn search_text(&self) -> String {
        self.rows
            .iter()
            .flatten()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn span(&self, row: usize, column: usize) -> Span {
        self.merged
            .iter()
            .find(|s| s.contains(row, column))
            .copied()
            .unwrap_or(Span {
                row,
                column,
                rows: 1,
                columns: 1,
            })
    }

    pub fn expand(&self, current: Span, right: bool) -> Option<Span> {
        let mut next = current;
        if right {
            next.columns += 1;
        } else {
            next.rows += 1;
        }
        if next.row + next.rows > self.rows.len()
            || next.column + next.columns > self.widths.len()
            || self
                .merged
                .iter()
                .any(|&s| s != current && s.intersects(next))
        {
            return None;
        }
        Some(next)
    }

    pub fn replace_span(&mut self, span: Span, new: Option<Span>) {
        self.merged.retain(|s| *s != span);
        if let Some(next) = new {
            self.merged.push(next);
        }
    }

    pub fn remove(&mut self, index: usize, column: bool) {
        if column {
            self.widths.remove(index);
            for row in &mut self.rows {
                row.remove(index);
            }
        } else {
            self.rows.remove(index);
        }
        self.merged.retain_mut(|s| {
            let (start, extent) = if column {
                (&mut s.column, s.columns)
            } else {
                (&mut s.row, s.rows)
            };
            if index < *start {
                *start -= 1;
                true
            } else {
                index >= *start + extent
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangular_merge_keeps_hidden_content_and_structural_edits_unmerge() {
        let mut t = State::default();
        t.rows[2][2].text = "Kept".into();
        let old = t.span(1, 1);
        let wide = t.expand(old, true).unwrap();
        t.replace_span(old, Some(wide));
        let square = t.expand(wide, false).unwrap();
        t.replace_span(wide, Some(square));
        assert_eq!(t.span(2, 2), square);
        assert_eq!(t.expand(t.span(1, 0), true), None);
        t.remove(0, true);
        assert_eq!(t.span(2, 1).column, 0);
        t.remove(1, false);
        assert!(t.merged.is_empty());
        assert_eq!(t.rows[1][1].text, "Kept");
    }
}
