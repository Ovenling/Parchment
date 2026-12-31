//! CSV carries a flat snapshot of records. An import creates independent
//! records, with no links back to a file or to any existing database.
use std::collections::BTreeSet;

use anyhow::{Context, Result, bail, ensure};
use csv::{ReaderBuilder, StringRecord, Terminator, WriterBuilder};

use crate::{
    database::{
        Collection, Field, Layout, Property, PropertyKind, Value, computed::ComputedValues,
    },
    model::{Id, Workspace},
};

const MAX_ROWS: usize = 100_000;
const MAX_COLUMNS: usize = 1_024;
const MAX_CELLS: usize = 1_000_000;

/// Excel can include an explicit separator line. Otherwise prefer a comma
/// outside quoted header cells, with semicolon and tab as local alternatives.
fn dialect(text: &str) -> (u8, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if let Some((line, rest)) = text.split_once('\n')
        && let [s, e, p, b'=', separator @ (b',' | b';' | b'\t')] =
            line.trim_end_matches('\r').as_bytes()
        && [*s, *e, *p].eq_ignore_ascii_case(b"sep")
    {
        return (*separator, rest);
    }
    let mut separator = b',';
    let mut quoted = false;
    for byte in text.trim_start_matches(['\r', '\n']).bytes() {
        match byte {
            b'"' => quoted = !quoted,
            b'\r' | b'\n' | b',' if !quoted => {
                if byte == b',' {
                    separator = byte;
                }
                break;
            }
            b';' | b'\t' if !quoted => separator = byte,
            _ => {}
        }
    }
    (separator, text)
}

/// The csv crate recovers from unterminated quotes by folding all remaining
/// lines into one cell. Refuse that lossy recovery and bound the size of a
/// single record before allowing the reader to allocate its field indexes.
fn check_quotes(text: &str, separator: u8) -> Result<()> {
    let mut start = true;
    let mut quoted = false;
    let mut columns = 1;
    let mut line = 1;
    let mut bytes = text.bytes().peekable();
    while let Some(byte) = bytes.next() {
        if quoted {
            if byte == b'"' && bytes.next_if_eq(&b'"').is_none() {
                quoted = false;
                ensure!(
                    bytes
                        .peek()
                        .is_none_or(|&b| b == separator || matches!(b, b'\r' | b'\n')),
                    "Unexpected text after the closing quote on line {line}."
                );
            }
        } else if byte == separator {
            columns += 1;
            ensure!(
                columns <= MAX_COLUMNS,
                "Import up to {MAX_COLUMNS} columns per CSV."
            );
            start = true;
        } else if matches!(byte, b'\r' | b'\n') {
            columns = 1;
            start = true;
        } else {
            if byte == b'"' {
                ensure!(
                    start,
                    "Unexpected quote on line {line}. Quote the entire cell and double literal quotes."
                );
                quoted = true;
            }
            start = false;
        }
        if byte == b'\n' {
            line += 1;
        }
    }
    ensure!(!quoted, "Missing closing quote at the end of the CSV.");
    Ok(())
}

// Only promote plain decimals that round-trip without rounding, stripped
// leading zeros, or discarded prefixes such as the '+' in a phone number.
fn number(raw: &str) -> Option<f64> {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if !digits.starts_with(|c: char| c.is_ascii_digit()) || digits.ends_with('.') {
        return None;
    }
    let n = raw.parse::<f64>().ok()?;
    let canonical = if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.')
    } else {
        raw
    };
    (n.is_finite() && n.to_string() == canonical).then_some(n)
}

fn classify(raw: &str) -> PropertyKind {
    if raw.eq_ignore_ascii_case("true") || raw.eq_ignore_ascii_case("false") {
        PropertyKind::Checkbox
    } else if number(raw).is_some() {
        PropertyKind::Number
    } else if raw.len() == 10
        && raw.as_bytes()[4] == b'-'
        && raw.as_bytes()[7] == b'-'
        && Value::parse(PropertyKind::Date, raw).is_some()
    {
        PropertyKind::Date
    } else if raw == raw.trim() && Value::parse(PropertyKind::Url, raw).is_some() {
        PropertyKind::Url
    } else {
        PropertyKind::Text
    }
}

