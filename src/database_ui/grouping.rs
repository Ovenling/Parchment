//! A layout has both visual lines (including group headers) and editable
//! records. Spreadsheet operations only ever see the expanded records.
use super::*;
use egui::{Rect, Sense, vec2};

pub(super) struct Groups {
    changed: std::cell::Cell<bool>,
    pub ids: Vec<Id>,
    pub lines: Vec<Option<usize>>,
    pub offsets: Vec<usize>,
    headers: BTreeMap<usize, Header>,
    property: Option<Id>,
    branches: BTreeMap<Id, Branch>,
}

struct Branch {
    depth: usize,
    toggle: Option<(egui::Id, bool)>,
}

struct Header {
    key: egui::Id,
    choice: Option<Choice>,
    count: usize,
    collapsed: bool,
}

impl Groups {
    pub(super) fn changed(&self) -> bool {
        self.changed.get()
    }
    pub fn header_lines(&self) -> impl Iterator<Item = usize> + '_ {
        self.headers.keys().copied()
    }
    pub fn new(ui: &Ui, db: &Collection, view: &View, ids: &[Id]) -> Option<Self> {
        let field = view
            .section_by
            .and_then(|id| db.property(id))
            .filter(|p| !p.archived && p.kind == PropertyKind::Select);
        let mut result = Self {
            changed: Default::default(),
            ids: vec![],
            lines: vec![],
            offsets: vec![],
            headers: BTreeMap::new(),
            property: field.map(|p| p.id),
            branches: BTreeMap::new(),
        };
        let Some(field) = field else {
            if db.tracking.parents.is_empty() {
                return None;
            }
            result.append_branch(ui, db, view, ids);
            return Some(result);
        };
        let mut buckets: BTreeMap<Option<Id>, Vec<Id>> = BTreeMap::new();
        for id in ids {
            let option = match db.records[id].get(&field.id) {
                Some(Value::Select(id)) => Some(*id),
                _ => None,
            };
            buckets.entry(option).or_default().push(*id);
        }
        for choice in field.options.iter().map(Some).chain([None]) {
            let id = choice.map(|c| c.id);
            let key = ui.make_persistent_id(("group", view.id, field.id, id));
            let collapsed = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
            let bucket = buckets.remove(&id).unwrap_or_default();
            result.headers.insert(
                result.lines.len(),
                Header {
                    key,
                    choice: choice.cloned(),
                    count: bucket.len(),
                    collapsed,
                },
            );
            result.lines.push(None);
            if !collapsed {
                result.append_branch(ui, db, view, &bucket);
            }
        }
        Some(result)
    }

    pub fn sectioned(&self) -> bool {
        self.property.is_some()
    }

    // Sort siblings using the view's existing sort order. If filters or grouping
    // separate a record from its parent, the matching child becomes a root here.
    fn append_branch(&mut self, ui: &Ui, db: &Collection, view: &View, ids: &[Id]) {
        if db.tracking.parents.is_empty() {
            for &id in ids {
                self.offsets.push(self.lines.len());
                self.lines.push(Some(self.ids.len()));
                self.ids.push(id);
            }
            return;
        }
        let visible: std::collections::BTreeSet<Id> = ids.iter().copied().collect();
        let mut children = BTreeMap::<Id, Vec<Id>>::new();
        let mut pending = vec![];
        for &id in ids.iter().rev() {
            if let Some(parent) = db.tracking.parents.get(&id).filter(|p| visible.contains(p)) {
                children.entry(*parent).or_default().push(id);
            } else {
                pending.push((id, 0));
            }
        }
        while let Some((row, depth)) = pending.pop() {
            self.offsets.push(self.lines.len());
            self.lines.push(Some(self.ids.len()));
            self.ids.push(row);
            let toggle = children.get(&row).map(|children| {
                let key = ui.make_persistent_id(("sub-items", view.id, row));
                let closed = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
                if !closed {
                    pending.extend(children.iter().map(|id| (*id, depth + 1)));
                }
                (key, closed)
            });
            if depth > 0 || toggle.is_some() {
                self.branches.insert(row, Branch { depth, toggle });
            }
        }
    }

    pub fn prefix(&self, ui: &mut Ui, id: Id) {
        let Some(branch) = self.branches.get(&id) else {
            return;
        };
        let indent = (branch.depth as f32 * 17.).min((ui.available_width() - 64.).max(0.));
        ui.add_space(indent);
        if let Some((key, closed)) = branch.toggle {
            let (slot, _) = ui.allocate_exact_size(vec2(19., 26.), Sense::hover());
            let response = ui
                .interact(slot, key.with("toggle"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if closed {
                    "Expand sub-items"
                } else {
                    "Collapse sub-items"
                });
            if response.clicked() {
                self.changed.set(true);
                ui.data_mut(|d| d.insert_temp(key, !closed));
                ui.ctx().request_repaint();
            }
            theme::icon(
                ui,
                if closed {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronDown
                },
                15.,
            )
            .tint(if response.hovered() {
                theme::palette().ink
            } else {
                theme::palette().muted
            })
            .paint_at(ui, Rect::from_center_size(slot.center(), vec2(15., 15.)));
        } else {
            ui.add(
                theme::icon(ui, Icon::Glyph("corner-down-right"), 14.).tint(theme::palette().muted),
            );
        }
    }

    pub fn header(&self, ui: &mut Ui, line: usize, width: f32, height: f32) -> Option<Option<Id>> {
        let header = &self.headers[&line];
        let id = header.choice.as_ref().map(|c| c.id);
        let name = header
            .choice
            .as_ref()
            .map_or("No value", |c| c.name.as_str());
        let (color, fill) = choice_colors(header.choice.as_ref());
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let visible = rect.intersect(ui.clip_rect());
        let start = egui::pos2(visible.left() + 5., rect.center().y);
        let add = Rect::from_center_size(
            egui::pos2(visible.right() - 18., rect.center().y),
            vec2(26., 26.),
        );
        let mut area = Rect::from_min_max(
            start - vec2(0., 14.),
            egui::pos2(add.left() - 4., start.y + 14.),
        );
        if !area.is_positive() {
            return None;
        }
        let toggle = ui
            .interact(area, header.key.with("toggle"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(name);
        if toggle.clicked() {
            self.changed.set(true);
            ui.data_mut(|d| d.insert_temp(header.key, !header.collapsed));
            ui.ctx().request_repaint();
        }
        let arrow = if header.collapsed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        };
        theme::icon(ui, arrow, 15.)
            .tint(if toggle.hovered() {
                theme::palette().ink
            } else {
                theme::palette().muted
            })
            .paint_at(
                ui,
                Rect::from_center_size(start + vec2(9., 0.), vec2(15., 15.)),
            );
        area.min.x += 23.;
        let counter = ui.painter().layout_no_wrap(
            header.count.to_string(),
            egui::FontId::proportional(13.),
            theme::palette().muted,
        );
        let mut job =
            egui::text::LayoutJob::simple_singleline(name.into(), bold(13.), theme::palette().ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(
            (area.width() - counter.size().x - 42.).max(12.),
        );
        let text = ui.painter().layout_job(job);
        let pill = Rect::from_min_size(
            area.left_center() - vec2(0., 11.),
            vec2(text.size().x + 28., 22.),
        );
        ui.painter().rect_filled(pill, 6, fill);
        ui.painter()
            .circle_filled(pill.left_center() + vec2(10., 0.), 4., color);
        ui.painter().galley(
            pill.left_center() + vec2(19., -text.size().y / 2.),
            text,
            theme::palette().ink,
        );
        ui.painter().galley(
            pill.right_center() + vec2(8., -counter.size().y / 2.),
            counter,
            theme::palette().muted,
        );
        let button = ui
            .interact(add, header.key.with("add"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("Add record to {name}"));
        if button.hovered() {
            ui.painter().rect_filled(add, 5, theme::palette().hover);
        }
        theme::icon(ui, Icon::Plus, 15.)
            .tint(theme::palette().muted)
            .paint_at(ui, add.shrink(5.));
        if button.clicked() {
            self.changed.set(true);
            ui.data_mut(|d| d.remove::<bool>(header.key));
            return Some(id);
        }
        None
    }

    pub fn create(
        &self,
        db: &mut Collection,
        pages: &mut SharedMap<Page>,
        view: &View,
        choice: Option<Id>,
    ) -> Id {
        let id = db.add_record_in_view(pages, view);
        store_value(
            db.records.get_mut(&id).unwrap(),
            self.property
                .expect("only a section header can add a grouped record"),
            choice.map(Value::Select),
        );
        id
    }
}

#[test]
fn sections_keep_sort_order_exclude_folded_records_and_add_to_the_chosen_option() {
    let ctx = egui::Context::default();
    let mut db = Collection::new("Work");
    let mut pages = SharedMap::default();
    let status = db.properties[0].id;
    let mut view = db.views[0].clone();
    view.section_by = Some(status);
    let done = db.properties[0].options[2].id;
    let todo = db.properties[0].options[0].id;
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|t| db.add_record(&mut pages, t));
    for (id, choice) in [(a, done), (b, todo), (c, done)] {
        db.records
            .get_mut(&id)
            .unwrap()
            .insert(status, Value::Select(choice));
    }
    ctx.run_ui(Default::default(), |ui| {
        let rows = [d, c, b, a];
        let groups = Groups::new(ui, &db, &view, &rows).unwrap();
        assert_eq!(groups.ids, [b, c, a, d]);
        assert_eq!(groups.offsets, [1, 4, 5, 7]);
        let key = groups.headers[&3].key;
        let mut geometry = Geometry::default();
        let cached = geometry.grouped(ui, &db, &view, &rows).0.unwrap();
        assert_eq!(cached.ids, groups.ids);
        ui.data_mut(|d| d.insert_temp(key, true));
        cached.changed.set(true);
        let groups = geometry.grouped(ui, &db, &view, &rows).0.unwrap();
        assert_eq!(groups.ids, [b, d]);
        let added = groups.create(&mut db, &mut pages, &view, Some(done));
        assert_eq!(db.records[&added][&status], Value::Select(done));
        ui.data_mut(|d| d.remove::<bool>(key));
    })
    .drop_without_applying_deltas();
}

#[test]
fn hierarchy_preserves_sorted_siblings_and_promotes_matches_without_parents() {
    let mut db = Collection::new("Checklist");
    let mut pages = SharedMap::default();
    let [parent, a, b, c, other] =
        ["P", "a", "b", "c", "Q"].map(|name| db.add_record(&mut pages, name));
    assert!(db.set_parent_record(a, Some(parent)));
    assert!(db.set_parent_record(b, Some(parent)));
    assert!(db.set_parent_record(c, Some(b)));
    assert!(!db.set_parent_record(parent, Some(c)));
    let ctx = egui::Context::default();
    ctx.run_ui(Default::default(), |ui| {
        let view = &db.views[0];
        let rows = [c, b, other, parent, a];
        let g = Groups::new(ui, &db, view, &rows).unwrap();
        assert_eq!(g.ids, [other, parent, b, c, a]);
        assert_eq!(g.branches[&c].depth, 2);
        let key = g.branches[&parent].toggle.unwrap().0;
        ui.data_mut(|d| d.insert_temp(key, true));
        assert_eq!(
            Groups::new(ui, &db, view, &rows).unwrap().ids,
            [other, parent]
        );
        let filtered = Groups::new(ui, &db, view, &[a, c, b]).unwrap();
        assert_eq!(filtered.ids, [a, b, c]);
        assert_eq!(filtered.branches[&c].depth, 1);
    })
    .drop_without_applying_deltas();
}
