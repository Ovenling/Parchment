//! Table operations always target the visible record IDs in their original
//! order. Validate the whole edit before changing anything (even row count).
use super::*;
use anyhow::{Context, Result, bail, ensure};

const MAX_CELLS: usize = 100_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;

pub struct Sheet<'a> {
    pub db: Id,
    pub view: &'a View,
    pub rows: &'a [Id],
    pub fields: &'a [Field],
}

enum Edit<'a> {
    Set(Option<Value>),
    Fill,
    Paste(&'a [Vec<String>]),
}

impl Sheet<'_> {
    fn checked<'a>(&self, w: &'a Workspace) -> Result<&'a Collection> {
        let db = w.collections.get(&self.db).context("Database removed")?;
        ensure!(!w.is_hidden(self.db), "Database in Trash");
        ensure!(
            db.views.iter().any(|v| v.id == self.view.id),
            "View removed"
        );
        if !self.rows.is_empty() {
            w.check_records(self.db, self.rows)?;
        }
        Ok(db)
    }

    pub fn copy(&self, w: &Workspace) -> Result<String> {
        // A selection can extend far outside the viewport. Reject oversized
        // rectangles before scanning rows or evaluating their formulas.
        check_size(self.rows.len(), self.fields.len())?;
        let db = self.checked(w)?;
        let columns = self
            .fields
            .iter()
            .map(|&f| property(db, f))
            .collect::<Result<Vec<_>>>()?;
        let calculated: BTreeSet<_> = columns
            .iter()
            .flatten()
            .filter(|p| p.kind.is_computed())
            .map(|p| p.id)
            .collect();
        let mut computed = ComputedValues::default();
        if !calculated.is_empty() {
            computed.populate(w, db, &w.hidden_pages(), self.rows.iter().copied(), |p| {
                calculated.contains(&p.id)
            });
        }
        let mut text = String::new();
        for (row, id) in self.rows.iter().enumerate() {
            if row > 0 {
                text.push('\n');
            }
            for (col, &column) in columns.iter().enumerate() {
                if col > 0 {
                    text.push('\t');
                }
                let value = match column {
                    None => w.pages[id].title.clone(),
                    Some(p) => {
                        if computed.error(*id, p.id).is_some() {
                            "Error".into()
                        } else {
                            computed
                                .value(&db.records[id], *id, p.id)
                                .map(|value| display(value, p, w))
                                .unwrap_or_default()
                        }
                    }
                };
                // Distinguish a final empty row from a trailing line ending.
                if value.is_empty() && self.fields.len() == 1 {
                    text.push_str("\"\"");
                } else {
                    encode(&mut text, &value, '\t');
                }
                ensure!(text.len() <= MAX_BYTES, "Copy a smaller selection");
            }
        }
        Ok(text)
    }

    pub fn clear(&self, w: &mut Workspace) -> Result<()> {
        self.update(w, self.rows.len(), Edit::Set(None))?;
        Ok(())
    }

    pub fn fill_down(&self, w: &mut Workspace) -> Result<()> {
        ensure!(self.rows.len() > 1, "Select two or more rows to fill down");
        self.update(w, self.rows.len(), Edit::Fill)?;
        Ok(())
    }

    pub fn set(&self, w: &mut Workspace, field: Field, value: Option<Value>) -> Result<()> {
        Sheet {
            fields: &[field],
            ..*self
        }
        .update(w, self.rows.len(), Edit::Set(value))?;
        Ok(())
    }

    pub fn paste(
        &self,
        w: &mut Workspace,
        text: &str,
        visible_rows: &[Id],
    ) -> Result<(Vec<Id>, Vec<Field>)> {
        let cells = parse(text, '\t')?;
        let (height, width) = (cells.len(), cells[0].len());
        let db = self.checked(w)?;
        let mut visible = self.view.table_fields();
        visible.retain(|field| match field {
            Field::Title => true,
            Field::Property(id) => db.property(*id).is_some_and(|p| !p.archived),
        });
        let col = self
            .fields
            .first()
            .map_or(Some(0), |field| visible.iter().position(|f| f == field))
            .context("The starting column is hidden")?;
        ensure!(
            visible[col..].starts_with(self.fields),
            "The columns changed. Select the cells again."
        );
        // A single anchor spills into existing visible records before making
        // new ones. Appending from an empty selection never overwrites a row.
        let (rows, fields, count) =
            if self.rows.is_empty() || (self.rows.len() == 1 && self.fields.len() == 1) {
                let start = match self.rows.first() {
                    None => visible_rows.len(),
                    Some(id) => visible_rows
                        .iter()
                        .position(|r| r == id)
                        .context("The starting record is hidden")?,
                };
                let fields = visible
                    .get(col..col + width)
                    .context("Not enough visible columns for this paste")?;
                (
                    &visible_rows[start..(start + height).min(visible_rows.len())],
                    fields,
                    height,
                )
            } else {
                ensure!(
                    !self.fields.is_empty()
                        && self.rows.len().is_multiple_of(height)
                        && self.fields.len().is_multiple_of(width),
                    "Select one starting cell or a range that fits the pasted data"
                );
                let shown: BTreeSet<_> = visible_rows.iter().copied().collect();
                ensure!(
                    self.rows.iter().all(|r| shown.contains(r)),
                    "The selection includes hidden records"
                );
                (self.rows, self.fields, self.rows.len())
            };
        let changed = Sheet {
            rows,
            fields,
            ..*self
        }
        .update(w, count, Edit::Paste(&cells))?;
        Ok((changed, fields.to_vec()))
    }

    fn update(&self, w: &mut Workspace, count: usize, edit: Edit<'_>) -> Result<Vec<Id>> {
        check_size(count, self.fields.len())?;
        let db = self.checked(w)?;
        let mut staged = Vec::new();
        let mut remaining = MAX_BYTES;
        for (column, &field) in self.fields.iter().enumerate() {
            let prop = property(db, field)?;
            if field == Field::Title {
                ensure!(
                    !self.rows.iter().take(count).any(|id| w.pages[id].locked),
                    "Unlock the selected pages before editing their titles."
                );
            }
            // Keep the original column index when skipping a computed field.
            if prop.is_some_and(|p| {
                p.kind.is_read_only()
                    || (p.kind == PropertyKind::Files && matches!(edit, Edit::Paste(_)))
            }) {
                continue;
            }
            let name = prop.map_or_else(|| self.view.title_label(), |p| &p.name);
            let labels = if matches!(edit, Edit::Paste(_)) {
                Labels::for_property(prop, w)
            } else {
                Labels::default()
            };
            let mut values = Vec::with_capacity(count);
            for row in 0..count {
                let value = match &edit {
                    Edit::Set(value) => value.clone(),
                    Edit::Fill => {
                        let top = self.rows[0];
                        match field {
                            Field::Title => Some(Value::Text(w.pages[&top].title.clone())),
                            Field::Property(id) => db.records[&top].get(&id).cloned(),
                        }
                    }
                    Edit::Paste(cells) => {
                        let source = &cells[row % cells.len()][column % cells[0].len()];
                        parse_value(source, prop, &labels)
                            .map_err(|e| anyhow::anyhow!("Row {} · {name} — {e}", row + 1))?
                    }
                };
                if let Some(v) = &value {
                    ensure!(
                        prop.map_or_else(
                            || matches!(v, Value::Text(_)),
                            |p| valid_property_value(p, v)
                        ),
                        "Invalid value for {name} in row {}",
                        row + 1
                    );
                    if let Value::Relation(ids) = v {
                        let target = prop
                            .and_then(|p| p.relation_target)
                            .and_then(|id| w.collections.get(&id))
                            .context("Relation target unavailable")?;
                        ensure!(
                            ids.iter().all(|id| self.rows.get(row) != Some(id)
                                && target.records.contains_key(id)
                                && !w.is_hidden(*id)),
                            "Cannot link {name} in row {} to itself or an unavailable record",
                            row + 1
                        );
                    }
                    let bytes = match v {
                        Value::Text(text) | Value::Url(text) => text.len(),
                        Value::Relation(ids) | Value::MultiSelect(ids) => {
                            std::mem::size_of_val(ids.as_slice())
                        }
                        _ => 0,
                    };
                    remaining = remaining
                        .checked_sub(bytes)
                        .context("Edit a smaller selection")?;
                }
                values.push(value);
            }
            staged.push((field, values));
        }
        ensure!(
            !staged.is_empty(),
            "Select editable fields. Use the file picker for files."
        );
        let db = w.collections.get_mut(&self.db).unwrap();
        let mut ids = self.rows.to_vec();
        if count > ids.len() {
            // A page's position breaks ties when a view has no explicit sort.
            // Keep the clipboard order instead of falling back to UUID order.
            let last = db
                .records
                .keys()
                .map(|id| w.pages[id].position)
                .max()
                .unwrap_or(-1);
            let extra = (count - ids.len()) as i64;
            last.checked_add(extra)
                .context("Cannot append at the end of this table")?;
            for offset in 1..=extra {
                let id = db.add_record_in_view(&mut w.pages, self.view);
                w.pages.get_mut(&id).unwrap().position = last + offset;
                ids.push(id);
            }
        }
        let mut inverse = inverse::Changes::default();
        for (field, values) in staged {
            let paired = match field {
                Field::Property(key) => db
                    .properties
                    .iter()
                    .find(|p| p.id == key && p.inverse.is_some()),
                Field::Title => None,
            };
            for (id, value) in ids.iter().zip(values) {
                match field {
                    Field::Title => {
                        w.pages.get_mut(id).unwrap().title = match value {
                            Some(Value::Text(title)) => title,
                            _ => String::new(),
                        };
                    }
                    Field::Property(key) => {
                        let record = db.records.get_mut(id).unwrap();
                        if let Some(property) = paired {
                            inverse.collect(property, *id, record.get(&key), value.as_ref());
                        }
                        if let Some(v) = value {
                            record.insert(key, v);
                        } else {
                            record.remove(&key);
                        }
                    }
                }
            }
        }
        inverse.apply(w);
        Ok(ids)
    }
}

