//! Convert chat references to a disposable native View. Both tool queries
//! and cards use Collection::rows, including its computed-field ordering.
use super::*;
use crate::database::{
    Field, Filter, FilterGroup, FilterMode, Operator, RelativeDate, Sort,
    visual::{Chart, Visual},
};

fn named<'a, T: 'a>(
    name: &str,
    items: impl Iterator<Item = &'a T>,
    id: impl Fn(&T) -> Id,
    label: impl Fn(&T) -> &str,
) -> Result<&'a T> {
    let key = name.trim();
    let uuid = key.parse::<Id>().ok();
    let mut matches = items.filter(|item| match uuid {
        Some(target) => id(item) == target,
        None => label(item).trim().eq_ignore_ascii_case(key),
    });
    let item = matches
        .next()
        .with_context(|| format!("Unknown field or value “{key}”"))?;
    ensure!(matches.next().is_none(), "“{key}” is ambiguous. Use an ID.");
    Ok(item)
}

pub(super) fn property<'a>(db: &'a Collection, name: &str) -> Result<&'a Property> {
    named(
        name,
        db.properties.iter().filter(|p| !p.archived),
        |p| p.id,
        |p| &p.name,
    )
}

pub(super) fn field(db: &Collection, view: &View, name: &str) -> Result<Field> {
    if ["Name", "Title", view.title_label()]
        .iter()
        .any(|t| t.eq_ignore_ascii_case(name.trim()))
    {
        return Ok(Field::Title);
    }
    Ok(Field::Property(property(db, name)?.id))
}

fn key(s: &str) -> String {
    s.trim().to_ascii_lowercase().replace([' ', '-'], "_")
}

fn operator(op: &str, value: &str) -> Result<Operator> {
    use Operator::*;
    use RelativeDate::*;
    let days = || {
        value
            .parse::<u16>()
            .ok()
            .filter(|&d| d > 0)
            .context("Use a positive day count")
    };
    Ok(match key(op).as_str() {
        "" | "=" | "==" | "eq" | "is" | "equals" => Is,
        "!=" | "ne" | "is_not" | "not_equals" => IsNot,
        "contains" => Contains,
        "not_contains" | "does_not_contain" => DoesNotContain,
        "starts_with" => StartsWith,
        "ends_with" => EndsWith,
        "<" | "lt" | "less" | "less_than" | "before" => Less,
        ">" | "gt" | "greater" | "greater_than" | "after" => Greater,
        "<=" | "lte" | "on_or_before" => OnOrBefore,
        ">=" | "gte" | "on_or_after" => OnOrAfter,
        "is_set" | "is_not_empty" => IsSet,
        "is_unset" | "is_empty" => IsUnset,
        "today" => Relative(Today),
        "yesterday" => Relative(Yesterday),
        "tomorrow" => Relative(Tomorrow),
        "before_today" => Relative(BeforeToday),
        "after_today" => Relative(AfterToday),
        "this_week" => Relative(ThisWeek),
        "next_week" => Relative(NextWeek),
        "last_week" => Relative(LastWeek),
        "this_month" => Relative(ThisMonth),
        "next_month" => Relative(NextMonth),
        "last_month" => Relative(LastMonth),
        "past_days" => Relative(PastDays(days()?)),
        "next_days" => Relative(NextDays(days()?)),
        _ => bail!("Unknown filter operation “{op}”"),
    })
}

