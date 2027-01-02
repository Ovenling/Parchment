//! Rules at one level share a connective. An unfinished rule or empty
//! subgroup has no effect, including inside an "any" group.
use super::*;
use chrono::{Datelike, Days, Local, Months};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilterGroup {
    pub mode: FilterMode,
    pub filters: Vec<Filter>,
    pub groups: Vec<FilterGroup>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RelativeDate {
    Today,
    Yesterday,
    Tomorrow,
    BeforeToday,
    AfterToday,
    ThisWeek,
    LastWeek,
    NextWeek,
    ThisMonth,
    LastMonth,
    NextMonth,
    PastDays(u16),
    NextDays(u16),
}

impl RelativeDate {
    /// Rolling windows include today. Weeks run from Monday to Sunday.
    fn bounds(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        let back = |n| {
            today
                .checked_sub_days(Days::new(n))
                .unwrap_or(NaiveDate::MIN)
        };
        let ahead = |n| {
            today
                .checked_add_days(Days::new(n))
                .unwrap_or(NaiveDate::MAX)
        };
        let weekday = u64::from(today.weekday().num_days_from_monday());
        Some(match self {
            Self::BeforeToday => (NaiveDate::MIN, today.pred_opt()?),
            Self::AfterToday => (today.succ_opt()?, NaiveDate::MAX),
            Self::PastDays(n) => (back(u64::from(n.checked_sub(1)?)), today),
            Self::NextDays(n) => (today, ahead(u64::from(n.checked_sub(1)?))),
            Self::ThisWeek => (back(weekday), ahead(6 - weekday)),
            Self::LastWeek => (
                back(weekday + 7),
                today.checked_sub_days(Days::new(weekday + 1))?,
            ),
            Self::NextWeek => (
                today.checked_add_days(Days::new(7 - weekday))?,
                ahead(13 - weekday),
            ),
            Self::LastMonth | Self::ThisMonth | Self::NextMonth => {
                let first = today.with_day(1)?;
                let month = Months::new(1);
                let start = match self {
                    Self::LastMonth => first.checked_sub_months(month)?,
                    Self::NextMonth => first.checked_add_months(month)?,
                    _ => first,
                };
                let end = start
                    .checked_add_months(month)
                    .and_then(|next| next.pred_opt())
                    .unwrap_or(NaiveDate::MAX);
                (start, end)
            }
            Self::Today | Self::Yesterday | Self::Tomorrow => {
                let day = self.single_day(today)?;
                (day, day)
            }
        })
    }

    pub fn matches(self, date: NaiveDate, today: NaiveDate) -> bool {
        self.bounds(today)
            .is_some_and(|(start, end)| (start..=end).contains(&date))
    }

    fn matches_schedule(self, schedule: Schedule, today: NaiveDate) -> bool {
        if matches!(self, Self::BeforeToday | Self::AfterToday) {
            return self.matches(schedule.start, today);
        }
        let Some((start, end)) = self.bounds(today) else {
            return false;
        };
        // Only the last occurrence starting before the window ends can be
        // the final one to overlap its first day, independent of rule length.
        let span = schedule.end.unwrap_or(schedule.start) - schedule.start;
        schedule.latest(end).is_some_and(|day| start - day <= span)
    }

    fn single_day(self, today: NaiveDate) -> Option<NaiveDate> {
        match self {
            Self::Today | Self::PastDays(1) | Self::NextDays(1) => Some(today),
            Self::Yesterday => today.checked_sub_days(Days::new(1)),
            Self::Tomorrow => today.checked_add_days(Days::new(1)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Rules<'a> {
    mode: FilterMode,
    filters: &'a [Filter],
    groups: &'a [FilterGroup],
}

impl FilterGroup {
    fn rules(&self) -> Rules<'_> {
        Rules {
            mode: self.mode,
            filters: &self.filters,
            groups: &self.groups,
        }
    }
}

impl<'a> Rules<'a> {
    fn all(self) -> impl Iterator<Item = &'a Filter> {
        self.filters
            .iter()
            .chain(self.groups.iter().flat_map(|group| {
                Box::new(group.rules().all()) as Box<dyn Iterator<Item = &'a Filter> + 'a>
            }))
    }

    // Evaluate a row without allocating a tree per record. A child that
    // returns None contains no configured rules, so its parent ignores it.
    fn evaluate(self, check: &impl Fn(&Filter) -> bool) -> Option<bool> {
        let short = self.mode == FilterMode::Any;
        let mut active = false;
        let rules = self.filters.iter().filter(|f| f.is_configured()).map(check);
        let nested = self
            .groups
            .iter()
            .filter_map(|group| group.rules().evaluate(check));
        for result in rules.chain(nested) {
            active = true;
            if result == short {
                return Some(short);
            }
        }
        active.then_some(!short)
    }

    /// Do not guess which of multiple OR branches to use when creating
    /// a record. Sibling AND rules still unambiguously supply defaults.
    fn required(self, output: &mut Vec<&'a Filter>) -> bool {
        let start = output.len();
        output.extend(self.filters.iter().filter(|f| f.is_configured()));
        let mut branches = output.len() - start;
        for group in self.groups {
            if group.rules().required(output) {
                branches += 1;
            }
        }
        if self.mode == FilterMode::Any && branches > 1 {
            output.truncate(start);
        }
        branches > 0
    }
}

impl View {
    fn rules(&self) -> Rules<'_> {
        Rules {
            mode: self.filter_mode,
            filters: &self.filters,
            groups: &self.groups,
        }
    }

    pub(crate) fn all_filters(&self) -> impl Iterator<Item = &Filter> {
        // Validation covers color rules too. Only ordinary filters select rows.
        self.rules()
            .all()
            .chain(self.formatting.iter().map(|r| &r.condition))
    }

    pub fn configured_filters(&self) -> impl Iterator<Item = &Filter> {
        self.rules().all().filter(|f| f.is_configured())
    }

    pub(crate) fn retain_filters(&mut self, mut keep: impl FnMut(&mut Filter) -> bool) {
        fn retain(
            filters: &mut Vec<Filter>,
            groups: &mut Vec<FilterGroup>,
            keep: &mut impl FnMut(&mut Filter) -> bool,
        ) {
            filters.retain_mut(&mut *keep);
            groups.retain_mut(|g| {
                retain(&mut g.filters, &mut g.groups, keep);
                !g.filters.is_empty() || !g.groups.is_empty()
            });
        }
        retain(&mut self.filters, &mut self.groups, &mut keep);
        self.formatting.retain_mut(|rule| keep(&mut rule.condition));
    }

    pub(crate) fn visit_filters_mut(&mut self, mut visit: impl FnMut(&mut Filter)) {
        fn walk(
            filters: &mut [Filter],
            groups: &mut [FilterGroup],
            visit: &mut impl FnMut(&mut Filter),
        ) {
            for filter in filters {
                visit(filter);
            }
            for group in groups {
                walk(&mut group.filters, &mut group.groups, visit);
            }
        }
        walk(&mut self.filters, &mut self.groups, &mut visit);
        for rule in &mut self.formatting {
            visit(&mut rule.condition);
        }
    }

    pub(crate) fn matches_row(&self, check: impl Fn(&Filter) -> bool) -> bool {
        self.rules().evaluate(&check).unwrap_or(true)
    }

    /// A date is allowed when other fields could still satisfy the expression.
    pub fn accepts_calendar_date(&self, date: NaiveDate) -> bool {
        self.accepts_calendar_value(&Value::Date(date))
    }

    pub fn accepts_calendar_value(&self, value: &Value) -> bool {
        let Some(id) = self.calendar_by else {
            return false;
        };
        value.date().is_some()
            && self.matches_row(|f| {
                f.field != Field::Property(id) || matches_filter(f, Some(value), &[])
            })
    }
}

impl Filter {
    pub fn is_configured(&self) -> bool {
        match (self.op, &self.value) {
            (Operator::IsSet | Operator::IsUnset | Operator::Relative(_), _) => true,
            (_, None) => false,
            (
                Operator::Contains
                | Operator::DoesNotContain
                | Operator::StartsWith
                | Operator::EndsWith,
                Some(Value::Text(text) | Value::Url(text)),
            ) => !text.is_empty(),
            (_, Some(_)) => true,
        }
    }
}

pub(super) fn matches_filter(filter: &Filter, value: Option<&Value>, options: &[Choice]) -> bool {
    matches_filter_at(filter, value, options, Local::now().date_naive())
}

pub fn matches_filter_at(
    filter: &Filter,
    value: Option<&Value>,
    options: &[Choice],
    today: NaiveDate,
) -> bool {
    let value = value.filter(|value| value.is_set());
    match filter.op {
        Operator::Relative(range) => {
            return value
                .and_then(Value::schedule)
                .is_some_and(|schedule| range.matches_schedule(schedule, today));
        }
        Operator::IsSet => return value.is_some(),
        Operator::IsUnset => return value.is_none(),
        Operator::DoesNotContain if value.is_none() => return filter.value.is_some(),
        _ => {}
    }
    let (Some(value), Some(expected)) = (value, filter.value.as_ref()) else {
        return false;
    };
    let compare = || match (value.date(), expected.date()) {
        // An absolute day should match every time of day on that date.
        (Some(left), Some(right)) => Some(left.cmp(&right)),
        _ => value.compare(expected, options),
    };
    match filter.op {
        Operator::Contains
        | Operator::DoesNotContain
        | Operator::StartsWith
        | Operator::EndsWith => match (value, expected) {
            (Value::Text(text), Value::Text(query)) | (Value::Url(text), Value::Url(query)) => {
                let text = text.to_lowercase();
                let query = query.to_lowercase();
                match filter.op {
                    Operator::Contains => text.contains(&query),
                    Operator::DoesNotContain => !text.contains(&query),
                    Operator::StartsWith => text.starts_with(&query),
                    Operator::EndsWith => text.ends_with(&query),
                    _ => unreachable!(),
                }
            }
            (Value::MultiSelect(selected), Value::Select(choice)) => match filter.op {
                Operator::Contains => selected.contains(choice),
                Operator::DoesNotContain => !selected.contains(choice),
                _ => false,
            },
            _ => false,
        },
        Operator::Is => compare() == Some(Ordering::Equal),
        Operator::IsNot => compare().is_some_and(|order| order != Ordering::Equal),
        Operator::Less => compare() == Some(Ordering::Less),
        Operator::Greater => compare() == Some(Ordering::Greater),
        Operator::OnOrBefore => compare().is_some_and(|order| order != Ordering::Greater),
        Operator::OnOrAfter => compare().is_some_and(|order| order != Ordering::Less),
        Operator::IsSet | Operator::IsUnset | Operator::Relative(_) => unreachable!(),
    }
}

impl Collection {
    pub fn record_defaults(&self, view: &View) -> BTreeMap<Id, Value> {
        let mut required = Vec::new();
        view.rules().required(&mut required);
        let mut values = BTreeMap::new();
        for filter in required {
            let Field::Property(id) = filter.field else {
                continue;
            };
            let Some(property) = self.property(id) else {
                continue;
            };
            if property.kind.is_read_only() {
                continue;
            }
            if let Operator::Relative(relative) = filter.op {
                if property.kind == PropertyKind::Date
                    && let Some(day) = relative.single_day(Local::now().date_naive())
                {
                    values.insert(id, Value::Date(day));
                }
                continue;
            }
            let Some(value) = &filter.value else {
                continue;
            };
            match (filter.op, property.kind, value) {
                (Operator::Contains, PropertyKind::MultiSelect, Value::Select(choice))
                    if property.options.iter().any(|option| option.id == *choice) =>
                {
                    let entry = values
                        .entry(id)
                        .or_insert_with(|| Value::MultiSelect(Vec::new()));
                    if let Value::MultiSelect(ids) = entry
                        && !ids.contains(choice)
                    {
                        ids.push(*choice);
                    }
                }
                (Operator::Is, kind, value)
                    if kind != PropertyKind::Relation && valid_property_value(property, value) =>
                {
                    values.insert(id, value.clone());
                }
                _ => {}
            }
        }
        values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn relative_days_include_overlapping_ranges_and_bounded_recurrences() {
        use RelativeDate::*;
        let today = test_day(2026, 12, 14);
        let recurring =
            Schedule::parse("2026-12-06 10:00 → 2026-12-07 11:00 · Weekly · until 2026-12-13")
                .unwrap();
        let check = |relative, value: &Value| {
            matches_filter_at(
                &Filter {
                    field: Field::Title,
                    op: Operator::Relative(relative),
                    value: None,
                },
                Some(value),
                &[],
                today,
            )
        };
        assert!(check(Today, &recurring));
        assert!(!check(Tomorrow, &recurring));
        assert!(check(ThisWeek, &recurring));
        assert!(!check(NextWeek, &recurring));
        let interval = Schedule::parse("2026-11-08 → 2027-02-05").unwrap();
        assert!(check(NextMonth, &interval));
        assert!(check(LastMonth, &interval));
        assert!(check(BeforeToday, &interval));
        assert!(!check(AfterToday, &interval));
        assert!(!check(NextDays(0), &interval));
    }

    #[test]
    fn calendar_boundaries_are_local_monday_based_and_cross_years() {
        use RelativeDate::*;
        let sunday = test_day(2023, 12, 31);
        let monday = test_day(2024, 1, 1);
        assert!(LastWeek.matches(sunday, monday));
        assert!(LastMonth.matches(sunday, monday));
        assert!(NextWeek.matches(monday, sunday));
        assert!(NextMonth.matches(monday, sunday));
        assert!(ThisWeek.matches(test_day(2024, 1, 7), monday));
        assert!(!ThisWeek.matches(test_day(2024, 1, 8), monday));
        assert!(ThisMonth.matches(test_day(2024, 2, 29), test_day(2024, 2, 1)));
        assert!(PastDays(7).matches(test_day(2023, 12, 26), monday));
        assert!(!PastDays(7).matches(test_day(2023, 12, 25), monday));
        assert!(NextDays(7).matches(test_day(2024, 1, 7), monday));
        assert!(!NextDays(7).matches(test_day(2024, 1, 8), monday));
        assert!(NextDays(1).matches(monday, monday));
        assert!(PastDays(1).matches(monday, monday));
        assert!(!Tomorrow.matches(monday, monday));
        assert!(!BeforeToday.matches(monday, monday));
        assert!(!AfterToday.matches(monday, monday));
        assert!(Today.matches(monday, monday));
    }

    fn group(mode: FilterMode, filters: Vec<Filter>) -> FilterGroup {
        FilterGroup {
            mode,
            filters,
            groups: vec![],
        }
    }

    #[test]
    fn nested_logic_skips_unfinished_rules_and_never_guesses_or_defaults() -> anyhow::Result<()> {
        let mut db = Collection::new("Tasks");
        let status = db.properties[0].id;
        let done = db.properties[0].options[2].id;
        let priority = db.add_property("Priority", PropertyKind::Number);
        let mut pages = SharedMap::default();
        let ready = db.add_record(&mut pages, "A");
        let waiting = db.add_record(&mut pages, "B");
        let done_too_late = db.add_record(&mut pages, "C");
        let idle = db.add_record(&mut pages, "D");
        for id in [ready, waiting, done_too_late] {
            db.records
                .get_mut(&id)
                .unwrap()
                .insert(status, Value::Select(done));
        }
        for id in [ready, idle] {
            db.records
                .get_mut(&id)
                .unwrap()
                .insert(priority, Value::Number(4.0));
        }
        let mut view = db.views[0].clone();
        view.filters.push(Filter {
            field: Field::Property(status),
            op: Operator::Is,
            value: Some(Value::Select(done)),
        });
        let filter = Filter {
            field: Field::Property(priority),
            op: Operator::Is,
            value: Some(Value::Number(4.0)),
        };
        let mut alternatives = group(FilterMode::Any, vec![filter]);
        alternatives.groups.push(group(
            FilterMode::All,
            vec![
                Filter {
                    field: Field::Title,
                    op: Operator::Is,
                    value: Some(Value::Text("B".into())),
                },
                Filter {
                    field: Field::Property(priority),
                    op: Operator::IsUnset,
                    value: None,
                },
            ],
        ));
        alternatives.groups.push(group(
            FilterMode::All,
            vec![Filter {
                field: Field::Title,
                op: Operator::StartsWith,
                value: Some(Value::Text(String::new())),
            }],
        ));
        view.groups.push(alternatives);
        let mut restored: View = serde_json::from_str(&serde_json::to_string(&view)?)?;
        assert_eq!(view, restored);
        assert_eq!(restored.configured_filters().count(), 4);
        assert_eq!(
            db.rows(&pages, &restored, &ComputedValues::default()),
            [ready, waiting]
        );
        assert_eq!(
            db.record_defaults(&restored),
            BTreeMap::from([(status, Value::Select(done))])
        );
        restored.retain_filters(|filter| filter.field != Field::Title);
        assert_eq!(
            db.rows(&pages, &restored, &ComputedValues::default()),
            [ready, waiting, done_too_late]
        );
        restored.retain_filters(|filter| filter.op != Operator::IsUnset);
        assert_eq!(db.record_defaults(&restored)[&priority], Value::Number(4.0));
        restored.visit_filters_mut(|filter| {
            if filter.field == Field::Property(priority) {
                filter.op = Operator::IsUnset;
            }
        });
        assert_eq!(
            db.rows(&pages, &restored, &ComputedValues::default()),
            [waiting, done_too_late]
        );
        Ok(())
    }

    #[test]
    fn calendar_creation_evaluates_nested_date_constraints_and_empty_branches() {
        let mut db = Collection::new("Events");
        let date = db.add_property("Starts", PropertyKind::Date);
        let mut view = db.views[0].clone();
        view.calendar_by = Some(date);
        let day = Local::now().date_naive();
        let tomorrow = day.succ_opt().unwrap();
        let relative = Filter {
            field: Field::Property(date),
            op: Operator::Relative(RelativeDate::Tomorrow),
            value: None,
        };
        view.groups.push(group(FilterMode::Any, vec![relative]));
        view.groups[0].groups.push(group(FilterMode::All, vec![]));
        assert!(!view.accepts_calendar_date(day));
        assert!(view.accepts_calendar_date(tomorrow));
        let mut range = Schedule::new(day);
        range.end = Some(tomorrow);
        assert!(view.accepts_calendar_value(&range.value()));
        assert!(!view.accepts_calendar_value(&Value::Checkbox(false)));
        assert_eq!(
            db.record_defaults(&view).get(&date),
            Some(&Value::Date(tomorrow))
        );
        view.groups[0].filters.push(Filter {
            field: Field::Title,
            op: Operator::IsSet,
            value: None,
        });
        assert!(view.accepts_calendar_date(day));
        assert!(db.record_defaults(&view).is_empty());
    }
}
