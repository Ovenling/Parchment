//! Sidebar ordering is shared by pages and databases. The order of content
//! blocks inside a page is independent of the sidebar's display order.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPosition {
    Before(Id),
    Inside(Id),
    After(Id),
    Root,
}

struct Move {
    parent: Option<Id>,
    siblings: Vec<Id>,
}

impl Workspace {
    /// Plan against the displayed sibling order, including the title/ID
    /// tiebreakers used when several items share the same stored position.
    fn plan_move(&self, source: Id, target: DropPosition) -> Option<Move> {
        if self.pages.get(&source).is_some_and(|page| page.locked) {
            return None;
        }
        let mut parents = self.page_parents();
        let records: BTreeSet<_> = self
            .collections
            .values()
            .flat_map(|db| db.records.keys().copied())
            .collect();
        let hidden = self.hidden_pages();
        for db in self.collections.values() {
            // The sidebar shows a database at root when its owner isn't
            // available as a folder. Keep this distinction from its saved owner.
            if self.pages.contains_key(&db.id) {
                return None;
            }
            if let Some(parent) = db
                .parent
                .filter(|id| !hidden.contains(id) && !records.contains(id))
            {
                parents.insert(db.id, parent);
            }
        }
        let owner = |id: Id| parents.get(&id).copied();
        let page_visible = |id: Id| {
            self.pages.contains_key(&id) && !hidden.contains(&id) && !records.contains(&id)
        };
        let valid_item = |id: Id| {
            page_visible(id)
                || (self.collections.contains_key(&id)
                    && !self.library.trashed_databases.contains(&id))
        };
        let valid_branch = |mut parent: Option<Id>| {
            let mut seen = BTreeSet::from([source]);
            while let Some(id) = parent {
                if !page_visible(id) || !seen.insert(id) {
                    return false;
                }
                parent = owner(id);
            }
            true
        };
        if !valid_item(source) || !valid_branch(owner(source)) {
            return None;
        }
        let parent = match target {
            DropPosition::Root => None,
            DropPosition::Inside(id) => Some(id),
            DropPosition::Before(id) | DropPosition::After(id) => {
                if id == source || !valid_item(id) {
                    return None;
                }
                owner(id)
            }
        };
        if !valid_branch(parent) {
            return None;
        }

        let pages = self
            .pages
            .values()
            .filter(|p| owner(p.id) == parent && page_visible(p.id))
            .map(|p| (p.position, p.display_title().to_lowercase(), p.id));
        let databases = self
            .collections
            .values()
            .filter(|db| owner(db.id) == parent && valid_item(db.id))
            .map(|db| {
                let name = if db.name.trim().is_empty() {
                    "Untitled database"
                } else {
                    &db.name
                };
                (db.position, name.to_lowercase(), db.id)
            });
        let mut items = pages.chain(databases).collect::<Vec<_>>();
        items.sort_unstable();
        let mut siblings: Vec<_> = items.into_iter().map(|(_, _, id)| id).collect();
        let original = siblings.iter().position(|&id| id == source);
        if let Some(index) = original {
            siblings.remove(index);
        }
        let slot = match target {
            DropPosition::Before(id) | DropPosition::After(id) => {
                let index = siblings.iter().position(|&item| item == id)?;
                index + usize::from(matches!(target, DropPosition::After(_)))
            }
            DropPosition::Inside(_) | DropPosition::Root => siblings.len(),
        };
        let old_parent = self
            .collections
            .get(&source)
            .map_or_else(|| owner(source), |db| db.parent);
        if old_parent != parent && self.pages.contains_key(&source) && !self.can_detach(source) {
            return None;
        }
        if old_parent == parent && original == Some(slot) {
            return None;
        }
        siblings.insert(slot, source);
        Some(Move { parent, siblings })
    }

    pub fn can_move_item(&self, source: Id, target: DropPosition) -> bool {
        self.plan_move(source, target).is_some()
    }

