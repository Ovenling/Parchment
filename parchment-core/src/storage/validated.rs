//! Only an immutable, checked snapshot may bypass validation on the writer.
use super::*;
use crate::database::{Tracking, validate_cells};

#[derive(Clone)]
pub struct ValidatedWorkspace(Arc<Workspace>);

impl ValidatedWorkspace {
    pub fn check(doc: Arc<Workspace>, base: Option<&Self>) -> Result<Self> {
        if !base.is_some_and(|old| Arc::ptr_eq(&old.0, &doc) || content_only(&old.0, &doc)) {
            doc.validate()?;
        }
        Ok(Self(doc))
    }

    pub fn snapshot(&self) -> &Arc<Workspace> {
        &self.0
    }
}

pub enum Revision<'a> {
    Pending(&'a Workspace),
    Checked(&'a ValidatedWorkspace),
}

impl Revision<'_> {
    pub(super) fn workspace(&self) -> &Workspace {
        match self {
            Self::Pending(doc) => doc,
            Self::Checked(doc) => doc.snapshot(),
        }
    }
}

impl<'a> From<&'a Workspace> for Revision<'a> {
    fn from(doc: &'a Workspace) -> Self {
        Self::Pending(doc)
    }
}

impl<'a> From<&'a Arc<Workspace>> for Revision<'a> {
    fn from(doc: &'a Arc<Workspace>) -> Self {
        Self::Pending(doc)
    }
}

// Check only the parts that can change without altering the workspace
// structure. A row insertion or deletion, schema edit, or hierarchy change
// requires a full check, including references from otherwise unchanged data.
fn content_only(old: &Workspace, next: &Workspace) -> bool {
    let Workspace {
        pages,
        collections,
        library,
    } = old;
    if library != &next.library {
        return false;
    }
    let mut simple = true;
    pages.differences(&next.pages, |_, a, b| {
        simple = simple && matches!((a, b), (Some(a), Some(b)) if writer::text_or_title(a, b));
    });
    if !simple {
        return false;
    }
    collections.differences(&next.collections, |_, a, b| {
        simple = simple && matches!((a, b), (Some(a), Some(b)) if cells_only(next, a, b));
    });
    simple
}

fn cells_only(doc: &Workspace, old: &Collection, new: &Collection) -> bool {
    let Collection {
        id,
        name,
        icon,
        parent,
        position,
        properties,
        views,
        records,
        tracking,
    } = old;
    let Tracking {
        next: _,
        stamps: _,
        parents,
        layout,
    } = tracking;
    if *id != new.id
        || name != &new.name
        || icon != &new.icon
        || parent != &new.parent
        || *position != new.position
        || properties != &new.properties
        || views != &new.views
        || parents != &new.tracking.parents
        || layout != &new.tracking.layout
    {
        return false;
    }
    let mut valid = true;
    records.differences(&new.records, |row, before, after| {
        valid = valid && matches!((before, after), (Some(_), Some(cells)) if validate_cells(doc, new, &row, cells).is_ok());
    });
    valid
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::{PropertyKind, Value};
    use crate::model::RichText;

    #[test]
    fn incremental_checks_keep_previous_snapshots_isolated() -> Result<()> {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let text = db.add_property("Description", PropertyKind::Text);
        let row = db.add_record(&mut w.pages, "First");
        let other = db.add_record(&mut w.pages, "Second");
        let id = db.id;
        w.collections.insert(id, db);
        let base = ValidatedWorkspace::check(Arc::new(w.clone()), None)?;
        let original = base.snapshot();
        assert!(w.pages.shares_index(&original.pages));
        let page = w.pages.get_mut(&row).unwrap();
        page.title = "Revised".into();
        page.blocks[0].text = RichText::from_plain("Update");
        w.collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&row)
            .unwrap()
            .insert(text, Value::Text("Updated".into()));
        assert!(content_only(original, &w));
        assert!(std::ptr::eq(&w.pages[&other], &original.pages[&other]));
        assert!(std::ptr::eq(
            &w.collections[&id].records[&other],
            &original.collections[&id].records[&other]
        ));
        assert_eq!(original.pages[&row].title, "First");
        assert!(original.collections[&id].records[&row].is_empty());
        let checked = ValidatedWorkspace::check(Arc::new(w.clone()), Some(&base))?;
        let mut invalid = w.clone();
        invalid
            .collections
            .get_mut(&id)
            .unwrap()
            .records
            .get_mut(&row)
            .unwrap()
            .insert(text, Value::Number(1.));
        assert!(ValidatedWorkspace::check(Arc::new(invalid), Some(&checked)).is_err());
        let mut invalid = w.clone();
        invalid.pages.get_mut(&row).unwrap().blocks[0].id = w.pages[&other].blocks[0].id;
        assert!(ValidatedWorkspace::check(Arc::new(invalid), Some(&checked)).is_err());
        let mut invalid = w.clone();
        let mut duplicate = Collection::new("Other database");
        duplicate.records.insert(row, BTreeMap::new());
        invalid.collections.insert(duplicate.id, duplicate);
        assert!(ValidatedWorkspace::check(Arc::new(invalid), Some(&checked)).is_err());
        w.pages.remove(&other);
        assert!(ValidatedWorkspace::check(Arc::new(w), Some(&checked)).is_err());
        Ok(())
    }
}
