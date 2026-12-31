use super::*;
use crate::database::{
    Choice, computed::Rollup, formula::Formula, valid_property_value, visual::Visual,
};

fn visible(w: &Workspace, id: Id) -> Result<&Collection> {
    w.collections
        .get(&id)
        .filter(|_| !w.is_hidden(id))
        .context("Database not found")
}

pub(super) fn create(w: &mut Workspace, args: &Json) -> Result<Json> {
    let mut db = Collection::new(name_arg(args, "name")?);
    db.parent = parent(w, args)?;
    let id = db.id;
    w.collections.insert(id, db);
    read::database(w, id, (0, 1))
}

fn by_name(db: &Collection, key: &str) -> Result<Id> {
    if let Ok(id) = key.parse::<Id>()
        && db.property(id).is_some_and(|p| !p.archived)
    {
        return Ok(id);
    }
    let mut fields = db
        .properties
        .iter()
        .filter(|p| !p.archived && p.name == key);
    let id = fields
        .next()
        .with_context(|| format!("Unknown property: {key}"))?
        .id;
    ensure!(fields.next().is_none(), "Ambiguous property. Use its UUID.");
    Ok(id)
}

fn choice(p: &Property, value: &Json) -> Result<Id> {
    let name = value.as_str().context("Expected a select label")?;
    let mut found = p.options.iter().filter(|opt| opt.name == name);
    let id = found
        .next()
        .with_context(|| format!("Unknown option in {}", p.name))?
        .id;
    ensure!(found.next().is_none(), "Ambiguous option name");
    Ok(id)
}

fn parse_cell(w: &Workspace, p: &Property, raw: &Json) -> Result<Option<Value>> {
    use PropertyKind as K;
    ensure!(
        !p.kind.is_read_only() && p.kind != K::Files,
        "{} is read-only for this tool",
        p.name
    );
    if raw.is_null() {
        return Ok(None);
    }
    let items = || raw.as_array().context("Expected an array");
    let value = match p.kind {
        K::Number if raw.is_number() => Value::Number(raw.as_f64().context("Invalid number")?),
        K::Checkbox => Value::Checkbox(raw.as_bool().context("Expected a boolean")?),
        K::Select => Value::Select(choice(p, raw)?),
        K::MultiSelect => Value::MultiSelect(
            items()?
                .iter()
                .map(|v| choice(p, v))
                .collect::<Result<_>>()?,
        ),
        K::Relation => {
            let db = visible(w, p.relation_target.context("Missing relation target")?)?;
            let mut ids = Vec::new();
            for value in items()? {
                let id = value
                    .as_str()
                    .context("Expected a related page ID")?
                    .parse::<Id>()?;
                ensure!(
                    db.records.contains_key(&id) && !w.is_hidden(id),
                    "Related record is missing or hidden"
                );
                ids.push(id);
            }
            Value::Relation(ids)
        }
        _ => raw
            .as_str()
            .and_then(|s| Value::parse(p.kind, s))
            .with_context(|| format!("Invalid {} value for {}", p.kind.label(), p.name))?,
    };
    ensure!(
        valid_property_value(p, &value),
        "Invalid value for {}",
        p.name
    );
    Ok(Some(value))
}

pub(super) fn record(w: &mut Workspace, args: &Json, create: bool) -> Result<Json> {
    let id = key(args, "database_id")?;
    let db = visible(w, id)?;
    let title = args
        .get("title")
        .map(|_| name_arg(args, "title"))
        .transpose()?;
    let existing = if create {
        None
    } else {
        let row = key(args, "page_id")?;
        ensure!(
            db.records.contains_key(&row),
            "This record belongs to another database"
        );
        writable(w, row)?;
        Some(row)
    };
    let mut changes = std::collections::BTreeMap::new();
    if let Some(fields) = args.get("fields") {
        for (name, raw) in fields.as_object().context("Expected a fields object")? {
            let field = by_name(db, name)?;
            let property = db.property(field).unwrap();
            let value = parse_cell(w, property, raw)?;
            if let Some(Value::Relation(ids)) = &value {
                ensure!(
                    existing.is_none_or(|row| !ids.contains(&row)),
                    "A record cannot link to itself"
                );
            }
            // A paired relation also writes back to the other record.
            if property.inverse.is_some() {
                let was = existing.and_then(|row| db.records[&row].get(&field));
                for entry in was.into_iter().chain(value.as_ref()) {
                    if let Value::Relation(ids) = entry {
                        for &id in ids {
                            writable(w, id)?;
                        }
                    }
                }
            }
            ensure!(changes.insert(field, value).is_none(), "Duplicate property");
        }
    }
    ensure!(
        title.is_some() || !changes.is_empty(),
        "Supply a title or fields"
    );
    let db = w.collections.get_mut(&id).unwrap();
    let row = if let Some(row) = existing {
        if let Some(title) = title {
            w.pages.get_mut(&row).unwrap().title = title;
        }
        row
    } else {
        db.add_record(&mut w.pages, title.context("Missing title")?)
    };
    let cells = db.records.get_mut(&row).unwrap();
    for (field, value) in changes {
        if let Some(v) = value {
            cells.insert(field, v);
        } else {
            cells.remove(&field);
        }
    }
    Ok(json!({"page_id":row,"database_id":id,"title":w.item_name(row)}))
}