    pub fn move_item(&mut self, source: Id, target: DropPosition) -> bool {
        let Some(plan) = self.plan_move(source, target) else {
            return false;
        };
        if let Some(db) = self.collections.get_mut(&source) {
            db.parent = plan.parent;
        } else {
            self.set_parent(source, plan.parent);
        }
        // The old siblings retain their relative order without any edits.
        // Compact only the destination, avoiding arithmetic on old positions.
        for (position, id) in plan.siblings.into_iter().enumerate() {
            if let Some(page) = self.pages.get_mut(&id) {
                page.position = position as i64;
            } else {
                self.collections.get_mut(&id).unwrap().position = position as i64;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;
    use DropPosition::*;

    fn database(workspace: &mut Workspace, title: &str, parent: Option<Id>) -> Id {
        let mut db = Collection::new(title);
        let id = db.id;
        db.parent = parent;
        workspace.collections.insert(id, db);
        id
    }

    fn assert_order(workspace: &Workspace, items: &[Id]) {
        for (i, id) in items.iter().enumerate() {
            let position = workspace
                .pages
                .get(id)
                .map_or_else(|| workspace.collections[id].position, |page| page.position);
            assert_eq!(position, i as i64);
        }
    }

    #[test]
    fn mixed_siblings_reorder_by_sidebar_position_title_and_id_without_touching_body() {
        let mut w = Workspace::default();
        let folder = w.add_page("Folder", None);
        let a = w.add_page("alpha", Some(folder));
        let b = database(&mut w, "Beta", Some(folder));
        let c = w.add_page("", Some(folder));
        let d = database(&mut w, "", Some(folder));
        let before = w.clone();
        for (item, drop) in [
            (a, Before(b)),
            (b, After(a)),
            (c, Before(d)),
            (d, Inside(folder)),
        ] {
            assert!(!w.can_move_item(item, drop));
            assert!(!w.move_item(item, drop));
        }
        assert_eq!(w, before);
        assert!(w.move_item(d, Before(a)));
        assert_order(&w, &[d, a, b, c]);
        assert!(w.move_item(a, After(c)));
        assert_order(&w, &[d, b, c, a]);
        assert!(w.move_item(d, Inside(folder)));
        assert_order(&w, &[b, c, a, d]);
        assert_eq!(w.pages[&folder], before.pages[&folder]);

        let one = w.add_page("Same", None);
        let two = database(&mut w, "SAME", None);
        let (first, last) = (one.min(two), one.max(two));
        assert!(!w.can_move_item(first, Before(last)));
        assert!(w.move_item(last, Before(first)));
        assert_order(&w, &[folder, last, first]);
    }

    #[test]
    fn reparenting_moves_the_subtree_without_inserting_links_and_survives_undo() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("order.sqlite3");
        let (mut store, empty, _) = Store::open(&file)?;
        let mut w = Workspace::default();
        let left = w.add_page("Left", None);
        let right = w.add_page("Right", None);
        let moved = w.add_page("Notebook", Some(left));
        let child = w.add_page("Chapter", Some(moved));
        let nested = database(&mut w, "References", Some(moved));
        let sibling = database(&mut w, "Tasks", Some(right));
        let db = w.collections.get_mut(&sibling).unwrap();
        db.position = i64::MAX;
        let record = db.add_record(&mut w.pages, "Buy paper");
        w.pages.get_mut(&record).unwrap().position = 73;
        let mut link = Block::of(BlockKind::ChildPage { page: moved });
        link.depth = 1;
        w.pages.get_mut(&left).unwrap().blocks.push(link);
        let before = w.clone();
        store.save(&empty, &before, Some(child))?;

        assert!(w.can_move_item(moved, Before(sibling)));
        assert_eq!(w, before);
        assert!(w.move_item(moved, Before(sibling)));
        assert_eq!(w.parent(moved), Some(right));
        assert_eq!(w.pages[&right].blocks, before.pages[&right].blocks);
        assert_eq!(w.pages[&left].blocks, before.pages[&left].blocks[..1]);
        assert_eq!(w.ancestors(child), [moved, right]);
        assert_eq!(w.collections[&nested], before.collections[&nested]);
        assert_order(&w, &[moved, sibling]);
        assert!(w.move_item(sibling, Inside(moved)));
        assert_eq!(w.collections[&sibling].parent, Some(moved));
        assert_order(&w, &[child, nested, sibling]);
        assert_eq!(w.pages[&record], before.pages[&record]);
        assert_eq!(
            w.collections[&sibling].views,
            before.collections[&sibling].views
        );
        store.save(&before, &w, Some(child))?;
        drop(store);
        let (mut store, saved, selected) = Store::open(&file)?;
        assert_eq!(saved, w);
        assert_eq!(selected, Some(child));
        store.save(&saved, &before, None)?;
        assert_eq!(Store::open(&file)?.1, before);

        assert!(w.move_item(moved, Root));
        assert_eq!(w.parent(moved), None);
        assert_eq!(w.ancestors(child), [moved]);
        assert_eq!(w.collections[&nested].parent, Some(moved));
        assert_order(&w, &[left, right, moved]);
        assert!(w.move_item(sibling, After(left)));
        assert_eq!(w.collections[&sibling].parent, None);
        assert_order(&w, &[left, sibling, right, moved]);
        assert!(w.move_item(left, Inside(right)));
        assert_eq!(w.parent(left), Some(right));
        assert_eq!(w.pages[&right].blocks, before.pages[&right].blocks);
        w.validate()
    }

    #[test]
    fn invalid_sources_hidden_records_and_cycles_never_modify_the_workspace() {
        let mut w = Workspace::default();
        let root = w.add_page("Root", None);
        let child = w.add_page("Child", Some(root));
        let nested = database(&mut w, "Nested", Some(child));
        let hidden = w.add_page("Trash", None);
        let hidden_child = w.add_page("Hidden", Some(hidden));
        w.pages.get_mut(&hidden).unwrap().trashed = true;
        let record = w
            .collections
            .get_mut(&nested)
            .unwrap()
            .add_record(&mut w.pages, "Record");
        let record_child = w.add_page("Inside a record", Some(record));
        let before = w.clone();
        for target in [
            Inside(root),
            Before(root),
            After(root),
            Inside(child),
            Before(child),
            After(nested),
            Inside(nested),
        ] {
            assert!(!w.can_move_item(root, target));
            assert!(!w.move_item(root, target));
        }
        for invalid in [new_id(), hidden, hidden_child, record, record_child] {
            assert!(!w.move_item(invalid, Root));
            for target in [Before(invalid), After(invalid), Inside(invalid)] {
                assert!(!w.can_move_item(nested, target));
                assert!(!w.move_item(nested, target));
            }
        }
        assert_eq!(w, before);
    }

    #[test]
    fn database_with_hidden_parent_is_a_root_sibling_until_explicitly_moved() {
        let mut w = Workspace::default();
        let hidden = w.add_page("Trash", None);
        let visible = w.add_page("Visible", None);
        let db = database(&mut w, "Database", Some(hidden));
        w.pages.get_mut(&hidden).unwrap().trashed = true;
        assert!(w.move_item(visible, Before(db)));
        assert_order(&w, &[visible, db]);
        assert_eq!(w.collections[&db].parent, Some(hidden));
        assert!(w.move_item(db, Root));
        assert_eq!(w.collections[&db].parent, None);
        assert!(!w.move_item(db, Root));
    }
}
