use super::*;
use anyhow::{Context, ensure};

/// Saved independently for every grouping property of a board. Card order is
/// shared by its lanes so a record can move without acquiring a second rank.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct BoardOrder {
    groups: Vec<Option<Id>>,
    cards: Vec<Id>,
    manual: bool,
}

impl View {
    /// The same pair identifies a card's home during rendering and when
    /// validating a drop. Both dimensions have an unassigned bucket.
    pub fn board_slot(&self, cells: &BTreeMap<Id, Value>) -> (Option<Id>, Option<Id>) {
        let choice = |id: Option<Id>| match cells.get(&id?) {
            Some(Value::Select(option)) => Some(*option),
            _ => None,
        };
        (choice(self.group_by), choice(self.subgroup_by))
    }

    pub fn set_board_slot(&self, cells: &mut BTreeMap<Id, Value>, slot: (Option<Id>, Option<Id>)) {
        for (property, value) in [(self.group_by, slot.0), (self.subgroup_by, slot.1)] {
            if let Some(id) = property {
                if let Some(choice) = value {
                    cells.insert(id, Value::Select(choice));
                } else {
                    cells.remove(&id);
                }
            }
        }
    }

    pub(crate) fn forget_cards(&mut self, removed: &BTreeSet<Id>) {
        if let Some(orders) = &mut self.board_orders {
            for order in orders.values_mut() {
                order.cards.retain(|card| !removed.contains(card));
            }
        }
    }

    pub(crate) fn remap_board_orders(
        &mut self,
        map: impl Fn(Id) -> Id,
        records: &SharedMap<BTreeMap<Id, Value>>,
    ) {
        if let Some(orders) = &mut self.board_orders {
            *orders = std::mem::take(orders)
                .into_iter()
                .map(|(property, mut order)| {
                    for group in order.groups.iter_mut().flatten() {
                        *group = map(*group);
                    }
                    order.cards.retain(|id| records.contains_key(id));
                    for card in &mut order.cards {
                        *card = map(*card);
                    }
                    order.manual &= !records.is_empty();
                    (map(property), order)
                })
                .collect();
        }
    }

    fn board_order(&self) -> Option<&BoardOrder> {
        self.board_orders.as_ref()?.get(&self.group_by?)
    }

    fn order_mut(&mut self, property: Id) -> &mut BoardOrder {
        self.board_orders
            .get_or_insert_default()
            .entry(property)
            .or_default()
    }

    pub fn manual_order(&self) -> bool {
        self.layout == Layout::Board && self.board_order().is_some_and(|o| o.manual)
    }

    pub fn set_manual_order(&mut self, enabled: bool) {
        if self.layout == Layout::Board
            && let Some(property) = self.group_by
            && self.manual_order() != enabled
        {
            self.order_mut(property).manual = enabled;
        }
    }

    /// Place the visible, previously ordered cards first. Only the remaining
    /// suffix (including newly added records) needs the regular sort.
    pub(super) fn place_board_cards(&self, rows: &mut Vec<Id>) -> usize {
        let Some(order) = self.board_order() else {
            return 0;
        };
        if self.layout != Layout::Board || !order.manual || order.cards.is_empty() {
            return 0;
        }
        let mut unplaced: BTreeSet<_> = rows.drain(..).collect();
        rows.extend(order.cards.iter().copied().filter(|id| unplaced.remove(id)));
        let placed = rows.len();
        rows.extend(unplaced);
        placed
    }

    /// None denotes the unassigned lane, which can move like any other lane.
    pub fn board_groups(&self, options: &[Choice]) -> Vec<Option<Id>> {
        let mut groups = self
            .board_order()
            .map_or_else(Vec::new, |o| o.groups.clone());
        let placed: BTreeSet<_> = groups.iter().copied().collect();
        groups.extend(
            options
                .iter()
                .map(|o| Some(o.id))
                .chain([None])
                .filter(|id| !placed.contains(id)),
        );
        groups
    }