pub(super) fn edit(w: &mut Workspace, args: &Json) -> Result<Json> {
    let id = key(args, "database_id")?;
    visible(w, id)?;
    match str_arg(args, "action")? {
        "rename" => {
            only(args, &["database_id", "action", "name"])?;
            w.collections.get_mut(&id).unwrap().name = name_arg(args, "name")?;
            Ok(json!({"database_id":id,"name":w.collections[&id].name}))
        }
        "add_property" => property(w, id, args, true),
        "edit_property" => property(w, id, args, false),
        "delete_property" => {
            only(args, &["database_id", "action", "property_id"])?;
            let property = key(args, "property_id")?;
            let db = &w.collections[&id];
            let p = db
                .property(property)
                .filter(|p| !p.archived)
                .context("Unknown property")?;
            guard_cells(w, db, p)?;
            w.delete_property(id, property)?;
            Ok(json!({"database_id":id,"deleted_property":property}))
        }
        "add_view" => view(w, id, args, true),
        "edit_view" => view(w, id, args, false),
        "delete_view" => {
            only(args, &["database_id", "action", "view_id"])?;
            let view = key(args, "view_id")?;
            let db = &w.collections[&id];
            ensure!(db.views.len() > 1, "Keep at least one view");
            let index = db
                .views
                .iter()
                .position(|v| v.id == view)
                .context("Unknown view")?;
            for page in w
                .pages
                .values()
                .filter(|p| p.locked || Some(p.id) == w.library.ai_prompt)
            {
                ensure!(
                    page.find_block(|b| b.kind == BlockKind::DatabaseView { view })
                        .is_none(),
                    "A protected page embeds this view"
                );
            }
            let db = w.collections.get_mut(&id).unwrap();
            db.views.remove(index);
            let replacement = db.views[0].id;
            w.replace_embedded_view(view, replacement);
            Ok(json!({"database_id":id,"deleted_view":view,"replacement":replacement}))
        }
        _ => bail!("Unknown database action"),
    }
}

fn guard_cells(w: &Workspace, db: &Collection, p: &Property) -> Result<()> {
    ensure!(
        !db.records
            .iter()
            .any(|(id, cells)| cells.contains_key(&p.id)
                && (w.pages[id].locked || Some(*id) == w.library.ai_prompt)),
        "This property contains protected values"
    );
    if let Some(target) = p.relation_target {
        visible(w, target)?;
    }
    Ok(())
}