fn infer(rows: &[StringRecord], index: usize) -> PropertyKind {
    let mut kinds = rows
        .iter()
        .map(|row| &row[index])
        .filter(|s| !s.is_empty())
        .map(classify);
    match kinds.next() {
        Some(kind) if kind != PropertyKind::Text && kinds.all(|k| k == kind) => kind,
        _ => PropertyKind::Text,
    }
}

pub(crate) fn import(text: &str, name: &str) -> Result<Workspace> {
    ensure!(
        text.len() <= 16 * 1024 * 1024,
        "Import a CSV of 16 MiB or less."
    );
    ensure!(!text.contains('\0'), "Use a UTF-8 CSV without binary data.");
    let (delimiter, text) = dialect(text);
    check_quotes(text, delimiter)?;
    let mut reader = ReaderBuilder::new()
        .delimiter(delimiter)
        .from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    ensure!(
        !headers.is_empty() && headers.iter().any(|s| !s.trim().is_empty()),
        "The CSV needs a header row with at least one column name."
    );
    let mut rows = Vec::new();
    for record in reader.records() {
        ensure!(
            rows.len() < MAX_ROWS && (rows.len() + 1) * headers.len() <= MAX_CELLS,
            "Import up to {MAX_ROWS} records and {MAX_CELLS} cells per CSV."
        );
        let row = match record {
            Ok(row) => row,
            Err(error) => bail!("Invalid CSV record {}. {error}", rows.len() + 1),
        };
        rows.push(row);
    }

    let title = headers
        .iter()
        .position(|h| {
            ["Name", "Title"]
                .iter()
                .any(|s| h.trim().eq_ignore_ascii_case(s))
        })
        .unwrap_or(0);
    let title_name = match headers[title].trim() {
        "" => "Name",
        s => s,
    };
    let mut names = BTreeSet::from([title_name.to_lowercase()]);
    let mut db = Collection::new(name);
    // The standard "Status" field and board are absent from the source.
    db.views.clear();
    db.properties.clear();
    let mut fields = Vec::new();
    for (i, header) in headers.iter().enumerate() {
        if i == title {
            continue;
        }
        let base = match header.trim() {
            "" => format!("Column {}", i + 1),
            s => s.to_owned(),
        };
        let mut column = base.clone();
        let mut n = 2;
        while !names.insert(column.to_lowercase()) {
            column = format!("{base} ({n})");
            n += 1;
        }
        let kind = infer(&rows, i);
        let property = db.add_property(column, kind);
        fields.push((i, property, kind));
    }
    db.add_view("Table", Layout::Table);
    let view = &mut db.views[0];
    view.set_title_label(title_name.to_owned());
    view.sorts.clear();
    let before = view.columns.get(title).copied().map(Field::Property);
    view.move_column(Field::Title, before);
    let mut workspace = Workspace::default();
    for (position, row) in rows.into_iter().enumerate() {
        let id = db.add_record(&mut workspace.pages, &row[title]);
        workspace.pages.get_mut(&id).unwrap().position = position as i64;
        let cells = db.records.get_mut(&id).unwrap();
        for &(i, property, kind) in &fields {
            let raw = &row[i];
            if raw.is_empty() {
                continue;
            }
            let value = if kind == PropertyKind::Checkbox {
                Value::Checkbox(raw.eq_ignore_ascii_case("true"))
            } else {
                Value::parse(kind, raw).with_context(|| {
                    format!(
                        "Invalid {} at record {}, column {}.",
                        kind.label(),
                        position + 1,
                        i + 1
                    )
                })?
            };
            cells.insert(property, value);
        }
    }
    workspace.collections.insert(db.id, db);
    workspace.validate()?;
    Ok(workspace)
}

/// Quoting alone does not prevent spreadsheet programs from evaluating
/// formula-like text. Leave genuine negative numeric cells numeric.
fn spreadsheet_text(mut value: String) -> String {
    let first = value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if value.starts_with(['\t', '\r', '\n'])
        || first.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
            && number(first).is_none()
    {
        value.insert(0, '\'');
    }
    value
}