    pub(super) fn validate_board_orders(&self, db: &Collection) -> anyhow::Result<()> {
        let Some(orders) = &self.board_orders else {
            return Ok(());
        };
        for (&id, order) in orders {
            let property = db
                .property(id)
                .filter(|p| p.kind == PropertyKind::Select)
                .context("Invalid board order property")?;
            let mut groups = BTreeSet::new();
            ensure!(
                order.groups.iter().all(|&group| {
                    groups.insert(group)
                        && group.is_none_or(|id| property.options.iter().any(|o| o.id == id))
                }),
                "Unknown or duplicate board group"
            );
            let mut cards = BTreeSet::new();
            ensure!(
                order
                    .cards
                    .iter()
                    .all(|id| db.records.contains_key(id) && cards.insert(id)),
                "Unknown or duplicate board card"
            );
        }
        Ok(())
    }
}

impl Collection {
    fn board_property(&self, view: Id) -> Option<(usize, &Property)> {
        let index = self
            .views
            .iter()
            .position(|v| v.id == view && v.layout == Layout::Board)?;
        let property = self.property(self.views[index].group_by?)?;
        (property.kind == PropertyKind::Select).then_some((index, property))
    }

    /// Some(None) targets the slot before No value. None targets the end.
    pub fn move_board_group(
        &mut self,
        view: Id,
        group: Option<Id>,
        before: Option<Option<Id>>,
    ) -> bool {
        let Some((index, property)) = self.board_property(view) else {
            return false;
        };
        let mut groups = self.views[index].board_groups(&property.options);
        if !move_before(&mut groups, group, before) {
            return false;
        }
        let property = property.id;
        self.views[index].order_mut(property).groups = groups;
        true
    }

    /// Use the displayed order as the starting point for the first drag. Once
    /// in manual mode, keep ranks for cards hidden by a filter, search or trash.
    pub fn move_board_card(
        &mut self,
        view: Id,
        visible: &[Id],
        page: Id,
        destination: Option<Id>,
        before: Option<Id>,
    ) -> bool {
        let Some(current) = self.views.iter().find(|v| v.id == view) else {
            return false;
        };
        let subgroup = self
            .records
            .get(&page)
            .and_then(|cells| current.board_slot(cells).1);
        self.move_board_card_to(view, visible, page, (destination, subgroup), before)
    }