fn property(w: &mut Workspace, id: Id, args: &Json, create: bool) -> Result<Json> {
    only(
        args,
        &[
            "database_id",
            "action",
            "property_id",
            "type",
            "name",
            "options",
            "target_database_id",
            "formula",
            "rollup",
        ],
    )?;
    let db = &w.collections[&id];
    let previous = db.properties.clone();
    let old = if create {
        ensure!(
            args.get("property_id").is_none(),
            "New properties receive a fresh ID"
        );
        None
    } else {
        Some(
            db.property(key(args, "property_id")?)
                .filter(|p| !p.archived)
                .context("Unknown property")?,
        )
    };
    let name = args
        .get("name")
        .map(|_| name_arg(args, "name"))
        .transpose()?;
    if let Some(name) = &name {
        ensure!(
            !db.properties
                .iter()
                .any(|p| p.name == *name && old.is_none_or(|o| p.id != o.id)),
            "Property already exists"
        );
    }
    let kind = if args.get("type").is_some() {
        let label = str_arg(args, "type")?;
        PropertyKind::ALL
            .into_iter()
            .find(|p| p.label().eq_ignore_ascii_case(label))
            .context("Unknown property type")?
    } else {
        old.context("New properties require a type")?.kind
    };
    let target = if args.get("target_database_id").is_some() {
        ensure!(
            kind == PropertyKind::Relation,
            "Only relations take target_database_id"
        );
        Some(key(args, "target_database_id")?)
    } else if kind == PropertyKind::Relation {
        Some(
            old.and_then(|p| p.relation_target)
                .context("A relation requires target_database_id")?,
        )
    } else {
        None
    };
    if let Some(target) = target {
        visible(w, target)?;
    }
    let mut cleared = 0;
    let field = if let Some(p) = old {
        let property = p.id;
        if p.kind != kind || target != p.relation_target {
            guard_cells(w, db, p)?;
            cleared = w.change_property_type(id, property, kind, target)?;
        }
        property
    } else {
        let db = w.collections.get_mut(&id).unwrap();
        let name = name.clone().context("New properties require a name")?;
        match target {
            Some(target) => db.add_relation(name, target),
            None => db.add_property(name, kind),
        }
    };
    let db = w.collections.get_mut(&id).unwrap();
    let formula = args
        .get("formula")
        .map(|_| -> Result<_> {
            ensure!(
                kind == PropertyKind::Formula,
                "Only formula properties take a formula"
            );
            Formula::parse(str_arg(args, "formula")?, |label| {
                by_name(db, label).map_err(|e| e.to_string())
            })
            .map_err(anyhow::Error::msg)
        })
        .transpose()?;
    let p = db.properties.iter_mut().find(|p| p.id == field).unwrap();
    if let Some(name) = name {
        p.name = name;
    }
    if let Some(options) = args.get("options") {
        ensure!(
            matches!(kind, PropertyKind::Select | PropertyKind::MultiSelect),
            "Only select properties take options"
        );
        for option in options
            .as_array()
            .context("Expected an array of choice labels")?
        {
            let option = option.as_str().context("Expected an option label")?.trim();
            ensure!(
                !option.is_empty() && option.len() <= 256,
                "Invalid option label"
            );
            if !p.options.iter().any(|o| o.name == option) {
                p.options.push(Choice::new(option));
            }
        }
    }
    if let Some(f) = formula {
        ensure!(
            !f.references().contains(&field),
            "A formula cannot reference itself"
        );
        p.formula = Some(f);
    }
    if let Some(rollup) = args.get("rollup") {
        ensure!(
            kind == PropertyKind::Rollup,
            "Only rollup properties take a rollup"
        );
        only(rollup, &["relation", "target", "operation"])?;
        p.rollup = Some(serde_json::from_value::<Rollup>(rollup.clone())?);
    }
    ensure!(
        kind != PropertyKind::Formula || p.formula.is_some(),
        "Provide a formula"
    );
    ensure!(
        kind != PropertyKind::Rollup || p.rollup.is_some(),
        "Provide a rollup"
    );
    db.repair_formula_views(&previous);
    Ok(json!({"database_id":id,"property_id":field,"cleared_cells":cleared}))
}

fn view(w: &mut Workspace, id: Id, args: &Json, create: bool) -> Result<Json> {
    only(
        args,
        &[
            "database_id",
            "action",
            "view_id",
            "name",
            "layout",
            "columns",
            "group_by",
            "calendar_by",
        ],
    )?;
    let db = w.collections.get_mut(&id).unwrap();
    let layout = args
        .get("layout")
        .map(|_| -> Result<_> {
            let label = str_arg(args, "layout")?;
            Layout::ALL
                .into_iter()
                .find(|l| l.label().eq_ignore_ascii_case(label))
                .context("Unknown view layout")
        })
        .transpose()?;
    let view = if create {
        ensure!(
            args.get("view_id").is_none(),
            "New views receive a fresh ID"
        );
        db.add_view(name_arg(args, "name")?, layout.unwrap_or(Layout::Table))
    } else {
        key(args, "view_id")?
    };
    let v = db
        .views
        .iter_mut()
        .find(|v| v.id == view)
        .context("Unknown view")?;
    if args.get("name").is_some() {
        v.name = name_arg(args, "name")?;
    }
    if let Some(layout) = layout
        && v.layout != layout
    {
        v.layout = layout;
        v.visual = Visual::for_layout(layout, &db.properties);
    }
    if let Some(items) = args.get("columns") {
        let columns: Vec<Id> = serde_json::from_value(items.clone())?;
        let mut unique = BTreeSet::new();
        ensure!(
            columns.iter().all(|column| unique.insert(*column)
                && db.properties.iter().any(|p| p.id == *column && !p.archived)),
            "Unknown, archived or duplicated column"
        );
        for old in v.columns.clone() {
            if !unique.contains(&old) {
                v.hide_column(old);
            }
        }
        v.columns = columns;
    }
    if args.get("group_by").is_some() {
        v.group_by = Some(key(args, "group_by")?);
    }
    if args.get("calendar_by").is_some() {
        v.calendar_by = Some(key(args, "calendar_by")?);
    }
    Ok(json!({"database_id":id,"view_id":view}))
}