fn filter(db: &Collection, view: &View, name: &str, op: &str, value: &str) -> Result<Filter> {
    use Operator::*;
    let field = field(db, view, name)?;
    let prop = match field {
        Field::Title => None,
        Field::Property(id) => db.property(id),
    };
    let kind = prop.map_or(Kind::Text, |p| p.result_kind(&db.properties));
    let mut op = operator(op, value)?;
    let expected = if matches!(op, IsSet | IsUnset) {
        None
    } else {
        let scalar = matches!(op, Is | IsNot);
        let comparable = scalar || matches!(op, Less | Greater | OnOrBefore | OnOrAfter);
        match kind {
            Kind::Date | Kind::Created | Kind::Edited => {
                if matches!(op, Relative(_)) {
                    None
                } else {
                    ensure!(comparable, "Unsupported date filter");
                    Some(Cell::Date(
                        value.trim().parse().context("Use a YYYY-MM-DD date")?,
                    ))
                }
            }
            Kind::Text | Kind::AiSummary | Kind::Url => {
                ensure!(
                    scalar || matches!(op, Contains | DoesNotContain | StartsWith | EndsWith),
                    "Unsupported text filter"
                );
                Some(if kind == Kind::Url {
                    Cell::Url(value.into())
                } else {
                    Cell::Text(value.into())
                })
            }
            Kind::Checkbox => {
                ensure!(scalar, "Compare a checkbox with true or false");
                Some(Cell::Checkbox(match key(value).as_str() {
                    "true" | "yes" | "1" | "checked" => true,
                    "false" | "no" | "0" | "unchecked" => false,
                    _ => bail!("Compare a checkbox with true or false"),
                }))
            }
            Kind::Select | Kind::MultiSelect => {
                if kind == Kind::MultiSelect {
                    op = match op {
                        Is | Contains => Contains,
                        IsNot | DoesNotContain => DoesNotContain,
                        _ => bail!("Choose a single option for a multi-select filter"),
                    };
                } else {
                    ensure!(scalar, "Use is or is not with a select property");
                }
                let option = named(
                    value,
                    prop.context("Missing option field")?.options.iter(),
                    |c| c.id,
                    |c| &c.name,
                )?;
                Some(Cell::Select(option.id))
            }
            Kind::Number | Kind::AutoId | Kind::Rollup | Kind::Formula => {
                ensure!(comparable, "Unsupported number filter");
                let n = value
                    .trim()
                    .parse::<f64>()
                    .context("Use a numeric comparison value")?;
                ensure!(n.is_finite(), "Use a finite number");
                Some(Cell::Number(n))
            }
            Kind::Relation | Kind::Files => bail!("Use is_set or is_unset for relations and files"),
        }
    };
    let result = Filter {
        field,
        op,
        value: expected,
    };
    ensure!(result.is_configured(), "Enter a filter value");
    Ok(result)
}

pub(super) fn measure(db: &Collection, spec: &Spec) -> Result<Option<(Id, Calculation)>> {
    let operation = spec.operation.as_deref().map(key).unwrap_or_else(|| {
        if spec.property.is_some() {
            "sum".into()
        } else {
            "count".into()
        }
    });
    let op = match operation.as_str() {
        "count" | "records" => return Ok(None),
        "sum" => Calculation::Sum,
        "avg" | "average" | "mean" => Calculation::Average,
        "min" | "minimum" => Calculation::Min,
        "max" | "maximum" => Calculation::Max,
        "count_filled" => Calculation::CountFilled,
        "count_empty" => Calculation::CountEmpty,
        _ => bail!("Unknown calculation “{operation}”"),
    };
    let p = property(
        db,
        spec.property
            .as_deref()
            .context("Choose a property to calculate")?,
    )?;
    ensure!(
        op.supports(p.result_kind(&db.properties)),
        "Choose a numeric property for this calculation"
    );
    Ok(Some((p.id, op)))
}

pub(super) fn collection<'a>(w: &'a Workspace, spec: &Spec) -> Result<&'a Collection> {
    let id = spec.id.context("Choose a database")?;
    w.collections
        .get(&id)
        .filter(|_| !w.is_hidden(id))
        .context("Database unavailable")
}

