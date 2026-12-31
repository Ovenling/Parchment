//! Recheck saved references before any changes. Only template insertion can
//! fail after that point, so only those rules need a full staged notebook.
use super::*;
use crate::database::{
    Collection, Field, Operator, Property, PropertyKind, RelativeDate, valid_property_value,
};

fn database(w: &Workspace, id: Id) -> Result<&Collection> {
    w.collections
        .get(&id)
        .filter(|_| !w.is_hidden(id))
        .context("Choose an available database")
}

fn editable(db: &Collection, id: Id) -> Result<&Property> {
    db.property(id)
        .filter(|p| !p.archived && !p.kind.is_read_only())
        .context("Choose an editable property")
}

fn condition(db: &Collection, filter: &Filter) -> Result<()> {
    use Operator::*;
    let property = match filter.field {
        Field::Property(id) => Some(editable(db, id)?),
        Field::Title => None,
    };
    let kind = property.map_or(PropertyKind::Text, |p| p.kind);
    ensure!(filter.is_configured(), "Enter a condition value");
    let compatible = match filter.op {
        IsSet | IsUnset => true,
        Relative(range) => {
            kind == PropertyKind::Date
                && !matches!(range, RelativeDate::PastDays(0) | RelativeDate::NextDays(0))
        }
        op => match (kind, filter.value.as_ref()) {
            // A URL filter can contain just a fragment of a valid URL.
            (PropertyKind::Text, Some(Value::Text(_)))
            | (PropertyKind::Url, Some(Value::Url(_))) => matches!(
                op,
                Is | IsNot | Contains | DoesNotContain | StartsWith | EndsWith
            ),
            (PropertyKind::MultiSelect, Some(Value::Select(id))) => {
                matches!(op, Contains | DoesNotContain)
                    && property.is_some_and(|p| p.options.iter().any(|option| option.id == *id))
            }
            (_, Some(v)) if property.is_some_and(|p| valid_property_value(p, v)) => match kind {
                PropertyKind::Checkbox | PropertyKind::Select => matches!(op, Is | IsNot),
                PropertyKind::Number | PropertyKind::Date => {
                    matches!(op, Is | IsNot | Less | Greater | OnOrBefore | OnOrAfter)
                }
                _ => false,
            },
            _ => false,
        },
    };
    ensure!(
        compatible,
        "Check the condition operator and value for this property"
    );
    Ok(())
}

fn check_value(w: &Workspace, field: &Property, value: &Value) -> Result<()> {
    ensure!(
        valid_property_value(field, value),
        "The value no longer fits the property “{}”",
        field.name
    );
    if let Value::Relation(ids) = value {
        let target = database(w, field.relation_target.context("Missing relation target")?)?;
        ensure!(
            ids.iter()
                .all(|id| target.records.contains_key(id) && !w.is_hidden(*id)),
            "Choose available records in the related database"
        );
    }
    Ok(())
}

impl Rule {
    fn needs_record(&self) -> bool {
        !matches!(self.trigger, Trigger::Scheduled(_)) || !self.conditions.is_empty()
    }

    pub(super) fn validate_conditions(&self, w: &Workspace) -> Result<()> {
        let db = database(w, self.database)?;
        match self.trigger {
            Trigger::Created => {}
            Trigger::Changed(id) => {
                editable(db, id)?;
            }
            Trigger::Date(id) => {
                ensure!(
                    editable(db, id)?.kind == PropertyKind::Date,
                    "Choose a date property"
                );
            }
            Trigger::Scheduled(schedule) => ensure!(schedule.valid(), "Choose a valid schedule"),
        }
        for (i, filter) in self.conditions.iter().enumerate() {
            condition(db, filter).with_context(|| format!("Condition {}", i + 1))?;
        }
        Ok(())
    }

    pub fn validate(&self, w: &Workspace) -> Result<()> {
        ensure!(!self.name.trim().is_empty(), "Enter an automation name");
        self.validate_conditions(w)?;
        ensure!(!self.actions.is_empty(), "Add an action");
        for (i, action) in self.actions.iter().enumerate() {
            self.validate_action(w, action)
                .with_context(|| format!("Action {}", i + 1))?;
        }
        Ok(())
    }