fn cell(value: &Value, property: &Property, w: &Workspace, hidden: &BTreeSet<Id>) -> String {
    match value {
        Value::Number(n) => n.to_string(),
        Value::Checkbox(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Value::Relation(ids) => spreadsheet_text(
            ids.iter()
                .filter(|id| !hidden.contains(*id))
                .filter_map(|id| w.pages.get(id))
                .map(|page| page.display_title())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        _ => spreadsheet_text(value.display(&property.options)),
    }
}

pub(crate) fn export(w: &Workspace, db: Id, view: Option<Id>) -> Result<Vec<u8>> {
    let db = w
        .collections
        .get(&db)
        .context("The database was removed.")?;
    ensure!(
        !w.is_hidden(db.id),
        "Restore the database before exporting it."
    );
    let hidden = w.hidden_pages();
    let computed = ComputedValues::for_collection(w, db.id, &hidden);
    let (title, columns, rows) = if let Some(id) = view {
        let view = db
            .views
            .iter()
            .find(|v| v.id == id)
            .context("The selected view was removed.")?;
        let columns = view
            .table_fields()
            .into_iter()
            .filter_map(|field| match field {
                Field::Title => Some(None),
                Field::Property(id) => db.property(id).filter(|p| !p.archived).map(Some),
            })
            .collect::<Vec<_>>();
        (
            view.title_label(),
            columns,
            db.rows(&w.pages, view, &computed),
        )
    } else {
        let title = db
            .views
            .first()
            .context("The database has no views.")?
            .title_label();
        let columns = std::iter::once(None)
            .chain(db.properties.iter().filter(|p| !p.archived).map(Some))
            .collect();
        let mut rows: Vec<_> = db
            .records
            .keys()
            .copied()
            .filter(|id| w.pages.contains_key(id))
            .collect();
        rows.sort_by_key(|id| (w.pages[id].position, *id));
        (title, columns, rows)
    };
    let mut writer = WriterBuilder::new()
        .terminator(Terminator::CRLF)
        .from_writer(Vec::new());
    writer.write_record(
        columns
            .iter()
            .map(|p| spreadsheet_text(p.map_or(title, |p| p.name.as_str()).to_owned())),
    )?;
    for page in rows.into_iter().filter(|id| !hidden.contains(id)) {
        writer.write_record(columns.iter().map(|p| {
            match p {
                None => spreadsheet_text(w.pages[&page].title.clone()),
                Some(p) if computed.error(page, p.id).is_some() => "Error".into(),
                Some(p) => computed
                    .value(&db.records[&page], page, p.id)
                    .map(|value| cell(value, p, w, &hidden))
                    .unwrap_or_default(),
            }
        }))?;
    }
    Ok(writer.into_inner()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{Filter, Operator, Sort, formula::Formula};

    #[test]
    fn unicode_quoted_fields_and_column_positions_survive_a_view_round_trip() -> Result<()> {
        let text = concat!(
            "Code,Title,Done,Details,Price,Day,Website\r\n",
            "003,Zürich,TRUE,\"red, \"\"blue\"\"\nПривет\",-12.75,2026-12-04,https://example.org\r\n",
            "001,Alice,FALSE,,,,\r\n",
        );
        let w = import(&format!("\u{feff}{text}"), "Tasks")?;
        let db = w.collections.values().next().unwrap();
        let view = &db.views[0];
        assert_eq!(view.title_label(), "Title");
        assert_eq!(view.table_fields()[1], Field::Title);
        assert_eq!(db.name, "Tasks");
        assert_eq!(db.records.len(), 2);
        assert_eq!(
            db.properties.iter().map(|p| p.kind).collect::<Vec<_>>(),
            [
                PropertyKind::Text,
                PropertyKind::Checkbox,
                PropertyKind::Text,
                PropertyKind::Number,
                PropertyKind::Date,
                PropertyKind::Url
            ]
        );
        let exported = export(&w, db.id, Some(view.id))?;
        assert_eq!(String::from_utf8(exported)?, text);
        Ok(())
    }

    #[test]
    fn mixed_and_ambiguous_columns_keep_their_original_text() -> Result<()> {
        let w = import(
            "sep=;\r\nName; ;Code;code;Note\r\nT;3;9007199254740993;1;2026-02-30\r\nA;xx;18;4.0;2026-01-01\r\n",
            "Numbers",
        )?;
        let db = w.collections.values().next().unwrap();
        assert_eq!(
            db.properties
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Column 2", "Code", "code (2)", "Note"]
        );
        assert_eq!(
            db.properties.iter().map(|p| p.kind).collect::<Vec<_>>(),
            [
                PropertyKind::Text,
                PropertyKind::Text,
                PropertyKind::Number,
                PropertyKind::Text,
            ]
        );
        assert_eq!(
            String::from_utf8(export(&w, db.id, None)?)?,
            "Name,Column 2,Code,code (2),Note\r\nT,3,9007199254740993,1,2026-02-30\r\nA,xx,18,4,2026-01-01\r\n"
        );
        Ok(())
    }

    #[test]
    fn saved_view_obeys_filters_sorts_and_visibility_but_full_export_keeps_hidden_columns()
    -> Result<()> {
        let mut w = import("Name,Score,Secret\nA,1,a\nB,3,b\nC,6,c\nD,8,d\n", "Test")?;
        let db = w.collections.values_mut().next().unwrap();
        let id = db.id;
        let score = db.properties[0].id;
        let secret = db.properties[1].id;
        db.add_property("Calculated", PropertyKind::Formula);
        db.properties.last_mut().unwrap().formula =
            Some(Formula::parse("[Score] * 2", |_| Ok(score)).unwrap());
        db.add_property("Retired", PropertyKind::Text);
        db.properties.last_mut().unwrap().archived = true;
        let view = &mut db.views[0];
        let selected = view.id;
        view.hide_column(secret);
        view.filters.push(Filter {
            field: Field::Property(score),
            op: Operator::Greater,
            value: Some(Value::Number(2.)),
        });
        view.sorts.push(Sort {
            field: Field::Property(score),
            descending: true,
        });
        w.pages
            .values_mut()
            .find(|p| p.title == "D")
            .unwrap()
            .trashed = true;
        assert_eq!(
            String::from_utf8(export(&w, id, Some(selected))?)?,
            "Name,Score,Calculated\r\nC,6,12\r\nB,3,6\r\n"
        );
        assert_eq!(
            String::from_utf8(export(&w, id, None)?)?,
            "Name,Score,Secret,Calculated\r\nA,1,a,2\r\nB,3,b,6\r\nC,6,c,12\r\n"
        );
        Ok(())
    }

    #[test]
    fn spreadsheet_formulas_are_escaped_even_in_headers_and_relations() -> Result<()> {
        let mut w = import("Name,=header,Quantity\n@user,  +danger,-23\n", "People")?;
        let mut team = Collection::new("Team");
        let hidden = team.add_record(&mut w.pages, "Private");
        let linked = team.add_record(&mut w.pages, "-danger");
        w.pages.get_mut(&hidden).unwrap().trashed = true;
        let db = w.collections.values_mut().next().unwrap();
        let id = db.id;
        let relation = db.add_relation("Team", team.id);
        db.records
            .values_mut()
            .next()
            .unwrap()
            .insert(relation, Value::Relation(vec![hidden, linked]));
        w.collections.insert(team.id, team);
        assert_eq!(
            String::from_utf8(export(&w, id, None)?)?,
            "Name,'=header,Quantity,Team\r\n'@user,'  +danger,-23,'-danger\r\n"
        );
        Ok(())
    }

    #[test]
    fn rejects_incomplete_input_instead_of_merging_rows_or_dropping_cells() {
        for text in [
            "",
            ",\n",
            "Name,Age\nA,1\nB\n",
            "Name,Age\nA,1,2\n",
            "Name\n\"bad\nnext",
            "Name\n\"quote\"lost",
            "Name\nbad\0data",
        ] {
            assert!(import(text, "Test").is_err(), "{text:?}");
        }
    }
}
