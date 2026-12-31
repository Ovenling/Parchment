//! Text-only snapshot for the Android and Windows print services. Resolve
//! visible fields and links before handing anything to the print adapter.
use super::*;
use crate::{
    database::{Field, Property, Value, computed::ComputedValues},
    model::Page,
    storage::searchable_text,
};

struct Document<'a> {
    w: &'a Workspace,
    hidden: BTreeSet<Id>,
    body: String,
}

impl Printable {
    pub(super) fn text(self, w: &Workspace) -> Result<(String, String)> {
        let mut doc = Document {
            w,
            hidden: w.hidden_pages(),
            body: String::new(),
        };
        let title = match self {
            Self::Page(id) => {
                let page = w
                    .pages
                    .get(&id)
                    .filter(|_| !doc.hidden.contains(&id))
                    .context("Page unavailable")?;
                if let Some(db) = w
                    .collections
                    .values()
                    .find(|db| db.records.contains_key(&id))
                {
                    let values = ComputedValues::for_record(w, db.id, id, &doc.hidden);
                    for property in db
                        .properties
                        .iter()
                        .filter(|p| !p.archived && !p.hidden_in_record)
                    {
                        doc.property(db, &values, id, property);
                    }
                }
                doc.blocks(page)?;
                page.display_title().to_owned()
            }
            Self::View(db, view) => doc.view(db, view)?,
        };
        Ok((title, doc.body))
    }
}

