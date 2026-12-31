use super::*;
use crate::{
    database::{Collection, Field, Property, Value, computed::ComputedValues},
    database_ui::display_value,
};

fn display(
    w: &Workspace,
    hidden: &BTreeSet<Id>,
    db: &Collection,
    computed: &ComputedValues,
    page: Id,
    property: &Property,
) -> String {
    if let Some(message) = computed.error(page, property.id) {
        return message.to_owned();
    }
    match computed.value(&db.records[&page], page, property.id) {
        Some(Value::Relation(ids)) => ids
            .iter()
            .filter(|id| !hidden.contains(id))
            .filter_map(|id| w.pages.get(id))
            .map(Page::display_title)
            .collect::<Vec<_>>()
            .join(", "),
        Some(value) => display_value(property, value, &w.pages),
        None => String::new(),
    }
}

impl Document<'_> {
    pub(super) fn record(&mut self, w: &Workspace, id: Id) -> Result<()> {
        let Some(db) = w
            .collections
            .values()
            .find(|db| db.records.contains_key(&id))
        else {
            return Ok(());
        };
        let values = ComputedValues::for_record(w, db.id, id, &self.hidden);
        for field in db
            .properties
            .iter()
            .filter(|f| !f.archived && !f.hidden_in_record)
        {
            let label = display(w, &self.hidden, db, &values, id, field);
            if !label.trim().is_empty() {
                self.table_row(LEFT, &[&field.name, &label], false)?;
            }
        }
        self.y += 10.;
        Ok(())
    }

    pub(super) fn database(
        &mut self,
        w: &Workspace,
        view: Id,
        x: f64,
        heading: bool,
    ) -> Result<()> {
        let Some((db, view)) = w
            .collections
            .values()
            .find_map(|db| db.views.iter().find(|v| v.id == view).map(|v| (db, v)))
            .filter(|(db, _)| !w.is_hidden(db.id))
        else {
            return self.plain(x, "Database unavailable", Face::Caption);
        };
        let values = ComputedValues::for_collection(w, db.id, &self.hidden);
        let fields = view
            .table_fields()
            .into_iter()
            .filter_map(|f| match f {
                Field::Title => Some(None),
                Field::Property(id) => db.property(id).filter(|f| !f.archived).map(Some),
            })
            .collect::<Vec<_>>();
        let headers: Vec<_> = fields
            .iter()
            .map(|field| field.map_or(view.title_label(), |p| p.name.as_str()))
            .collect();
        if heading {
            self.reserve(85.)?;
            self.plain(
                x,
                &format!("{}  /  {}", db.name, view.name),
                Face::Heading(12.),
            )?;
        }
        let stacked = (RIGHT - x) / (fields.len() as f64) < 70.;
        if !stacked {
            self.table_row(x, &headers, true)?;
        }
        let mut count = 0;
        for id in db.rows(&w.pages, view, &values) {
            if self.hidden.contains(&id) {
                continue;
            }
            let title = w.pages[&id].display_title();
            let row: Vec<_> = fields
                .iter()
                .map(|field| match field {
                    None => title.to_owned(),
                    Some(property) => display(w, &self.hidden, db, &values, id, property),
                })
                .collect();
            if stacked {
                self.reserve(40.)?;
                self.table_row(x, &[title], true)?;
                for ((field, name), value) in fields.iter().zip(&headers).zip(&row) {
                    if field.is_some() && !value.is_empty() {
                        self.table_row(x, &[name, value], false)?;
                    }
                }
            } else {
                self.table_row(
                    x,
                    &row.iter().map(String::as_str).collect::<Vec<_>>(),
                    false,
                )?;
            }
            count += 1;
        }
        if count == 0 {
            self.plain(x, "No records", Face::Caption)?;
        }
        self.y += 7.;
        Ok(())
    }

    pub(super) fn table_row(&mut self, x: f64, row: &[&str], header: bool) -> Result<()> {
        if row.is_empty() {
            return Ok(());
        }
        // Keep every cell legible in wide simple tables, even if the row
        // must run across several lines.
        if (RIGHT - x) / (row.len() as f64) < 42. {
            return self.plain(
                x,
                &row.join("   |   "),
                if header { Face::Column } else { Face::Cell },
            );
        }
        let width = (RIGHT - x) / (row.len() as f64);
        let face = if header { Face::Column } else { Face::Cell };
        let cells: Vec<_> = row
            .iter()
            .map(|v| Text::plain(&self.fonts, v, face, width - 12.))
            .collect();
        let lines = cells
            .iter()
            .map(|text| text.layout.line_count())
            .max()
            .unwrap_or(0);
        let total = 14. * f64::from(lines) + 8.;
        if total < BOTTOM - TOP {
            self.reserve(total)?;
        }
        for i in 0..lines {
            let band: Vec<_> = cells
                .iter()
                .enumerate()
                .filter_map(|(j, item)| {
                    let line = item.layout.line_readonly(i)?;
                    Some((j, item, line))
                })
                .collect();
            let h = band
                .iter()
                .map(|(_, item, line)| item.height(line))
                .fold(0., f64::max);
            let top = if i == 0 { 4. } else { 0. };
            let bottom = if i + 1 == lines { 4. } else { 0. };
            let full = top + h + bottom;
            self.reserve(full)?;
            if header {
                self.rect(x, self.y, RIGHT - x, full, TINT)?;
            }
            for (j, item, line) in band {
                item.draw(&self.cr, &line, x + 6. + width * j as f64, self.y + top, h)?;
            }
            self.y += full;
        }
        self.rect(x, self.y, RIGHT - x, 0.6, BORDER)?;
        Ok(())
    }
}