    pub fn move_board_card_to(
        &mut self,
        view: Id,
        visible: &[Id],
        page: Id,
        destination: (Option<Id>, Option<Id>),
        before: Option<Id>,
    ) -> bool {
        let Some((index, property)) = self.board_property(view) else {
            return false;
        };
        let property_id = property.id;
        let saved = &self.views[index];
        let valid = |p: &Property, choice: Option<Id>| {
            choice.is_none_or(|id| p.options.iter().any(|option| option.id == id))
        };
        if let Some(id) = saved.subgroup_by {
            if id == property_id
                || !self
                    .property(id)
                    .is_some_and(|p| p.kind == PropertyKind::Select && valid(p, destination.1))
            {
                return false;
            }
        } else if destination.1.is_some() {
            return false;
        }
        let group = |id: &Id| saved.board_slot(&self.records[id]);
        let mut seen = BTreeSet::new();
        if !valid(property, destination.0)
            || !visible
                .iter()
                .all(|&id| self.records.contains_key(&id) && seen.insert(id))
            || !seen.contains(&page)
            || before
                .is_some_and(|id| id == page || !seen.contains(&id) || group(&id) != destination)
        {
            return false;
        }
        if group(&page) == destination {
            let next = visible
                .iter()
                .copied()
                .skip_while(|&id| id != page)
                .skip(1)
                .find(|id| group(id) == destination);
            if next == before {
                return false;
            }
        }
        // Rank only cards in the destination. Ranking a partial search result
        // across the whole board would also reorder the other lanes on clear.
        let lane: Vec<_> = visible
            .iter()
            .copied()
            .filter(|id| *id == page || group(id) == destination)
            .collect();
        let order = self.views[index].order_mut(property_id);
        if !order.manual {
            order.cards.clear();
            order.manual = true;
        }
        let placed: BTreeSet<_> = order.cards.iter().copied().collect();
        order
            .cards
            .extend(lane.into_iter().filter(|id| !placed.contains(id)));
        move_before(&mut order.cards, page, before);
        let cells = self.records.get_mut(&page).unwrap();
        self.views[index].set_board_slot(cells, destination);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;

    #[test]
    fn subgroup_drop_validates_both_axes_and_keeps_unrelated_cards_in_order() {
        let mut db = Collection::new("Board");
        let mut pages = SharedMap::default();
        let [a, b, c, d] = ["A", "B", "C", "D"].map(|name| db.add_record(&mut pages, name));
        let priority = db.add_property("Priority", PropertyKind::Select);
        db.properties[1].options = vec![Choice::new("High"), Choice::new("Low")];
        let high = Some(db.properties[1].options[0].id);
        let low = Some(db.properties[1].options[1].id);
        let done = Some(db.properties[0].options[2].id);
        db.views[1].subgroup_by = Some(priority);
        let view = db.views[1].clone();
        let slot = (done, high);
        for id in [a, c] {
            view.set_board_slot(db.records.get_mut(&id).unwrap(), slot);
        }
        let rows = |db: &Collection| db.rows(&pages, &db.views[1], &ComputedValues::default());
        let saved = db.clone();
        assert!(!db.move_board_card_to(view.id, &rows(&db), a, (done, done), None));
        assert!(!db.move_board_card_to(view.id, &rows(&db), b, slot, Some(d)));
        assert_eq!(db, saved);
        assert!(db.move_board_card_to(view.id, &rows(&db), c, slot, Some(a)));
        assert_eq!(rows(&db), [c, a, b, d]);
        assert!(db.move_board_card_to(view.id, &rows(&db), b, slot, Some(a)));
        assert_eq!(rows(&db), [c, b, a, d]);
        assert_eq!(view.board_slot(&db.records[&b]), slot);
        assert!(db.move_board_card_to(view.id, &rows(&db), b, (done, low), None));
        assert_eq!(view.board_slot(&db.records[&b]), (done, low));
        assert!(db.move_board_card_to(view.id, &rows(&db), b, (None, None), Some(d)));
        assert_eq!(view.board_slot(&db.records[&b]), (None, None));
        assert_eq!(rows(&db), [c, a, b, d]);
        assert_eq!(db.records, saved.records);
        assert_eq!(db.views[0], saved.views[0]);
    }

    #[test]
    fn dragging_changes_only_this_board_and_sort_can_be_restored() {
        let mut db = Collection::new("Projects");
        let mut pages = SharedMap::default();
        let [a, b, c] = ["A", "B", "C"].map(|name| db.add_record(&mut pages, name));
        let board = db.views[1].id;
        db.add_view("Another board", Layout::Board);
        let rows =
            |db: &Collection, index| db.rows(&pages, &db.views[index], &ComputedValues::default());
        let original = db.clone();
        assert!(!db.move_board_card(board, &[a, b, c], a, None, Some(b)));
        assert!(!db.move_board_card(board, &[a, b, c], b, None, Some(b)));
        assert!(!db.move_board_card(board, &[a, b, c], c, None, None));
        assert!(!db.move_board_card(board, &[a, b, c], c, Some(new_id()), None));
        assert!(!db.move_board_card(board, &[a, b, c], a, None, Some(new_id())));
        assert_eq!(db, original);

        assert!(db.move_board_card(board, &rows(&db, 1), c, None, Some(a)));
        assert_eq!(rows(&db, 1), [c, a, b]);
        assert!(db.move_board_card(board, &rows(&db, 1), a, None, None));
        assert_eq!(rows(&db, 1), [c, b, a]);
        assert_eq!(rows(&db, 0), [a, b, c]);
        assert_eq!(rows(&db, 2), [a, b, c]);
        assert_eq!(db.records, original.records);
        assert!(db.views[1].manual_order());
        db.views[1].set_manual_order(false);
        assert_eq!(rows(&db, 1), [a, b, c]);
        db.views[1].set_manual_order(true);
        assert_eq!(rows(&db, 1), [c, b, a]);
        db.views[1].layout = Layout::List;
        assert_eq!(rows(&db, 1), [a, b, c]);
    }

    #[test]
    fn hidden_cards_keep_their_order_and_unplaced_cards_are_appended() {
        let mut db = Collection::new("Projects");
        let mut pages = SharedMap::default();
        let [a, b, c, d] = ["A", "B", "C", "D"].map(|name| db.add_record(&mut pages, name));
        let board = db.views[1].id;
        assert!(db.move_board_card(board, &[a, b, c, d], d, None, Some(a)));
        assert!(db.move_board_card(board, &[a, c], c, None, Some(a)));
        let new = db.add_record(&mut pages, "0");
        assert_eq!(
            db.rows(&pages, &db.views[1], &ComputedValues::default()),
            [d, c, a, b, new]
        );
        assert!(db.move_board_card(board, &[d, c, new], new, None, Some(c)));
        assert_eq!(
            db.rows(&pages, &db.views[1], &ComputedValues::default()),
            [d, new, c, a, b]
        );
    }

    #[test]
    fn dragging_filtered_results_does_not_rank_cards_in_another_lane() {
        let mut db = Collection::new("Projects");
        let mut pages = SharedMap::default();
        let [a, b, c, d] = ["A", "B", "C", "D"].map(|name| db.add_record(&mut pages, name));
        let board = db.views[1].id;
        let status = db.properties[0].id;
        let done = db.properties[0].options[2].id;
        for id in [a, d] {
            db.records
                .get_mut(&id)
                .unwrap()
                .insert(status, Value::Select(done));
        }
        assert!(db.move_board_card(board, &[b, c, d], c, None, Some(b)));
        assert_eq!(
            db.rows(&pages, &db.views[1], &ComputedValues::default()),
            [c, b, a, d]
        );
    }

    #[test]
    fn moving_cards_and_lanes_survives_reopening() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("board.sqlite3");
        let (mut store, mut workspace, _) = Store::open(&path)?;
        let empty = workspace.clone();
        let mut db = Collection::new("Projects");
        let board = db.views[1].id;
        let property = db.properties[0].id;
        let options = db.properties[0].options.clone();
        let todo = Some(options[0].id);
        let done = Some(options[2].id);
        let [a, b, c] = ["A", "B", "C"].map(|name| db.add_record(&mut workspace.pages, name));
        assert!(!db.move_board_group(board, done, Some(None)));
        assert!(db.move_board_group(board, None, Some(todo)));
        assert!(db.move_board_group(board, done, Some(None)));
        assert!(!db.views[1].manual_order());
        assert_eq!(db.properties[0].options, options);
        assert!(db.move_board_card(board, &[a, b, c], b, done, None));
        assert!(!db.move_board_card(board, &[b, a, c], a, todo, Some(b)));
        assert!(db.move_board_card(board, &[b, a, c], c, done, Some(b)));
        assert!(db.move_board_card(board, &[c, b, a], b, None, Some(a)));
        assert!(!db.records[&b].contains_key(&property));
        assert_eq!(db.records[&c][&property], Value::Select(options[2].id));
        let id = db.id;
        workspace.collections.insert(id, db);
        store.save(&empty, &workspace, None)?;
        drop(store);
        let (_, reopened, _) = Store::open(&path)?;
        assert_eq!(reopened, workspace);
        let db = &reopened.collections[&id];
        assert_eq!(
            db.views[1].board_groups(&options),
            [done, None, todo, Some(options[1].id)]
        );
        assert_eq!(
            db.rows(&reopened.pages, &db.views[1], &ComputedValues::default()),
            [c, b, a]
        );
        Ok(())
    }

    #[test]
    fn group_order_tracks_choice_ids_and_is_scoped_to_the_grouping_property() {
        let mut db = Collection::new("Projects");
        let board = db.views[1].id;
        let status = db.properties[0].id;
        let alternate = db.add_property("Priority", PropertyKind::Select);
        let first = Some(db.properties[0].options[0].id);
        assert!(db.move_board_group(board, first, None));
        db.properties[0].options[0].name = "Waiting".into();
        db.properties[0].options.push(Choice::new("Review"));
        let options = &db.properties[0].options;
        let groups = db.views[1].board_groups(options);
        assert_eq!(
            groups,
            [
                Some(options[1].id),
                Some(options[2].id),
                None,
                first,
                Some(options[3].id)
            ]
        );
        db.views[1].group_by = Some(alternate);
        assert_eq!(db.views[1].board_groups(&[]), [None]);
        db.views[1].group_by = Some(status);
        assert_eq!(db.views[1].board_groups(options), groups);
        db.views[1].order_mut(status).groups.push(None);
        assert!(db.views[1].validate_board_orders(&db).is_err());
    }
}