fn property(db: &Collection, field: Field) -> Result<Option<&Property>> {
    match field {
        Field::Title => Ok(None),
        Field::Property(id) => Ok(Some(
            db.property(id)
                .filter(|p| !p.archived)
                .context("Column removed or archived")?,
        )),
    }
}

fn check_size(rows: usize, cols: usize) -> Result<()> {
    ensure!(rows > 0 && cols > 0, "Select cells first");
    ensure!(
        rows.saturating_mul(cols) <= MAX_CELLS,
        "Select at most {MAX_CELLS} cells"
    );
    Ok(())
}

// Resolve names once per pasted column. Case-insensitive duplicates are
// ambiguous and must never silently resolve to an arbitrary record.
#[derive(Default)]
struct Labels(BTreeMap<String, Option<Id>>);

impl Labels {
    fn for_property(property: Option<&Property>, w: &Workspace) -> Self {
        let mut labels = Self::default();
        let mut add = |name: &str, id| {
            labels
                .0
                .entry(name.trim().to_lowercase())
                .and_modify(|v| *v = None)
                .or_insert(Some(id));
        };
        if let Some(p) = property {
            for option in &p.options {
                add(&option.name, option.id);
            }
            if let Some(db) = p.relation_target.and_then(|id| w.collections.get(&id)) {
                for &id in db.records.keys() {
                    if !w.is_hidden(id) {
                        add(w.pages[&id].display_title(), id);
                    }
                }
            }
        }
        labels
    }