impl Document<'_> {
    fn property(
        &mut self,
        db: &Collection,
        values: &ComputedValues,
        page: Id,
        property: &Property,
    ) {
        let value = if let Some(message) = values.error(page, property.id) {
            message.to_owned()
        } else {
            match values.value(&db.records[&page], page, property.id) {
                Some(Value::Relation(ids)) => ids
                    .iter()
                    .filter(|id| !self.hidden.contains(id))
                    .filter_map(|id| self.w.pages.get(id))
                    .map(Page::display_title)
                    .collect::<Vec<_>>()
                    .join(", "),
                Some(value) => crate::database_ui::display_value(property, value, &self.w.pages),
                None => return,
            }
        };
        if !value.trim().is_empty() {
            self.body
                .push_str(&format!("{} · {value}\n", property.name));
        }
    }

    fn view(&mut self, db: Id, view: Id) -> Result<String> {
        let w = self.w;
        let db = w
            .collections
            .get(&db)
            .filter(|_| !w.is_hidden(db))
            .context("Database unavailable")?;
        let view = db
            .views
            .iter()
            .find(|v| v.id == view)
            .context("View was removed")?;
        let name = if view.name.trim().is_empty() {
            view.layout.label()
        } else {
            &view.name
        };
        let values = ComputedValues::for_collection(w, db.id, &self.hidden);
        let fields = view.table_fields();
        let start = self.body.len();
        for id in db.rows(&w.pages, view, &values) {
            if self.hidden.contains(&id) {
                continue;
            }
            self.body.push('\n');
            for field in &fields {
                match field {
                    Field::Title => {
                        self.body.push_str(w.pages[&id].display_title());
                        self.body.push('\n');
                    }
                    Field::Property(key) => {
                        if let Some(p) = db.property(*key).filter(|p| !p.archived) {
                            self.property(db, &values, id, p);
                        }
                    }
                }
            }
        }
        if self.body.len() == start {
            self.body.push_str("No records\n");
        }
        Ok(format!("{} / {name}", w.item_name(db.id)))
    }

    fn blocks(&mut self, page: &Page) -> Result<()> {
        let mut ordinals = [0usize; 256];
        for block in &page.blocks {
            use BlockKind::*;
            let depth = usize::from(block.depth);
            ordinals[depth + 1..].fill(0);
            if block.kind != Numbered {
                ordinals[depth] = 0;
            }
            if let Some(widget) = block
                .widget
                .as_ref()
                .filter(|widget| !widget.panels().is_empty())
            {
                for panel in widget.panels() {
                    if !panel.title.trim().is_empty() {
                        self.body.push_str(&format!("\n{}\n", panel.title));
                    }
                    self.blocks(panel)?;
                }
                continue;
            }
            let line = match block.kind {
                Divider => "────────".into(),
                ChildPage { page }
                | PageLink { page: Some(page) }
                | PageEmbed { page: Some(page) } => {
                    let Some(target) = self
                        .w
                        .pages
                        .get(&page)
                        .filter(|_| !self.hidden.contains(&page))
                    else {
                        continue;
                    };
                    let title = format!("↗ {}", target.display_title());
                    if !block.embedded_blocks.is_empty() {
                        self.body.push_str(&format!("{title}\n"));
                        self.blocks(&crate::app::print_selection(target, &block.embedded_blocks))?;
                        continue;
                    }
                    title
                }
                DatabaseView { view } => {
                    if let Some(db) = self.w.collections.values().find(|db| {
                        !self.w.is_hidden(db.id) && db.views.iter().any(|v| v.id == view)
                    }) {
                        let start = self.body.len();
                        let title = self.view(db.id, view)?;
                        self.body.insert_str(start, &format!("\n{title}\n"));
                    }
                    continue;
                }
                Bullet | Toggle { .. } => format!("• {}", block.text.plain()),
                Numbered => {
                    ordinals[depth] += 1;
                    format!("{}. {}", ordinals[depth], block.text.plain())
                }
                Checklist { checked } => format!(
                    "[{}] {}",
                    if checked { "x" } else { " " },
                    block.text.plain()
                ),
                Quote => format!("❝ {}", block.text.plain()),
                _ if block.kind.heading_level().is_some() => format!("\n{}\n", block.text.plain()),
                _ => crate::widgets::linked_text(self.w, block)
                    .unwrap_or_else(|| searchable_text(block)),
            };
            self.body.push_str(&"  ".repeat(depth.min(12)));
            self.body.push_str(&line);
            self.body.push('\n');
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, RichText};

    #[test]
    fn selected_embeds_print_only_live_blocks_and_stop_at_nested_references() -> Result<()> {
        let mut w = Workspace::default();
        let page = w.add_page("Handout", None);
        let source = w.add_page("Plan", None);
        let mut selected = Block::of(BlockKind::Checklist { checked: true });
        selected.text = RichText::from_plain("Invite speakers");
        let mut private = Block::of(BlockKind::Paragraph);
        private.text = RichText::from_plain("Internal notes");
        let mut back = Block::of(BlockKind::PageEmbed { page: Some(page) });
        back.embedded_blocks.push(w.pages[&page].blocks[0].id);
        let selection = vec![back.id, selected.id];
        let layout = Block::in_layout(vec![selected, private]);
        let embed = &mut w.pages.get_mut(&page).unwrap().blocks[0];
        embed.kind = BlockKind::PageEmbed { page: Some(source) };
        embed.embedded_blocks = selection;
        embed.embedded_blocks.push(layout.id);
        w.pages.get_mut(&source).unwrap().blocks = vec![layout, back];
        let printable = Printable::Page(page);
        let (_, text) = printable.text(&w)?;
        assert!(text.contains("[x] Invite speakers") && text.contains("↗ Handout"));
        assert!(!text.contains("Internal notes"));
        assert_eq!(text.matches("Invite speakers").count(), 1);
        w.pages
            .get_mut(&source)
            .unwrap()
            .visit_blocks_mut(&mut |b| {
                if matches!(b.kind, BlockKind::Checklist { .. }) {
                    b.text = RichText::from_plain("Set schedule");
                }
            });
        let (_, text) = printable.text(&w)?;
        assert!(text.contains("Set schedule") && !text.contains("Invite speakers"));
        w.pages.get_mut(&page).unwrap().blocks[0].embedded_blocks = vec![crate::model::new_id()];
        let (_, text) = printable.text(&w)?;
        assert!(text.contains("Selected blocks unavailable"));
        assert!(!text.contains("Internal notes") && !text.contains("Set schedule"));
        w.pages.get_mut(&source).unwrap().trashed = true;
        assert!(printable.text(&w)?.1.is_empty());
        Ok(())
    }

    #[test]
    fn print_includes_nested_text_and_visible_records_only() -> Result<()> {
        let mut w = csv_io::import("Name,Amount\nFirst,2\nSecond,4\n", "Orders")?;
        let db = w.collections.values().next().unwrap();
        let printable = Printable::View(db.id, db.views[0].id);
        let hidden = w.pages.values_mut().find(|p| p.title == "Second").unwrap();
        hidden.trashed = true;
        let (title, body) = printable.text(&w)?;
        assert!(title.contains("Orders"));
        assert!(body.contains("First") && body.contains("Amount · 2"));
        assert!(!body.contains("Second"));
        let page = w.add_page("Notes", None);
        let mut item = Block::of(BlockKind::Checklist { checked: true });
        item.text = RichText::from_plain("Crème brûlée");
        w.pages.get_mut(&page).unwrap().blocks = vec![Block::in_layout(vec![item])];
        let (title, body) = Printable::Page(page).text(&w)?;
        assert_eq!(title, "Notes");
        assert!(body.contains("[x] Crème brûlée"));
        Ok(())
    }
}
