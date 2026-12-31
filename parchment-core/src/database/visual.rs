//! Per-view presentation preferences. Dependencies are regular
//! same-collection relations, stored on the record that needs the prerequisite.
use super::{Calculation, Id, Layout, Property, PropertyKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Chart {
    #[default]
    Bars,
    Line,
    Pie,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visual {
    pub chart: Chart,
    pub measure: Option<(Id, Calculation)>,
    pub axis_date: Option<Id>,
    pub dependency: Option<Id>,
    pub pivot_rows: Option<Id>,
    pub pivot_columns: Option<Id>,
    pub heat_year: Option<i32>,
    pub form_require_name: bool,
    pub form_open_record: bool,
}

impl Visual {
    pub fn for_layout(layout: Layout, fields: &[Property]) -> Self {
        let mut options = Self::default();
        if layout == Layout::Pivot {
            let mut candidates = fields
                .iter()
                .filter(|p| {
                    !p.archived
                        && matches!(
                            p.kind,
                            PropertyKind::Select | PropertyKind::Checkbox | PropertyKind::Date
                        )
                })
                .map(|p| p.id);
            options.pivot_rows = candidates.next();
            options.pivot_columns = candidates.next();
        }
        if layout == Layout::Heatmap {
            options.axis_date = fields
                .iter()
                .find(|p| {
                    !p.archived
                        && matches!(
                            p.result_kind(fields),
                            PropertyKind::Date | PropertyKind::Created | PropertyKind::Edited
                        )
                })
                .map(|p| p.id);
        }
        options
    }

    pub(crate) fn remap(&mut self, map: impl Fn(Id) -> Id + Copy) {
        self.measure = self.measure.map(|(id, operation)| (map(id), operation));
        self.axis_date = self.axis_date.map(map);
        self.dependency = self.dependency.map(map);
        self.pivot_rows = self.pivot_rows.map(map);
        self.pivot_columns = self.pivot_columns.map(map);
    }

    pub(crate) fn forget(&mut self, id: Id) {
        self.measure = self.measure.filter(|(field, _)| *field != id);
        self.axis_date = self.axis_date.filter(|field| *field != id);
        self.dependency = self.dependency.filter(|field| *field != id);
        self.pivot_rows = self.pivot_rows.filter(|field| *field != id);
        self.pivot_columns = self.pivot_columns.filter(|field| *field != id);
    }
}

#[test]
fn visual_settings_remap_with_fields_and_clear_independently() {
    let [amount, date, dependency, copied] = std::array::from_fn(|_| crate::model::new_id());
    let mut options = Visual {
        chart: Chart::Line,
        measure: Some((amount, Calculation::Sum)),
        axis_date: Some(date),
        dependency: Some(dependency),
        pivot_rows: Some(amount),
        pivot_columns: Some(date),
        ..Default::default()
    };
    options.remap(|id| if id == amount { copied } else { id });
    options.forget(date);
    assert_eq!(options.pivot_rows, Some(copied));
    assert_eq!(options.pivot_columns, None);
    assert_eq!(options.axis_date, None);
    assert_eq!(options.dependency, Some(dependency));
    assert_eq!(options.measure, Some((copied, Calculation::Sum)));
    assert_eq!(
        serde_json::from_str::<Visual>(&serde_json::to_string(&options).unwrap()).unwrap(),
        options
    );
    options.forget(copied);
    options.forget(dependency);
    assert_eq!(
        options,
        Visual {
            chart: Chart::Line,
            ..Default::default()
        }
    );
}