    fn get(&self, text: &str) -> Result<Id> {
        let name = text.trim();
        ensure!(!name.is_empty(), "Empty name");
        match self.0.get(&name.to_lowercase()) {
            Some(Some(id)) => Ok(*id),
            Some(None) => bail!("More than one match for “{:.64}”", name),
            None => bail!("Unknown name “{:.64}”", name),
        }
    }
}

fn parse_value(raw: &str, property: Option<&Property>, labels: &Labels) -> Result<Option<Value>> {
    if raw.is_empty() {
        return Ok(None);
    }
    let Some(p) = property else {
        return Ok(Some(Value::Text(raw.into())));
    };
    let text = raw.trim();
    let value = match p.kind {
        PropertyKind::Checkbox => match text.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "checked" => Value::Checkbox(true),
            "false" | "0" | "no" | "unchecked" => Value::Checkbox(false),
            _ => bail!("Use TRUE or FALSE"),
        },
        PropertyKind::Number => {
            let amount = p
                .currency
                .as_deref()
                .and_then(|prefix| text.strip_prefix(prefix))
                .unwrap_or(text);
            Value::parse(p.kind, amount).context("Enter a valid number")?
        }
        PropertyKind::Select => Value::Select(labels.get(raw)?),
        PropertyKind::MultiSelect | PropertyKind::Relation => {
            let names = parse(text, ',')?;
            ensure!(names.len() == 1, "Separate names with commas");
            let ids = names[0]
                .iter()
                .map(|s| labels.get(s))
                .collect::<Result<Vec<_>>>()?;
            if p.kind == PropertyKind::MultiSelect {
                Value::MultiSelect(ids)
            } else {
                Value::Relation(ids)
            }
        }
        PropertyKind::Date => Value::parse(p.kind, text).context("Use YYYY-MM-DD")?,
        PropertyKind::Url => Value::parse(p.kind, text).context("Use an HTTP or HTTPS URL")?,
        PropertyKind::Text => Value::Text(raw.into()),
        PropertyKind::Formula
        | PropertyKind::AiSummary
        | PropertyKind::Rollup
        | PropertyKind::Files
        | PropertyKind::AutoId
        | PropertyKind::Created
        | PropertyKind::Edited => unreachable!(),
    };
    Ok(Some(value))
}