pub(super) fn resolve(db: &Collection, spec: &Spec) -> Result<View> {
    let mut view = if let Some(name) = &spec.view {
        named(name, db.views.iter(), |v| v.id, |v| &v.name)?.clone()
    } else {
        db.new_view(Id::nil(), "Chat", Layout::Table)
    };
    view.id = Id::nil();
    if let Some(title) = &spec.title {
        view.name.clone_from(title);
    }
    let layout = match spec.kind.as_str() {
        "chart" => Layout::Chart,
        "calendar" => Layout::Calendar,
        "timeline" => Layout::Timeline,
        _ => match spec.layout.as_deref() {
            Some(s) => Layout::ALL
                .into_iter()
                .find(|l| l.label().eq_ignore_ascii_case(s))
                .with_context(|| format!("Unknown database layout “{s}”"))?,
            None => view.layout,
        },
    };
    if view.layout != layout {
        view.layout = layout;
        view.visual = Visual::for_layout(layout, &db.properties);
    }
    if !spec.columns.is_empty() {
        let mut columns = Vec::new();
        let mut title = 0;
        for name in &spec.columns {
            if let Field::Property(id) = field(db, &view, name)? {
                ensure!(!columns.contains(&id), "Duplicate column “{name}”");
                columns.push(id);
            } else {
                title = columns.len();
            }
        }
        view.move_column(
            Field::Title,
            view.columns.first().copied().map(Field::Property),
        );
        view.columns = columns;
        view.move_column(
            Field::Title,
            view.columns.get(title).copied().map(Field::Property),
        );
    }
    if !spec.filters.is_empty() {
        // Preserve an existing OR as a group. Every chat rule narrows the
        // saved result, even for a view with nested filter groups.
        if view.filter_mode == FilterMode::Any {
            view.groups = vec![FilterGroup {
                mode: FilterMode::Any,
                filters: std::mem::take(&mut view.filters),
                groups: std::mem::take(&mut view.groups),
            }];
            view.filter_mode = FilterMode::All;
        }
        for rule in &spec.filters {
            let f = filter(db, &view, &rule.property, &rule.op, &rule.value)?;
            view.filters.push(f);
        }
    }
    if !spec.sorts.is_empty() {
        view.sorts.clear();
        for sort in &spec.sorts {
            let field = field(db, &view, &sort.property)?;
            view.sorts.push(Sort {
                field,
                descending: sort.descending,
            });
        }
    }
    if let Some(group) = spec.group_by.as_deref() {
        let p = property(db, group)?;
        if layout == Layout::Chart
            && matches!(
                p.result_kind(&db.properties),
                Kind::Date | Kind::Created | Kind::Edited
            )
        {
            view.visual.axis_date = Some(p.id);
        } else {
            ensure!(p.kind == Kind::Select, "Group by a select property");
            if matches!(layout, Layout::Table | Layout::List) {
                view.section_by = Some(p.id);
            } else {
                view.group_by = Some(p.id);
            }
            view.visual.axis_date = None;
        }
    }
    if !spec.sorts.is_empty() {
        view.set_manual_order(false);
    }
    match layout {
        Layout::Chart => {
            if spec.kind == "chart"
                && let Some(name) = spec.layout.as_deref()
            {
                view.visual.chart = match key(name).as_str() {
                    "line" => Chart::Line,
                    "pie" => Chart::Pie,
                    "bar" | "bars" => Chart::Bars,
                    "chart" => view.visual.chart,
                    _ => bail!("Choose bars, line or pie"),
                };
            }
            if spec.operation.is_some() || spec.property.is_some() {
                let measure = measure(db, spec)?;
                if let Some((id, _)) = measure {
                    ensure!(
                        db.property(id)
                            .is_some_and(|p| p.result_kind(&db.properties).is_numeric()),
                        "Chart measures must be numeric"
                    );
                }
                view.visual.measure = measure;
            }
        }
        Layout::Calendar | Layout::Timeline => {
            if let Some(name) = spec.property.as_deref() {
                let p = property(db, name)?;
                ensure!(p.kind == Kind::Date, "Choose a date property");
                view.calendar_by = Some(p.id);
            }
            ensure!(view.calendar_by.is_some(), "Choose a date property");
        }
        Layout::Table
            if spec.kind == "metric" || (spec.operation.is_some() && spec.property.is_some()) =>
        {
            if let Some((id, op)) = measure(db, spec)? {
                view.calculations.insert(id, op);
                if !view.columns.contains(&id) && spec.kind == "metric" {
                    view.columns.push(id);
                }
            }
        }
        _ => {}
    }
    Ok(view)
}
