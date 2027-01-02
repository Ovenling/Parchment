use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::model::{Id, Page, SharedMap, Workspace, new_id};

mod board;
mod columns;
mod dates;
mod filters;
pub(crate) mod inverse;
mod metadata;
pub mod visual;
pub use dates::{CalendarPeriod, Frequency, Schedule};
#[cfg(test)]
use filters::matches_filter;
pub use filters::matches_filter_at;
pub use filters::{FilterGroup, RelativeDate};
pub use metadata::{RecordPreferences, Stamp, Tracking};
pub mod computed;
pub mod formula;
pub mod sheet;

use self::{
    computed::{ComputedValues, Rollup},
    formula::Formula,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    pub id: Id,
    pub name: String,
    pub icon: Option<std::sync::Arc<str>>,
    pub parent: Option<Id>,
    pub position: i64,
    pub properties: Vec<Property>,
    pub views: Vec<View>,
    pub records: SharedMap<BTreeMap<Id, Value>>,
    #[serde(default)]
    pub tracking: Tracking,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Property {
    pub id: Id,
    pub name: String,
    pub kind: PropertyKind,
    pub options: Vec<Choice>,
    pub relation_target: Option<Id>,
    /// ID of the editable reverse property in the target database, if paired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse: Option<Id>,
    pub formula: Option<Formula>,
    pub rollup: Option<Rollup>,
    pub currency: Option<String>,
    pub hidden_in_record: bool,
    /// Text and AI summary fields can grow to show their complete contents.
    #[serde(default)]
    pub wrap_text: bool,
    pub archived: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PropertyKind {
    Text,
    Number,
    Checkbox,
    Date,
    Select,
    MultiSelect,
    Url,
    Relation,
    Formula,
    Rollup,
    Files,
    Created,
    Edited,
    AutoId,
    /// Stored text that changes only when a user requests a fresh summary.
    AiSummary,
}

impl PropertyKind {
    pub const ALL: [Self; 15] = [
        Self::Text,
        Self::Number,
        Self::Checkbox,
        Self::Date,
        Self::Select,
        Self::MultiSelect,
        Self::Url,
        Self::Relation,
        Self::Formula,
        Self::Rollup,
        Self::AiSummary,
        Self::Files,
        Self::Created,
        Self::Edited,
        Self::AutoId,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Number => "Number",
            Self::Checkbox => "Checkbox",
            Self::Date => "Date",
            Self::Select => "Select",
            Self::MultiSelect => "Multi-select",
            Self::Url => "URL",
            Self::Relation => "Relation",
            Self::Formula => "Formula",
            Self::Rollup => "Rollup",
            Self::AiSummary => "AI summary",
            Self::Files => "Files",
            Self::Created => "Created time",
            Self::Edited => "Last edited time",
            Self::AutoId => "Auto ID",
        }
    }

    pub fn is_numeric(self) -> bool {
        matches!(self, Self::Number | Self::AutoId) || self.is_computed()
    }

    pub fn is_automatic(self) -> bool {
        matches!(self, Self::Created | Self::Edited | Self::AutoId)
    }
    pub fn is_read_only(self) -> bool {
        self.is_computed() || self.is_automatic() || self == Self::AiSummary
    }
    pub fn is_computed(self) -> bool {
        matches!(self, Self::Formula | Self::Rollup)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceColor {
    Neutral,
    Red,
    Orange,
    Lime,
    Green,
    Blue,
    Purple,
    Pink,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub id: Id,
    pub name: String,
    pub color: Option<ChoiceColor>,
}

impl Choice {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            name: name.into(),
            color: None,
        }
    }

    pub fn effective_color(&self) -> ChoiceColor {
        self.color.unwrap_or(match self.name.as_str() {
            "In progress" => ChoiceColor::Orange,
            "Planned" | "To do" => ChoiceColor::Lime,
            "Done" => ChoiceColor::Green,
            _ => ChoiceColor::Neutral,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Text(String),
    Number(f64),
    Checkbox(bool),
    Date(NaiveDate),
    Schedule(Schedule),
    Files(Vec<std::sync::Arc<crate::model::Attachment>>),
    Select(Id),
    MultiSelect(Vec<Id>),
    Url(String),
    Relation(Vec<Id>),
}

impl Value {
    pub fn parse(kind: PropertyKind, raw: &str) -> Option<Self> {
        match kind {
            PropertyKind::Text => Some(Self::Text(raw.into())),
            PropertyKind::Number => raw
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(Self::Number),
            PropertyKind::Date => Schedule::parse(raw),
            PropertyKind::Url => {
                let text = raw.trim();
                valid_http_url(text).then(|| Self::Url(text.to_owned()))
            }
            _ => None,
        }
    }

    pub fn display(&self, options: &[Choice]) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Number(n) => n.to_string(),
            Self::Checkbox(b) => if *b { "Checked" } else { "Unchecked" }.into(),
            Self::Date(d) => d.to_string(),
            Self::Schedule(s) => s.label(),
            Self::Files(files) => files
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            Self::Select(id) => options
                .iter()
                .find(|o| o.id == *id)
                .map_or("Unknown option", |o| &o.name)
                .into(),
            Self::MultiSelect(ids) => options
                .iter()
                .filter(|choice| ids.contains(&choice.id))
                .map(|choice| choice.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            Self::Url(url) => url.clone(),
            Self::Relation(ids) => match ids.len() {
                0 => String::new(),
                1 => "1 related record".into(),
                count => format!("{count} related records"),
            },
        }
    }

    pub fn display_with_pages(&self, options: &[Choice], pages: &SharedMap<Page>) -> String {
        let Self::Relation(ids) = self else {
            return self.display(options);
        };
        ids.iter()
            .map(|id| match pages.get(id) {
                Some(page) => page.display_title().to_owned(),
                None => "Missing record".into(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn compare(&self, other: &Self, options: &[Choice]) -> Option<Ordering> {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => Some(a.to_lowercase().cmp(&b.to_lowercase())),
            (Self::Url(a), Self::Url(b)) => Some(a.cmp(b)),
            (Self::Number(a), Self::Number(b)) => a.partial_cmp(b),
            (Self::Checkbox(a), Self::Checkbox(b)) => Some(a.cmp(b)),
            (Self::Date(_) | Self::Schedule(_), Self::Date(_) | Self::Schedule(_)) => {
                Some(self.date_key()?.cmp(&other.date_key()?))
            }
            (Self::Files(a), Self::Files(b)) => Some(a.len().cmp(&b.len())),
            (Self::Select(a), Self::Select(b)) => {
                let rank = |id| options.iter().position(|o| o.id == id);
                Some(rank(*a).cmp(&rank(*b)))
            }
            (Self::MultiSelect(a), Self::MultiSelect(b)) => {
                let ranks = |values: &[Id]| {
                    options
                        .iter()
                        .enumerate()
                        .filter_map(|(index, option)| values.contains(&option.id).then_some(index))
                        .collect::<Vec<_>>()
                };
                Some(ranks(a).cmp(&ranks(b)))
            }
            (Self::Relation(a), Self::Relation(b)) => Some(a.len().cmp(&b.len())),
            _ => None,
        }
    }

    fn is_set(&self) -> bool {
        !matches!(self, Self::MultiSelect(ids) | Self::Relation(ids) if ids.is_empty())
            && !matches!(self, Self::Files(files) if files.is_empty())
    }

    pub fn is_filled(&self) -> bool {
        match self {
            Self::Text(text) => !text.trim().is_empty(),
            value => value.is_set(),
        }
    }
}

fn valid_http_url(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !authority.is_empty()
        && !text
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\')
        && url::Url::parse(text).is_ok_and(|url| url.has_host())
}

/// Applied in view order, independently for the row and each cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConditionalFormat {
    pub condition: Filter,
    pub column: Option<Field>,
    pub color: ChoiceColor,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub id: Id,
    pub name: String,
    pub layout: Layout,
    pub filters: Vec<Filter>,
    #[serde(default)]
    pub groups: Vec<FilterGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formatting: Vec<ConditionalFormat>,
    #[serde(default)]
    pub section_by: Option<Id>,
    #[serde(default)]
    pub subgroup_by: Option<Id>,
    #[serde(default)]
    pub visual: visual::Visual,
    #[serde(default)]
    pub period: CalendarPeriod,
    pub sorts: Vec<Sort>,
    pub group_by: Option<Id>,
    pub columns: Vec<Id>,
    #[serde(default)]
    pub hide_page_icons: bool,
    pub calendar_by: Option<Id>,
    pub filter_mode: FilterMode,
    pub calculations: BTreeMap<Id, Calculation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_calculation: Option<Calculation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    board_orders: Option<BTreeMap<Id, board::BoardOrder>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<columns::TableColumns>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    Table,
    Board,
    List,
    Calendar,
    Gallery,
    Timeline,
    Chart,
    Form,
    Pivot,
    Heatmap,
}

impl Layout {
    pub const ALL: [Self; 10] = [
        Self::Table,
        Self::Board,
        Self::List,
        Self::Calendar,
        Self::Gallery,
        Self::Timeline,
        Self::Chart,
        Self::Form,
        Self::Pivot,
        Self::Heatmap,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Table => "Table",
            Self::Board => "Board",
            Self::List => "List",
            Self::Calendar => "Calendar",
            Self::Gallery => "Gallery",
            Self::Timeline => "Timeline",
            Self::Chart => "Chart",
            Self::Form => "Form",
            Self::Pivot => "Pivot table",
            Self::Heatmap => "Heatmap",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Calculation {
    CountFilled,
    CountEmpty,
    Sum,
    Average,
    Min,
    Max,
}

impl Calculation {
    pub const ALL: [Self; 6] = [
        Self::CountFilled,
        Self::CountEmpty,
        Self::Sum,
        Self::Average,
        Self::Min,
        Self::Max,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CountFilled => "Count filled",
            Self::CountEmpty => "Count empty",
            Self::Sum => "Sum",
            Self::Average => "Average",
            Self::Min => "Minimum",
            Self::Max => "Maximum",
        }
    }

    pub fn supports(self, kind: PropertyKind) -> bool {
        kind.is_numeric() || matches!(self, Self::CountFilled | Self::CountEmpty)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterMode {
    All,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Field {
    Title,
    Property(Id),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub field: Field,
    pub op: Operator,
    pub value: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operator {
    Relative(RelativeDate),
    Is,
    IsNot,
    Contains,
    DoesNotContain,
    StartsWith,
    EndsWith,
    Less,
    Greater,
    OnOrBefore,
    OnOrAfter,
    IsSet,
    IsUnset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sort {
    pub field: Field,
    pub descending: bool,
}

/// An absent anchor appends. Dropping onto either side of the source itself
/// leaves the order untouched.
fn move_before<T: Eq>(items: &mut Vec<T>, source: T, before: Option<T>) -> bool {
    let Some(from) = items.iter().position(|item| *item == source) else {
        return false;
    };
    let to = match before {
        Some(target) => {
            let Some(index) = items.iter().position(|item| *item == target) else {
                return false;
            };
            index
        }
        None => items.len(),
    };
    let to = if from < to { to - 1 } else { to };
    if from == to {
        return false;
    }
    items.remove(from);
    items.insert(to, source);
    true
}

impl Collection {
    pub fn new(name: impl Into<String>) -> Self {
        let mut collection = Self {
            id: new_id(),
            name: name.into(),
            icon: None,
            parent: None,
            position: 0,
            properties: Vec::new(),
            views: Vec::new(),
            records: Default::default(),
            tracking: Tracking::default(),
        };
        collection.add_property("Status", PropertyKind::Select);
        collection.properties[0].options = ["To do", "In progress", "Done"]
            .into_iter()
            .map(Choice::new)
            .collect();
        collection.add_view("Table", Layout::Table);
        collection.add_view("Board", Layout::Board);
        collection
    }

    pub fn add_record(&mut self, pages: &mut SharedMap<Page>, title: impl Into<String>) -> Id {
        let page = Page::new(title);
        let id = page.id;
        pages.insert(id, page);
        self.records.insert(id, BTreeMap::new());
        self.register_record(id);
        id
    }

    pub fn add_record_in_view(&mut self, pages: &mut SharedMap<Page>, view: &View) -> Id {
        let page = self.add_record(pages, "");
        let defaults = self.record_defaults(view);
        self.records.get_mut(&page).unwrap().extend(defaults);
        page
    }

    pub fn add_view(&mut self, name: impl Into<String>, layout: Layout) -> Id {
        let id = new_id();
        self.views.push(self.new_view(id, name, layout));
        id
    }

    pub fn new_view(&self, id: Id, name: impl Into<String>, layout: Layout) -> View {
        View {
            id,
            name: name.into(),
            layout,
            hide_page_icons: false,
            columns: self
                .properties
                .iter()
                .filter(|p| !p.archived)
                .map(|p| p.id)
                .collect(),
            group_by: self
                .properties
                .iter()
                .find(|p| !p.archived && p.kind == PropertyKind::Select)
                .map(|p| p.id),
            calendar_by: self
                .properties
                .iter()
                .find(|p| !p.archived && p.kind == PropertyKind::Date)
                .map(|p| p.id),
            sorts: vec![Sort {
                field: Field::Title,
                descending: false,
            }],
            filters: Vec::new(),
            groups: Vec::new(),
            formatting: Vec::new(),
            section_by: None,
            subgroup_by: None,
            visual: visual::Visual::for_layout(layout, &self.properties),
            period: Default::default(),
            filter_mode: FilterMode::All,
            calculations: BTreeMap::new(),
            title_calculation: None,
            board_orders: None,
            table: None,
        }
    }

    pub fn add_property(&mut self, name: impl Into<String>, kind: PropertyKind) -> Id {
        assert_ne!(
            kind,
            PropertyKind::Relation,
            "Use add_relation to set a target"
        );
        self.insert_property(name.into(), kind, None)
    }

    pub fn add_relation(&mut self, name: impl Into<String>, target: Id) -> Id {
        self.insert_property(name.into(), PropertyKind::Relation, Some(target))
    }

    fn insert_property(
        &mut self,
        name: String,
        kind: PropertyKind,
        relation_target: Option<Id>,
    ) -> Id {
        let id = new_id();
        self.properties.push(Property {
            id,
            name,
            kind,
            options: Vec::new(),
            relation_target,
            inverse: None,
            formula: None,
            rollup: None,
            currency: None,
            hidden_in_record: false,
            wrap_text: false,
            archived: false,
        });
        if kind.is_automatic() {
            self.initialize_automatic();
        }
        for view in &mut self.views {
            view.columns.push(id);
            if kind == PropertyKind::Select && view.group_by.is_none() {
                view.group_by = Some(id);
            }
            if kind == PropertyKind::Date && view.calendar_by.is_none() {
                view.calendar_by = Some(id);
            }
        }
        id
    }

    pub fn property(&self, id: Id) -> Option<&Property> {
        self.properties.iter().find(|p| p.id == id)
    }

    pub fn calculate(
        &self,
        property: Id,
        calculation: Calculation,
        rows: &[Id],
        computed: &ComputedValues,
    ) -> Option<f64> {
        let definition = self.property(property)?;
        if !calculation.supports(definition.result_kind(&self.properties))
            || (definition.kind.is_computed()
                && rows
                    .iter()
                    .any(|&page| computed.error(page, property).is_some()))
        {
            return None;
        }

        let values = rows.iter().filter_map(|&page| {
            self.records
                .get(&page)
                .map(|cells| computed.value(cells, page, property))
        });
        if matches!(
            calculation,
            Calculation::CountFilled | Calculation::CountEmpty
        ) {
            let count_filled = calculation == Calculation::CountFilled;
            let count = values
                .filter(|value| value.is_some_and(Value::is_filled) == count_filled)
                .count();
            return Some(count as f64);
        }

        let numbers = values.flatten().filter_map(|value| match value {
            Value::Number(number) => Some(*number),
            _ => None,
        });
        let result = match calculation {
            Calculation::Sum => numbers.reduce(|total, value| total + value),
            Calculation::Average => {
                let (count, scale) = numbers
                    .clone()
                    .fold((0_usize, 0.0_f64), |(count, scale), number| {
                        (count + 1, scale.max(number.abs()))
                    });
                if count == 0 {
                    None
                } else if scale == 0.0 {
                    Some(0.0)
                } else {
                    // An average can be finite even when the unscaled sum overflows.
                    let total: f64 = numbers.map(|number| number / scale).sum();
                    Some((total / count as f64) * scale)
                }
            }
            Calculation::Min => numbers.reduce(f64::min),
            Calculation::Max => numbers.reduce(f64::max),
            Calculation::CountFilled | Calculation::CountEmpty => unreachable!(),
        };
        result.filter(|number| number.is_finite())
    }

    pub fn rows(&self, pages: &SharedMap<Page>, view: &View, computed: &ComputedValues) -> Vec<Id> {
        let matches = self.row_filter(pages, view, computed);
        let mut rows: Vec<_> = self
            .records
            .iter()
            .filter_map(|(&id, cells)| matches(id, cells))
            .collect();
        let placed = view.place_board_cards(&mut rows);
        // Default views sort by title. Resolve each page and normalize its
        // title once, instead of allocating both strings on every comparison.
        // Keep manual board ranks ahead of the sorted suffix.
        if let [
            Sort {
                field: Field::Title,
                descending,
            },
        ] = view.sorts.as_slice()
        {
            if *descending {
                rows[placed..].sort_by_cached_key(|id| {
                    let page = &pages[id];
                    (
                        std::cmp::Reverse(page.title.to_lowercase()),
                        page.position,
                        *id,
                    )
                });
            } else {
                rows[placed..].sort_by_cached_key(|id| {
                    let page = &pages[id];
                    (page.title.to_lowercase(), page.position, *id)
                });
            }
            return rows;
        }
        if let [
            Sort {
                field: Field::Property(id),
                descending,
            },
        ] = view.sorts.as_slice()
            && let Some(property) = self.property(*id)
            && matches!(
                property.kind,
                PropertyKind::Text | PropertyKind::AiSummary | PropertyKind::MultiSelect
            )
        {
            // Normalize each value once. Missing values always follow set
            // values; only the property key changes direction.
            #[derive(PartialEq, Eq, PartialOrd, Ord)]
            enum Key {
                Text(String),
                Tags(Vec<usize>),
            }
            let ranks: BTreeMap<_, _> = property
                .options
                .iter()
                .enumerate()
                .map(|(i, option)| (option.id, i))
                .collect();
            let key = |row: &Id| match computed.value(&self.records[row], *row, *id) {
                Some(Value::Text(text)) => Some(Key::Text(text.to_lowercase())),
                Some(Value::MultiSelect(tags)) if !tags.is_empty() => {
                    let mut indices: Vec<_> = tags
                        .iter()
                        .filter_map(|tag| ranks.get(tag).copied())
                        .collect();
                    indices.sort_unstable();
                    Some(Key::Tags(indices))
                }
                _ => None,
            };
            if *descending {
                rows[placed..].sort_by_cached_key(|row| {
                    let value = key(row);
                    (
                        value.is_none(),
                        std::cmp::Reverse(value),
                        pages[row].position,
                        *row,
                    )
                });
            } else {
                rows[placed..].sort_by_cached_key(|row| {
                    let value = key(row);
                    (value.is_none(), value, pages[row].position, *row)
                });
            }
            return rows;
        }
        if view.sorts.is_empty() {
            rows[placed..].sort_by_cached_key(|id| (pages[id].position, *id));
            return rows;
        }
        rows[placed..].sort_by(|a, b| self.row_order(pages, view, computed, a, b));
        rows
    }

    fn row_filter<'a>(
        &'a self,
        pages: &'a SharedMap<Page>,
        view: &'a View,
        computed: &'a ComputedValues,
    ) -> impl Fn(Id, &BTreeMap<Id, Value>) -> Option<Id> + 'a {
        let today = chrono::Local::now().date_naive();
        let filters_title = view
            .configured_filters()
            .any(|filter| filter.field == Field::Title);
        move |record, cells| {
            let page = pages.get(&record).filter(|p| !p.trashed)?;
            let title = filters_title.then(|| Value::Text(page.title.clone()));
            let shown = view.matches_row(|filter| match filter.field {
                Field::Title => matches_filter_at(filter, title.as_ref(), &[], today),
                Field::Property(id) => self.property(id).is_some_and(|property| {
                    computed.error(record, id).is_none()
                        && matches_filter_at(
                            filter,
                            computed.value(cells, record, id),
                            &property.options,
                            today,
                        )
                }),
            });
            shown.then_some(record)
        }
    }

    /// The unaffected subsequence remains sorted. Use the same comparator
    /// as a cold query, including empty cells and position/ID tie-breaks.
    pub fn refresh_rows(
        &self,
        pages: &SharedMap<Page>,
        view: &View,
        computed: &ComputedValues,
        rows: &mut Vec<Id>,
        affected: &BTreeSet<Id>,
    ) {
        let matches = self.row_filter(pages, view, computed);
        rows.retain(|id| !affected.contains(id));
        for &row in affected {
            if matches(row, &self.records[&row]).is_some() {
                let index = rows.partition_point(|other| {
                    self.row_order(pages, view, computed, other, &row).is_lt()
                });
                rows.insert(index, row);
            }
        }
    }

    fn row_order(
        &self,
        pages: &SharedMap<Page>,
        view: &View,
        computed: &ComputedValues,
        a: &Id,
        b: &Id,
    ) -> Ordering {
        for sort in &view.sorts {
            let ordering = match sort.field {
                Field::Title => pages[a]
                    .title
                    .to_lowercase()
                    .cmp(&pages[b].title.to_lowercase()),
                Field::Property(prop) => {
                    let options = self.property(prop).map_or(&[][..], |p| &p.options);
                    let a = computed
                        .value(&self.records[a], *a, prop)
                        .filter(|value| value.is_set());
                    let b = computed
                        .value(&self.records[b], *b, prop)
                        .filter(|value| value.is_set());
                    match (a, b) {
                        (Some(a), Some(b)) => a.compare(b, options).unwrap_or(Ordering::Equal),
                        (Some(_), None) => return Ordering::Less,
                        (None, Some(_)) => return Ordering::Greater,
                        (None, None) => Ordering::Equal,
                    }
                }
            };
            if ordering != Ordering::Equal {
                return if sort.descending {
                    ordering.reverse()
                } else {
                    ordering
                };
            }
        }
        pages[a]
            .position
            .cmp(&pages[b].position)
            .then_with(|| a.cmp(b))
    }
}

pub fn valid_property_value(property: &Property, value: &Value) -> bool {
    match (property.kind, value) {
        (PropertyKind::Text | PropertyKind::AiSummary, Value::Text(_))
        | (PropertyKind::Date, Value::Date(_))
        | (PropertyKind::Checkbox, Value::Checkbox(_)) => true,
        (PropertyKind::Number, Value::Number(number)) => number.is_finite(),
        (PropertyKind::AutoId, Value::Number(n)) => n.is_finite() && *n >= 1.0 && n.fract() == 0.0,
        (PropertyKind::Date | PropertyKind::Created | PropertyKind::Edited, Value::Schedule(s)) => {
            s.valid()
        }
        (PropertyKind::Files, Value::Files(files)) => files
            .iter()
            .all(|f| !f.name.is_empty() && f.bytes.len() <= 64 * 1024 * 1024),
        (PropertyKind::Select, Value::Select(id)) => {
            property.options.iter().any(|option| option.id == *id)
        }
        (PropertyKind::MultiSelect, Value::MultiSelect(ids)) => {
            let mut unique = BTreeSet::new();
            ids.iter().all(|id| {
                unique.insert(*id) && property.options.iter().any(|option| option.id == *id)
            })
        }
        (PropertyKind::Url, Value::Url(text)) => valid_http_url(text),
        (PropertyKind::Relation, Value::Relation(ids)) => {
            let mut unique = BTreeSet::new();
            ids.iter().all(|id| unique.insert(*id))
        }
        _ => false,
    }
}

pub(crate) fn validate_cells(
    workspace: &Workspace,
    db: &Collection,
    page: &Id,
    cells: &BTreeMap<Id, Value>,
) -> anyhow::Result<()> {
    use anyhow::{Context as _, ensure};
    for (property, value) in cells {
        let property = db.property(*property).context("Missing record property")?;
        ensure!(
            valid_property_value(property, value),
            "Invalid property value"
        );
        if let Value::Relation(ids) = value {
            let target = property
                .relation_target
                .and_then(|id| workspace.collections.get(&id))
                .context("Invalid relation target collection")?;
            ensure!(
                ids.iter()
                    .all(|id| id != page && target.records.contains_key(id)),
                "Invalid related record"
            );
        }
    }
    Ok(())
}

pub fn validate_collections(workspace: &Workspace) -> anyhow::Result<()> {
    use anyhow::ensure;
    let mut definitions = BTreeSet::new();
    // A record map already guarantees unique row IDs within one database.
    let mut members = std::collections::HashSet::new();
    for (id, db) in &workspace.collections {
        db.validate_metadata()?;
        ensure!(
            db.id == *id && !db.views.is_empty(),
            "Invalid collection identity or missing views"
        );
        ensure!(
            db.parent
                .is_none_or(|parent| workspace.pages.contains_key(&parent)),
            "Missing parent of database"
        );
        for property in &db.properties {
            ensure!(definitions.insert(property.id), "Duplicate property ID");
            computed::validate_property(workspace, db, property)?;
            let valid_target = if property.kind == PropertyKind::Relation {
                property
                    .relation_target
                    .is_some_and(|id| workspace.collections.contains_key(&id))
            } else {
                property.relation_target.is_none()
            };
            ensure!(valid_target, "Invalid relation target collection");
            if let Some(inverse) = property.inverse {
                let peer = property
                    .relation_target
                    .and_then(|target| workspace.collections.get(&target))
                    .and_then(|db| db.property(inverse));
                ensure!(
                    peer.is_some_and(|other| other.id != property.id
                        && other.relation_target == Some(*id)
                        && other.inverse == Some(property.id)),
                    "Invalid reverse relation"
                );
            }
            ensure!(
                property.options.is_empty()
                    || matches!(
                        property.kind,
                        PropertyKind::Select | PropertyKind::MultiSelect
                    ),
                "Unexpected select options"
            );
            for option in &property.options {
                ensure!(definitions.insert(option.id), "Duplicate option ID");
            }
        }
        for (page, cells) in &db.records {
            ensure!(
                (workspace.collections.len() == 1 || members.insert(*page))
                    && workspace.pages.contains_key(page),
                "Duplicate or missing record page"
            );
            validate_cells(workspace, db, page, cells)?;
        }
        for view in &db.views {
            ensure!(definitions.insert(view.id), "Duplicate view ID");
            view.validate_board_orders(db)?;
            view.validate_table_columns(db)?;
            let mut columns = BTreeSet::new();
            ensure!(
                view.columns
                    .iter()
                    .all(|p| db.property(*p).is_some() && columns.insert(*p)),
                "Unknown or duplicate view column"
            );
            for id in [view.group_by, view.section_by, view.subgroup_by]
                .into_iter()
                .flatten()
            {
                ensure!(
                    db.property(id)
                        .is_some_and(|p| p.kind == PropertyKind::Select),
                    "Invalid board grouping"
                );
            }
            if let Some(id) = view.calendar_by {
                ensure!(
                    db.property(id)
                        .is_some_and(|p| p.kind == PropertyKind::Date),
                    "Invalid calendar date property"
                );
            }
            ensure!(
                view.title_calculation
                    .is_none_or(|calculation| calculation.supports(PropertyKind::Text)),
                "Invalid title calculation"
            );
            for (id, calculation) in &view.calculations {
                ensure!(
                    db.property(*id)
                        .is_some_and(|p| calculation.supports(p.kind)),
                    "Invalid view calculation"
                );
            }
            for field in view
                .all_filters()
                .map(|f| f.field)
                .chain(view.sorts.iter().map(|s| s.field))
                .chain(view.formatting.iter().filter_map(|rule| rule.column))
            {
                if let Field::Property(id) = field {
                    ensure!(
                        db.property(id).is_some(),
                        "View references a missing property"
                    );
                }
            }
            for filter in view.all_filters() {
                if let Field::Property(id) = filter.field
                    && db
                        .property(id)
                        .is_some_and(|p| p.kind == PropertyKind::Relation)
                {
                    ensure!(
                        matches!(filter.op, Operator::IsSet | Operator::IsUnset)
                            && filter.value.is_none(),
                        "Invalid relation filter"
                    );
                    continue;
                }
                if let Some(value) = &filter.value {
                    let valid = match filter.field {
                        Field::Title => matches!(value, Value::Text(_)),
                        Field::Property(p) => {
                            db.property(p).is_some_and(|prop| match (prop.kind, value) {
                                (PropertyKind::Url, Value::Url(_)) => true,
                                (
                                    PropertyKind::Formula,
                                    Value::Text(_) | Value::Date(_) | Value::Checkbox(_),
                                ) => true,
                                (PropertyKind::Created | PropertyKind::Edited, Value::Date(_)) => {
                                    true
                                }
                                (
                                    PropertyKind::AutoId
                                    | PropertyKind::Formula
                                    | PropertyKind::Rollup,
                                    Value::Number(number),
                                ) => number.is_finite(),
                                (PropertyKind::MultiSelect, Value::Select(id))
                                    if matches!(
                                        filter.op,
                                        Operator::Contains
                                            | Operator::DoesNotContain
                                            | Operator::IsSet
                                            | Operator::IsUnset
                                    ) =>
                                {
                                    prop.options.iter().any(|option| option.id == *id)
                                }
                                _ => valid_property_value(prop, value),
                            })
                        }
                    };
                    ensure!(valid, "Filter uses the wrong value type");
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_property_order_matches_incremental_comparisons() {
        let mut db = Collection::new("Test");
        let mut pages = SharedMap::default();
        let text = db.add_property("Text", PropertyKind::Text);
        let tags = db.add_property("Tags", PropertyKind::MultiSelect);
        let options = [Choice::new("Z"), Choice::new("A")];
        let [a, b] = options.each_ref().map(|o| o.id);
        db.properties.last_mut().unwrap().options = options.into();
        for (i, (label, selected)) in [
            ("É", vec![b, a]),
            ("é", vec![a, b]),
            ("", vec![]),
            ("hello", vec![b]),
            ("Hello", vec![a]),
        ]
        .into_iter()
        .enumerate()
        {
            let row = db.add_record(&mut pages, "");
            pages.get_mut(&row).unwrap().position = (i % 2) as i64;
            let cells = db.records.get_mut(&row).unwrap();
            cells.insert(text, Value::Text(label.into()));
            cells.insert(tags, Value::MultiSelect(selected));
        }
        db.add_record(&mut pages, "missing");
        let mut view = db.views[0].clone();
        let computed = ComputedValues::default();
        for id in [text, tags] {
            for descending in [true, false] {
                view.sorts = vec![Sort {
                    field: Field::Property(id),
                    descending,
                }];
                let mut expected: Vec<_> = db.records.keys().copied().collect();
                expected.sort_by(|a, b| db.row_order(&pages, &view, &computed, a, b));
                assert_eq!(db.rows(&pages, &view, &computed), expected);
            }
        }
    }

    #[test]
    fn page_icons_are_visible_by_default_and_saved_separately_per_view() {
        let mut db = Collection::new("Projects");
        db.views[0].hide_page_icons = true;
        db.add_view("Calendar", Layout::Calendar);
        db.add_view("List", Layout::List);
        let data = serde_json::to_string(&db.views).unwrap();
        let views: Vec<View> = serde_json::from_str(&data).unwrap();
        assert!(views[0].hide_page_icons);
        assert!(views[1..].iter().all(|view| !view.hide_page_icons));
    }

    #[test]
    fn moving_a_card_updates_an_independent_filtered_view_and_preserves_its_page() {
        let mut pages = SharedMap::default();
        let mut db = Collection::new("Projects");
        let page = db.add_record(&mut pages, "Notebook");
        let property = db.properties[0].id;
        let active = db.properties[0].options[1].id;
        let done = db.properties[0].options[2].id;
        let mut filtered = db.views[0].clone();
        filtered.columns.clear();
        filtered.filters.push(Filter {
            field: Field::Property(property),
            op: Operator::Is,
            value: Some(Value::Select(active)),
        });
        db.records
            .get_mut(&page)
            .unwrap()
            .insert(property, Value::Select(active));
        db.properties[0].options[1].name = "Doing".into();
        db.properties[0].name = "Stage".into();
        assert_eq!(
            db.rows(&pages, &filtered, &ComputedValues::default()),
            [page]
        );
        let original = pages[&page].clone();
        db.records
            .get_mut(&page)
            .unwrap()
            .insert(property, Value::Select(done));
        assert!(
            db.rows(&pages, &filtered, &ComputedValues::default())
                .is_empty()
        );
        assert_eq!(
            db.rows(&pages, &db.views[0], &ComputedValues::default()),
            [page]
        );
        assert_eq!(db.views[0].columns, [property]);
        assert_eq!(pages[&page], original);
    }

    #[test]
    fn title_sort_preserves_position_as_a_tiebreaker_in_both_directions() {
        let mut pages = SharedMap::default();
        let mut db = Collection::new("Projects");
        let x = db.add_record(&mut pages, "ÄBC");
        let y = db.add_record(&mut pages, "äbc");
        let a = db.add_record(&mut pages, "abc");
        pages.get_mut(&x).unwrap().position = 3;
        pages.get_mut(&y).unwrap().position = 1;
        pages.get_mut(&a).unwrap().position = 2;
        let computed = ComputedValues::default();
        assert_eq!(db.rows(&pages, &db.views[0], &computed), [a, y, x]);
        db.views[0].sorts[0].descending = true;
        assert_eq!(db.rows(&pages, &db.views[0], &computed), [y, x, a]);
        db.views[0].sorts.clear();
        assert_eq!(db.rows(&pages, &db.views[0], &computed), [y, a, x]);
    }

    #[test]
    fn typed_sorts_keep_unset_last_in_either_direction_and_filter_zero() {
        let mut pages = SharedMap::default();
        let mut db = Collection::new("Projects");
        let n = db.add_property("Estimate", PropertyKind::Number);
        let zero = db.add_record(&mut pages, "Z");
        let ten = db.add_record(&mut pages, "B");
        let two = db.add_record(&mut pages, "A");
        let empty = db.add_record(&mut pages, "C");
        for (page, value) in [(zero, 0.), (ten, 10.), (two, 2.)] {
            db.records
                .get_mut(&page)
                .unwrap()
                .insert(n, Value::Number(value));
        }
        let mut view = db.views[0].clone();
        view.sorts = vec![Sort {
            field: Field::Property(n),
            descending: false,
        }];
        assert_eq!(
            db.rows(&pages, &view, &ComputedValues::default()),
            [zero, two, ten, empty]
        );
        view.sorts[0].descending = true;
        assert_eq!(
            db.rows(&pages, &view, &ComputedValues::default()),
            [ten, two, zero, empty]
        );
        view.filters.push(Filter {
            field: Field::Property(n),
            op: Operator::Is,
            value: Some(Value::Number(0.)),
        });
        assert_eq!(db.rows(&pages, &view, &ComputedValues::default()), [zero]);
        view.filters[0].op = Operator::IsUnset;
        assert_eq!(db.rows(&pages, &view, &ComputedValues::default()), [empty]);
        assert!(Value::parse(PropertyKind::Date, "2026-02-29").is_none());
        assert!(Value::parse(PropertyKind::Date, "2028-02-29").is_some());
        assert!(Value::parse(PropertyKind::Number, "NaN").is_none());
    }

    #[test]
    fn tag_rules_use_stable_choices_and_any_rules_do_not_guess_record_defaults() {
        let mut pages = SharedMap::default();
        let mut db = Collection::new("Projects");
        let atlas = db.add_record(&mut pages, "Atlas");
        let beacon = db.add_record(&mut pages, "Beacon");
        let tags = db.add_property("Tags", PropertyKind::MultiSelect);
        let option = Choice::new("Work");
        let work = option.id;
        db.properties.last_mut().unwrap().options.push(option);
        db.records
            .get_mut(&atlas)
            .unwrap()
            .insert(tags, Value::MultiSelect(vec![work]));
        let mut view = db.views[0].clone();
        view.filters = vec![
            Filter {
                field: Field::Property(tags),
                op: Operator::Contains,
                value: Some(Value::Select(work)),
            },
            Filter {
                field: Field::Title,
                op: Operator::StartsWith,
                value: Some(Value::Text("BEA".into())),
            },
        ];
        db.properties.last_mut().unwrap().options[0].name = "Office".into();
        assert!(
            db.rows(&pages, &view, &ComputedValues::default())
                .is_empty()
        );
        view.filter_mode = FilterMode::Any;
        assert_eq!(
            db.rows(&pages, &view, &ComputedValues::default()),
            [atlas, beacon]
        );
        let any_record = db.add_record_in_view(&mut pages, &view);
        assert!(db.records[&any_record].is_empty());
        view.filter_mode = FilterMode::All;
        view.filters.truncate(1);
        let all_record = db.add_record_in_view(&mut pages, &view);
        assert_eq!(
            db.records[&all_record].get(&tags),
            Some(&Value::MultiSelect(vec![work]))
        );
        view.filters[0].op = Operator::DoesNotContain;
        assert_eq!(
            db.rows(&pages, &view, &ComputedValues::default()),
            [any_record, beacon]
        );
        view.filter_mode = FilterMode::Any;
        view.filters.clear();
        assert_eq!(db.rows(&pages, &view, &ComputedValues::default()).len(), 4);
    }

    #[test]
    fn url_cells_validate_links_but_filters_accept_fragments() {
        let url = Value::parse(PropertyKind::Url, " https://Example.com/Project ").unwrap();
        assert_eq!(url.display(&[]), "https://Example.com/Project");
        for invalid in [
            "file:///tmp/notes",
            "https:///missing-authority",
            "https://",
            "https://ex ample.com",
        ] {
            assert!(Value::parse(PropertyKind::Url, invalid).is_none());
        }
        let filter = Filter {
            field: Field::Property(new_id()),
            op: Operator::EndsWith,
            value: Some(Value::Url("/PROJECT".into())),
        };
        assert!(matches_filter(&filter, Some(&url), &[]));
        let exact = Filter {
            op: Operator::Is,
            value: Some(Value::Url("https://Example.com/project".into())),
            ..filter
        };
        assert!(!matches_filter(&exact, Some(&url), &[]));
    }

    #[test]
    fn calendar_creation_respects_date_rules_and_ignores_incomplete_filters() {
        let mut db = Collection::new("Projects");
        let property = db.add_property("Due", PropertyKind::Date);
        let mut view = db.views[0].clone();
        let due = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let earlier = due.pred_opt().unwrap();
        view.filter_mode = FilterMode::Any;
        view.filters.push(Filter {
            field: Field::Property(property),
            op: Operator::OnOrAfter,
            value: None,
        });
        let mut pages = SharedMap::default();
        let record = db.add_record(&mut pages, "Project");
        assert_eq!(db.rows(&pages, &view, &ComputedValues::default()), [record]);
        assert!(view.accepts_calendar_date(earlier));

        view.filters[0].value = Some(Value::Date(due));
        assert!(!view.accepts_calendar_date(earlier));
        assert!(view.accepts_calendar_date(due));
        view.filters.push(Filter {
            field: Field::Title,
            op: Operator::IsSet,
            value: None,
        });
        assert!(view.accepts_calendar_date(earlier));
        view.filter_mode = FilterMode::All;
        assert!(!view.accepts_calendar_date(earlier));
    }

    #[test]
    fn relations_keep_trashed_records_and_validate_targets() {
        let mut workspace = Workspace::default();
        let mut tasks = Collection::new("Tasks");
        let mut projects = Collection::new("Projects");
        let task = tasks.add_record(&mut workspace.pages, "Draft");
        let sibling = tasks.add_record(&mut workspace.pages, "Review");
        let unassigned = tasks.add_record(&mut workspace.pages, "Unassigned");
        let active = projects.add_record(&mut workspace.pages, "Atlas");
        let trashed = projects.add_record(&mut workspace.pages, "Beacon");
        workspace.pages.get_mut(&trashed).unwrap().trashed = true;
        let project = tasks.add_relation("Project", projects.id);
        let related_task = tasks.add_relation("Related tasks", tasks.id);
        let task_values = tasks.records.get_mut(&task).unwrap();
        task_values.insert(project, Value::Relation(vec![active, trashed]));
        task_values.insert(related_task, Value::Relation(vec![sibling]));
        assert_eq!(
            task_values[&project].display_with_pages(&[], &workspace.pages),
            "Atlas, Beacon"
        );
        tasks
            .records
            .get_mut(&sibling)
            .unwrap()
            .insert(project, Value::Relation(vec![active]));
        tasks
            .records
            .get_mut(&unassigned)
            .unwrap()
            .insert(project, Value::Relation(Vec::new()));
        let mut view = tasks.views[0].clone();
        view.sorts = vec![Sort {
            field: Field::Property(project),
            descending: false,
        }];
        assert_eq!(
            tasks.rows(&workspace.pages, &view, &ComputedValues::default()),
            [sibling, task, unassigned]
        );
        view.filters.push(Filter {
            field: Field::Property(project),
            op: Operator::IsUnset,
            value: None,
        });
        assert_eq!(
            tasks.rows(&workspace.pages, &view, &ComputedValues::default()),
            [unassigned]
        );

        let task_collection = tasks.id;
        workspace.collections.insert(task_collection, tasks);
        workspace.collections.insert(projects.id, projects);
        assert!(workspace.validate().is_ok());

        for (property, references) in [
            (project, vec![active, active]),
            (project, vec![sibling]),
            (related_task, vec![task]),
            (related_task, vec![new_id()]),
        ] {
            let mut invalid = workspace.clone();
            invalid
                .collections
                .get_mut(&task_collection)
                .unwrap()
                .records
                .get_mut(&task)
                .unwrap()
                .insert(property, Value::Relation(references));
            assert!(invalid.validate().is_err());
        }
    }

    #[test]
    fn calculations_use_the_supplied_rows_and_preserve_zero_and_false() {
        let mut db = Collection::new("Projects");
        let number = db.add_property("Estimate", PropertyKind::Number);
        let checkbox = db.add_property("Ready", PropertyKind::Checkbox);
        let title = db.add_property("Comment", PropertyKind::Text);
        let relation = db.add_relation("Related", db.id);
        let mut pages = SharedMap::default();
        let zero = db.add_record(&mut pages, "Zero");
        let six = db.add_record(&mut pages, "Six");
        let empty = db.add_record(&mut pages, "Empty");
        let excluded = db.add_record(&mut pages, "Excluded");
        db.records.get_mut(&zero).unwrap().extend([
            (number, Value::Number(0.0)),
            (checkbox, Value::Checkbox(false)),
            (title, Value::Text(" ".into())),
            (relation, Value::Relation(vec![six])),
        ]);
        db.records.get_mut(&six).unwrap().extend([
            (number, Value::Number(6.0)),
            (relation, Value::Relation(Vec::new())),
        ]);
        db.records
            .get_mut(&excluded)
            .unwrap()
            .insert(number, Value::Number(90.0));
        let rows = [zero, six, empty];

        for (calculation, expected) in [
            (Calculation::CountFilled, 2.0),
            (Calculation::CountEmpty, 1.0),
            (Calculation::Sum, 6.0),
            (Calculation::Average, 3.0),
            (Calculation::Min, 0.0),
            (Calculation::Max, 6.0),
        ] {
            assert_eq!(
                db.calculate(number, calculation, &rows, &ComputedValues::default()),
                Some(expected)
            );
        }
        assert_eq!(
            db.calculate(
                checkbox,
                Calculation::CountFilled,
                &rows,
                &ComputedValues::default()
            ),
            Some(1.0)
        );
        assert_eq!(
            db.calculate(
                title,
                Calculation::CountFilled,
                &rows,
                &ComputedValues::default()
            ),
            Some(0.0)
        );
        assert_eq!(
            db.calculate(
                relation,
                Calculation::CountEmpty,
                &rows,
                &ComputedValues::default()
            ),
            Some(2.0)
        );
        assert_eq!(
            db.calculate(
                checkbox,
                Calculation::Sum,
                &rows,
                &ComputedValues::default()
            ),
            None
        );
        assert_eq!(
            db.calculate(
                number,
                Calculation::Average,
                &[empty],
                &ComputedValues::default()
            ),
            None
        );
    }
}