fn display(value: &Value, p: &Property, w: &Workspace) -> String {
    match value {
        Value::Checkbox(true) => "TRUE".into(),
        Value::Checkbox(false) => "FALSE".into(),
        Value::MultiSelect(ids) | Value::Relation(ids) => {
            let mut s = String::new();
            for id in ids {
                let name = if p.kind == PropertyKind::Relation {
                    w.pages.get(id).map(Page::display_title)
                } else {
                    p.options
                        .iter()
                        .find(|o| o.id == *id)
                        .map(|o| o.name.as_str())
                };
                if let Some(name) = name {
                    if !s.is_empty() {
                        s.push_str(", ");
                    }
                    encode(&mut s, name, ',');
                }
            }
            s
        }
        _ => value.display(&p.options),
    }
}

fn encode(out: &mut String, value: &str, delimiter: char) {
    if value.contains([delimiter, '"', '\n', '\r']) {
        out.push('"');
        out.push_str(&value.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(value);
    }
}

/// Spreadsheet fields can contain tabs, line breaks and doubled quotes.
/// The same grammar handles a quoted name in a comma-separated list.
fn parse(input: &str, delimiter: char) -> Result<Vec<Vec<String>>> {
    ensure!(
        input.len() <= MAX_BYTES && !input.contains('\0'),
        "Clipboard data is too large or contains binary data"
    );
    let mut chars = input.chars().peekable();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row = Vec::new();
    let mut cells = 0;
    loop {
        cells += 1;
        ensure!(cells <= MAX_CELLS, "Paste at most {MAX_CELLS} cells");
        let mut field = String::new();
        if delimiter == ',' {
            while chars.next_if_eq(&' ').is_some() {}
        }
        if chars.next_if_eq(&'"').is_some() {
            loop {
                let ch = chars.next().context("Missing closing quote")?;
                if ch == '"' && chars.next_if_eq(&'"').is_none() {
                    break;
                }
                field.push(ch);
            }
        } else {
            while let Some(ch) = chars.next_if(|&c| c != delimiter && c != '\n' && c != '\r') {
                field.push(ch);
            }
        }
        row.push(field);
        match chars.next() {
            Some(ch) if ch == delimiter => continue,
            Some('\r') => {
                chars.next_if_eq(&'\n');
            }
            Some('\n') | None => {}
            _ => bail!("Unexpected text after closing quote"),
        }
        ensure!(
            rows.first().is_none_or(|r| r.len() == row.len()),
            "Every pasted row needs the same number of columns"
        );
        rows.push(std::mem::take(&mut row));
        if chars.peek().is_none() {
            return Ok(rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_titles_or_trashing_a_selection_with_a_locked_page_is_atomic() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Inbox");
        let first = db.add_record(&mut w.pages, "First");
        let second = db.add_record(&mut w.pages, "Second");
        w.pages.get_mut(&second).unwrap().locked = true;
        let view = db.views[0].clone();
        let id = db.id;
        w.collections.insert(id, db);
        let sheet = Sheet {
            db: id,
            view: &view,
            rows: &[first, second],
            fields: &[Field::Title],
        };
        let before = w.clone();
        assert!(sheet.clear(&mut w).is_err());
        assert!(w.trash_records(id, sheet.rows).is_err());
        assert_eq!(w, before);
    }

    #[test]
    fn appended_records_follow_the_clipboard_until_sorted() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Inbox");
        db.views[0].sorts.clear();
        let first = db.add_record(&mut w.pages, "Starting row");
        w.pages.get_mut(&first).unwrap().position = 10;
        let id = db.id;
        let mut view = db.views[0].clone();
        w.collections.insert(id, db);
        let sheet = Sheet {
            db: id,
            view: &view,
            rows: &[],
            fields: &[],
        };
        let (added, _) = sheet.paste(&mut w, "Zebra\nAster", &[first])?;
        let db = &w.collections[&id];
        let computed = ComputedValues::default();
        assert_eq!(
            db.rows(&w.pages, &view, &computed),
            [first, added[0], added[1]]
        );
        view.sorts.push(Sort {
            field: Field::Title,
            descending: false,
        });
        assert_eq!(
            db.rows(&w.pages, &view, &computed),
            [added[1], first, added[0]]
        );
        w.validate()
    }

    #[test]
    fn paste_follows_visible_record_and_column_order_and_appends_with_defaults() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Stock");
        let status = db.properties[0].id;
        let done = db.properties[0].options[2].id;
        let amount = db.add_property("Amount", PropertyKind::Number);
        db.properties.last_mut().unwrap().currency = Some("€".into());
        let calc = db.add_property("Total", PropertyKind::Formula);
        db.properties.last_mut().unwrap().formula =
            Some(Formula::parse("[Amount] * 2", |_| Ok(amount)).unwrap());
        let available = db.add_property("Available", PropertyKind::Checkbox);
        let a = db.add_record(&mut w.pages, "A");
        let b = db.add_record(&mut w.pages, "B");
        let c = db.add_record(&mut w.pages, "C");
        let view = &mut db.views[0];
        view.filters.push(Filter {
            field: Field::Property(status),
            op: Operator::Is,
            value: Some(Value::Select(done)),
        });
        view.hide_column(status);
        view.move_column(Field::Title, None);
        let view = view.clone();
        let id = db.id;
        w.collections.insert(id, db);
        let at = Sheet {
            db: id,
            view: &view,
            rows: &[c],
            fields: &[Field::Property(amount)],
        };
        let (rows, fields) = at.paste(
            &mut w,
            "€5\t999\tyes\tA\r\n0\tignored\tFALSE\tB\r\n-3.25\t\t1\tC\r\n",
            &[c, a],
        )?;
        assert_eq!(&rows[..2], &[c, a]);
        assert_eq!(fields, view.table_fields());
        assert_eq!(rows.len(), 3);
        let db = &w.collections[&id];
        assert!(db.records[&b].is_empty());
        assert_eq!(db.records[&rows[2]][&status], Value::Select(done));
        assert_eq!(db.records[&a][&available], Value::Checkbox(false));
        assert!(!db.records[&c].contains_key(&calc));
        let area = Sheet {
            rows: &rows,
            fields: &fields,
            ..at
        };
        assert_eq!(
            area.copy(&w)?,
            "5\t10\tTRUE\tA\n0\t0\tFALSE\tB\n-3.25\t-6.5\tTRUE\tC"
        );
        area.fill_down(&mut w)?;
        assert_eq!(w.pages[&a].title, "A");
        assert_eq!(w.collections[&id].records[&a][&amount], Value::Number(5.0));
        area.clear(&mut w)?;
        assert!(w.pages[&a].title.is_empty());
        assert_eq!(w.collections[&id].records[&rows[2]].len(), 1);
        area.set(&mut w, Field::Property(status), Some(Value::Select(done)))?;
        assert_eq!(w.collections[&id].records[&a][&status], Value::Select(done));
        let readonly = Sheet {
            fields: &[Field::Property(calc)],
            ..area
        };
        assert!(readonly.clear(&mut w).is_err());
        assert!(readonly.fill_down(&mut w).is_err());
        assert!(readonly.paste(&mut w, "100", &rows).is_err());
        w.validate()
    }

    #[test]
    fn multi_cell_paste_tiles_without_overrunning_or_partially_updating() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let day = db.add_property("Day", PropertyKind::Date);
        let url = db.add_property("URL", PropertyKind::Url);
        let rows: Vec<_> = (0..5).map(|_| db.add_record(&mut w.pages, "")).collect();
        let area = Sheet {
            db: db.id,
            view: &db.views[0].clone(),
            rows: &rows[..4],
            fields: &[Field::Property(day), Field::Property(url)],
        };
        w.collections.insert(db.id, db);
        area.paste(
            &mut w,
            "2026-01-25\thttps://example.com\n2026-02-02\t",
            &rows,
        )?;
        let records = &w.collections[&area.db].records;
        assert_eq!(records[&rows[0]], records[&rows[2]]);
        assert!(!records[&rows[1]].contains_key(&url));
        assert!(records[&rows[4]].is_empty());
        let before = w.clone();
        for bad in [
            "a\tb\nc",
            "\"bad",
            "2026-01-24\tftp://example.com",
            "2026-01-01\thttps://test.net\n2026-02-31\thttps://test.net",
            "\t\n\t\n\t",
            "\t\t",
        ] {
            assert!(area.paste(&mut w, bad, &rows).is_err());
            assert_eq!(w, before);
        }
        let anchor = Sheet {
            rows: &rows[4..],
            fields: &[Field::Property(day)],
            ..area
        };
        assert!(anchor.paste(&mut w, "2026-01-02\nwrong", &rows).is_err());
        assert_eq!(w, before);
        let dates = Sheet {
            fields: anchor.fields,
            ..area
        };
        dates.paste(&mut w, "2026-02-18", &rows)?;
        for row in &rows[..4] {
            assert_eq!(
                w.collections[&area.db].records[row][&day],
                Value::Date(NaiveDate::from_ymd_opt(2026, 2, 18).unwrap())
            );
        }
        w.validate()
    }

    #[test]
    fn names_quoted_text_and_relations_round_trip_and_reject_ambiguous_or_self_links() -> Result<()>
    {
        let mut w = Workspace::default();
        let mut db = Collection::new("Directory");
        let tags = db.add_property("Tags", PropertyKind::MultiSelect);
        db.properties.last_mut().unwrap().options = vec![Choice::new("A, B"), Choice::new("C")];
        let links = db.add_relation("Referrer", db.id);
        let note = db.add_property("Note", PropertyKind::Text);
        let parent = db.add_record(&mut w.pages, "First");
        let area = Sheet {
            db: db.id,
            view: &db.views[0].clone(),
            rows: &[],
            fields: &[],
        };
        w.collections.insert(db.id, db);
        let input =
            "Second\tDone\t\"\"\"A, B\"\", C\"\tFirst\t\"tab\tand \"\"quotes\"\"\nline two\"";
        let (rows, fields) = area.paste(&mut w, input, &[parent])?;
        let second = rows[0];
        let record = &w.collections[&area.db].records[&second];
        assert!(matches!(&record[&tags], Value::MultiSelect(ids) if ids.len() == 2));
        assert_eq!(record[&links], Value::Relation(vec![parent]));
        assert_eq!(
            record[&note],
            Value::Text("tab\tand \"quotes\"\nline two".into())
        );
        let selected = Sheet {
            rows: &rows,
            fields: &fields,
            ..area
        };
        assert_eq!(selected.copy(&w)?, input);
        let pair = Sheet {
            rows: &[second, parent],
            fields: &[Field::Property(links)],
            ..area
        };
        let before = w.clone();
        assert!(pair.fill_down(&mut w).is_err());
        assert!(
            pair.set(
                &mut w,
                Field::Property(links),
                Some(Value::Relation(vec![parent]))
            )
            .is_err()
        );
        assert!(pair.paste(&mut w, "Missing", pair.rows).is_err());
        assert_eq!(w, before);
        w.collections
            .get_mut(&area.db)
            .unwrap()
            .add_record(&mut w.pages, "First");
        assert!(area.paste(&mut w, input, &rows).is_err());
        w.validate()
    }

    #[test]
    fn oversized_copy_is_rejected_before_resolving_records_and_formulas() {
        let mut db = Collection::new("Large");
        let calc = db.add_property("Total", PropertyKind::Formula);
        // These row IDs don't exist. Resolving them first would produce a
        // selection error instead of the clipboard budget error.
        let rows = vec![new_id(); MAX_CELLS / 100 + 1];
        let fields = [Field::Property(calc); 100];
        let sheet = Sheet {
            db: db.id,
            view: &db.views[0].clone(),
            rows: &rows,
            fields: &fields,
        };
        let mut w = Workspace::default();
        w.collections.insert(db.id, db);
        assert_eq!(
            sheet.copy(&w).unwrap_err().to_string(),
            format!("Select at most {MAX_CELLS} cells")
        );
    }

    #[test]
    fn hidden_records_and_malformed_clipboards_do_not_modify_the_workspace() {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let a = db.add_record(&mut w.pages, "A");
        let b = db.add_record(&mut w.pages, "B");
        w.pages.get_mut(&b).unwrap().trashed = true;
        let selected = Sheet {
            db: db.id,
            view: &db.views[0].clone(),
            rows: &[a, b],
            fields: &[Field::Title],
        };
        w.collections.insert(db.id, db);
        let before = w.clone();
        assert!(selected.clear(&mut w).is_err());
        let single = Sheet {
            rows: &[a],
            ..selected
        };
        assert!(single.paste(&mut w, "A1\nB1", &[a, b]).is_err());
        assert!(single.paste(&mut w, "A1", &[]).is_err());
        for text in [
            "A\tDone\nB",
            "\"A\"junk",
            "A\0B",
            "A\tDone\tB",
            "A\tUnknown",
        ] {
            assert!(single.paste(&mut w, text, &[a]).is_err());
        }
        assert!(check_size(MAX_CELLS, 2).is_err());
        assert_eq!(w, before);
    }
}