    fn validate_action(&self, w: &Workspace, action: &Action) -> Result<()> {
        match action {
            Action::Create {
                database: target, ..
            } => {
                database(w, *target)?;
            }
            Action::Template(id) => {
                let template = w
                    .library
                    .templates
                    .get(id)
                    .context("Choose an existing template")?;
                let (owner, defaults) = template
                    .bundle
                    .record
                    .as_ref()
                    .context("Choose a record template")?;
                let target = database(w, *owner)?;
                for (property, value) in defaults {
                    let field = target
                        .property(*property)
                        .context("The template references a removed property")?;
                    check_value(w, field, value)?;
                }
            }
            Action::Set { property, value } => {
                ensure!(
                    self.needs_record(),
                    "Add a condition to select records for this scheduled action"
                );
                let field = editable(&w.collections[&self.database], *property)?;
                ensure!(
                    field.kind != PropertyKind::Files,
                    "Choose a property other than Files"
                );
                if let Some(v) = value {
                    check_value(w, field, v)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn execute(
        &self,
        w: &mut Workspace,
        record: Option<Id>,
        now: NaiveDateTime,
    ) -> Result<String> {
        self.validate(w)?;
        ensure!(
            self.needs_record() == record.is_some(),
            "Unexpected automation target"
        );
        let title = if let Some(id) = record {
            w.check_records(self.database, &[id])?;
            for action in &self.actions {
                if let Action::Set {
                    value: Some(Value::Relation(targets)),
                    ..
                } = action
                {
                    ensure!(!targets.contains(&id), "A record cannot link to itself");
                }
            }
            w.pages[&id].display_title().to_owned()
        } else {
            String::new()
        };
        let date = now.date().to_string();
        // Expand the title last. Tokens inside user-authored page titles are literal.
        let expand = |s: &str| s.replace("{{date}}", &date).replace("{{title}}", &title);
        let mut copy = self
            .actions
            .iter()
            .any(|a| matches!(a, Action::Template(_)))
            .then(|| w.clone());
        let staged = copy.as_mut().unwrap_or(w);
        let mut summary = Vec::new();
        for action in &self.actions {
            match action {
                Action::Create { database, title } => {
                    let db = staged
                        .collections
                        .get_mut(database)
                        .context("Missing destination database")?;
                    db.add_record(&mut staged.pages, expand(title));
                    summary.push(format!("Created a record in {}", db.name));
                }
                Action::Template(id) => {
                    let name = expand(&staged.library.templates[id].name);
                    let created = staged.use_template(*id, None)?;
                    staged
                        .pages
                        .get_mut(&created)
                        .context("Missing template record")?
                        .title = name.clone();
                    summary.push(format!("Created {name} from a template"));
                }
                Action::Set { property, value } => {
                    let id = record.context("Missing trigger record")?;
                    let field = staged.collections[&self.database]
                        .property(*property)
                        .context("Missing property")?;
                    let mut inverse = crate::database::inverse::Changes::default();
                    if field.inverse.is_some() {
                        inverse.collect(
                            field,
                            id,
                            staged.collections[&self.database].records[&id].get(property),
                            value.as_ref(),
                        );
                    }
                    let field = field.name.clone();
                    let row = staged
                        .collections
                        .get_mut(&self.database)
                        .and_then(|db| db.records.get_mut(&id))
                        .context("Missing record")?;
                    if let Some(v) = value {
                        let next = match v {
                            Value::Text(text) => Value::Text(expand(text)),
                            _ => v.clone(),
                        };
                        row.insert(*property, next);
                        summary.push(format!("Set {field}"));
                    } else {
                        row.remove(property);
                        summary.push(format!("Cleared {field}"));
                    }
                    inverse.apply(staged);
                }
            }
        }
        if let Some(staged) = copy {
            staged
                .validate()
                .context("Check the automation values and links")?;
            *w = staged;
        }
        Ok(summary.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Workspace, Rule, Id, Id) {
        let mut w = Workspace::default();
        let mut db = Collection::new("Tasks");
        let field = db.add_property("Notes", PropertyKind::Text);
        let record = db.add_record(&mut w.pages, "Bake {{date}}");
        let now = "2026-12-13T10:00:00".parse().unwrap();
        let mut rule = Rule::new(db.id, now);
        rule.name = "Task review".into();
        rule.actions.push(Action::Set {
            property: field,
            value: Some(Value::Text("{{title}} on {{date}}".into())),
        });
        w.collections.insert(db.id, db);
        (w, rule, record, field)
    }

    #[test]
    fn actions_expand_placeholders_clear_and_ignore_view_defaults() -> Result<()> {
        let (mut w, mut rule, record, field) = setup();
        let db = w.collections.get_mut(&rule.database).unwrap();
        db.views[0].filters.push(Filter {
            field: Field::Property(field),
            op: Operator::Is,
            value: Some(Value::Text("View default".into())),
        });
        rule.actions.push(Action::Create {
            database: rule.database,
            title: "Follow up on {{title}}".into(),
        });
        rule.execute(&mut w, Some(record), rule.since)?;
        let rows = &w.collections[&rule.database].records;
        assert_eq!(
            rows[&record][&field],
            Value::Text("Bake {{date}} on 2026-12-13".into())
        );
        let new = *rows.keys().find(|&&id| id != record).unwrap();
        assert_eq!(w.pages[&new].title, "Follow up on Bake {{date}}");
        assert!(!rows[&new].contains_key(&field));
        rule.actions = vec![Action::Set {
            property: field,
            value: None,
        }];
        rule.execute(&mut w, Some(record), rule.since)?;
        assert!(!w.collections[&rule.database].records[&record].contains_key(&field));
        Ok(())
    }

    #[test]
    fn invalid_self_relation_rolls_back_earlier_actions() -> Result<()> {
        let (mut w, mut rule, record, _) = setup();
        let link = w
            .collections
            .get_mut(&rule.database)
            .unwrap()
            .add_relation("Parent", rule.database);
        rule.actions.push(Action::Create {
            database: rule.database,
            title: "Discard me".into(),
        });
        rule.actions.push(Action::Set {
            property: link,
            value: Some(Value::Relation(vec![record])),
        });
        // The target depends on the trigger record and cannot be checked at save time.
        rule.validate(&w)?;
        let before = w.clone();
        assert!(rule.execute(&mut w, Some(record), rule.since).is_err());
        assert_eq!(w, before);
        Ok(())
    }

    #[test]
    fn conditions_and_actions_reject_stale_fields_and_values() -> Result<()> {
        let (mut w, mut rule, record, field) = setup();
        let property = &w.collections[&rule.database].properties[0];
        rule.conditions.push(Filter {
            field: Field::Property(property.id),
            op: Operator::Is,
            value: Some(Value::Select(property.options[0].id)),
        });
        rule.validate(&w)?;
        w.collections.get_mut(&rule.database).unwrap().properties[0]
            .options
            .remove(0);
        assert!(rule.validate_conditions(&w).is_err());
        rule.conditions.clear();
        let properties = &mut w.collections.get_mut(&rule.database).unwrap().properties;
        properties.iter_mut().find(|p| p.id == field).unwrap().kind = PropertyKind::Number;
        assert!(rule.execute(&mut w, Some(record), rule.since).is_err());
        rule.trigger = Trigger::Date(field);
        assert!(rule.validate_conditions(&w).is_err());
        Ok(())
    }

    #[test]
    fn scheduled_template_creates_named_record_from_snapshot() -> Result<()> {
        let (mut w, mut rule, record, field) = setup();
        rule.trigger = Trigger::Scheduled(Schedule::at(rule.since));
        assert!(rule.validate(&w).is_err());
        let saved = Value::Text("Saved notes".into());
        w.collections
            .get_mut(&rule.database)
            .unwrap()
            .records
            .get_mut(&record)
            .unwrap()
            .insert(field, saved.clone());
        let template = w.save_template(record, "Review {{date}}", true)?;
        rule.actions = vec![Action::Template(template)];
        rule.execute(&mut w, None, rule.since)?;
        let rows = &w.collections[&rule.database].records;
        let created = *rows.keys().find(|&&id| id != record).unwrap();
        assert_eq!(w.pages[&created].title, "Review 2026-12-13");
        assert_eq!(rows[&created][&field], saved);
        w.delete_property(rule.database, field)?;
        assert!(rule.validate(&w).is_err());
        w.library.templates.remove(&template);
        assert!(rule.validate(&w).is_err());
        Ok(())
    }
}
