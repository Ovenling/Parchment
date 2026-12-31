//! Read projections carry useful text, IDs, and field names without embedding
//! attachment bytes, covers, archived values, or hidden relation targets.
use super::*;
use crate::{
    fuzzy::{self, Rank},
    storage::searchable_text,
};
use std::collections::BTreeMap;

fn excerpt(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        s.into()
    } else {
        format!("{}…", &s[..s.floor_char_boundary(limit)])
    }
}

fn body(block: &Block) -> String {
    if let Some(widget) = block.widget.as_ref().filter(|x| !x.panels().is_empty()) {
        widget
            .panels()
            .iter()
            .map(|p| p.title.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        searchable_text(block)
    }
}

fn display(w: &Workspace, hidden: &BTreeSet<Id>, property: &Property, value: &Value) -> String {
    if let Value::Relation(ids) = value {
        ids.iter()
            .filter(|id| !hidden.contains(*id))
            .filter_map(|id| w.pages.get(id))
            .map(Page::display_title)
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        crate::database_ui::display_value(property, value, &w.pages)
    }
}

fn description(w: &Workspace, id: Id, database: Option<Id>) -> Json {
    let title = excerpt(w.item_name(id), 512);
    if w.collections.contains_key(&id) {
        json!({"id":id,"database_id":id,"kind":"database","title":title})
    } else {
        let kind = if database.is_some() {
            "record"
        } else if w.library.ai_prompt == Some(id) {
            "system_prompt"
        } else {
            "page"
        };
        let mut data =
            json!({"id":id,"page_id":id,"kind":kind,"title":title,"parent_id":w.parent(id)});
        if let Some(db) = database {
            data["database_id"] = json!(db);
        }
        data
    }
}

pub(super) fn list(w: &Workspace, args: &Json) -> Result<Json> {
    let (offset, limit) = page_range(args, 50)?;
    let kind = args
        .get("kind")
        .map(|_| str_arg(args, "kind"))
        .transpose()?
        .unwrap_or("all");
    ensure!(
        matches!(kind, "all" | "database" | "page" | "record" | "trash"),
        "Unknown item kind"
    );
    let hidden = w.hidden_pages();
    let owners: BTreeMap<_, _> = w
        .collections
        .values()
        .flat_map(|db| db.records.keys().map(|&id| (id, db.id)))
        .collect();
    let mut ids = if kind == "trash" {
        w.trash_items().collect::<Vec<_>>()
    } else {
        w.pages
            .keys()
            .copied()
            .filter(|id| {
                !hidden.contains(id)
                    && match kind {
                        "database" => false,
                        "page" => !owners.contains_key(id),
                        "record" => owners.contains_key(id),
                        _ => true,
                    }
            })
            .chain(
                w.collections
                    .keys()
                    .copied()
                    .filter(|&id| matches!(kind, "all" | "database") && !w.is_hidden(id)),
            )
            .collect::<Vec<_>>()
    };
    ids.sort_by_cached_key(|&id| w.item_name(id).to_lowercase());
    let items = ids
        .iter()
        .skip(offset)
        .take(limit)
        .map(|&id| description(w, id, owners.get(&id).copied()))
        .collect::<Vec<_>>();
    Ok(json!({"items":items,"total":ids.len(),"offset":offset}))
}

pub(in crate::app) fn search(w: &Workspace, query: &str, limit: usize) -> Json {
    let limit = limit.min(100);
    let query = query.trim().to_lowercase();
    if query.is_empty() || limit == 0 {
        return json!([]);
    }
    // Natural-language questions often contain punctuation and stop words.
    // Match the remaining keywords together rather than sending the model
    // unrelated results from a broad OR over common terms.
    let mut terms = query
        .split_whitespace()
        .take(48)
        .map(|s| s.trim_matches(['?', '!', ',', '.', ':', ';', '"', '“', '”']))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if terms.is_empty() {
        return json!([]);
    }
    if terms.len() > 1
        && (query.ends_with('?')
            || matches!(
                terms[0],
                "when" | "what" | "where" | "which" | "who" | "how" | "why"
            ))
    {
        let keywords = terms
            .iter()
            .copied()
            .filter(|t| {
                !matches!(
                    *t,
                    "what"
                        | "when"
                        | "where"
                        | "which"
                        | "who"
                        | "how"
                        | "why"
                        | "does"
                        | "do"
                        | "did"
                        | "was"
                        | "my"
                        | "our"
                        | "the"
                        | "a"
                        | "an"
                        | "is"
                        | "in"
                        | "for"
                        | "on"
                        | "are"
                        | "i"
                        | "we"
                        | "of"
                        | "to"
                )
            })
            .collect::<Vec<_>>();
        if !keywords.is_empty() {
            terms = keywords;
        }
    }
    let compact = terms.concat();
    let len = compact.chars().count();
    let hidden = w.hidden_pages();
    let mut matches = BTreeMap::new();
    let mut consider =
        |id: Id, db: Option<Id>, block: Option<Id>, field: Option<&Property>, text: &str| {
            let lower = text.to_lowercase();
            let all = terms.iter().all(|term| lower.contains(term));
            let title = block.is_none() && field.is_none();
            let rank = if title {
                let Some(rank) = fuzzy::rank(&lower, &query, &compact, len, all) else {
                    return;
                };
                rank
            } else if all {
                Rank::Words
            } else {
                return;
            };
            let key = (rank, !title, id, block, field.map(|p| p.id));
            if matches.len() >= limit
                && matches
                    .last_key_value()
                    .is_some_and(|(last, _)| key > *last)
            {
                return;
            }
            let mut hit = description(w, id, db);
            if let Some(id) = block {
                hit["block_id"] = json!(id);
            }
            if let Some(p) = field {
                hit["property_id"] = json!(p.id);
                hit["property"] = json!(excerpt(&p.name, 120));
            }
            // Lowercasing may change the byte length. Recover a valid start
            // in the original string without slicing through a code point.
            let start = text.floor_char_boundary(
                lower
                    .find(terms[0])
                    .unwrap_or(0)
                    .saturating_sub(72)
                    .min(text.len()),
            );
            hit["excerpt"] = json!(excerpt(&text[start..], 360));
            matches.insert(key, hit);
            if matches.len() > limit {
                matches.pop_last();
            }
        };
    let mut owners = BTreeMap::new();
    for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
        consider(db.id, None, None, None, &db.name);
        let computed = ComputedValues::for_collection(w, db.id, &hidden);
        for (&id, cells) in db.records.iter().filter(|(id, _)| !hidden.contains(*id)) {
            owners.insert(id, db.id);
            for field in db.properties.iter().filter(|p| !p.archived) {
                if let Some(value) = computed.value(cells, id, field.id) {
                    consider(
                        id,
                        Some(db.id),
                        None,
                        Some(field),
                        &display(w, &hidden, field, value),
                    );
                }
            }
        }
    }
    for page in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
        let db = owners.get(&page.id).copied();
        consider(page.id, db, None, None, page.display_title());
        page.visit_blocks(&mut |b| consider(page.id, db, Some(b.id), None, &body(b)));
    }
    Json::Array(matches.into_values().collect())
}

fn fields(w: &Workspace, db: &Collection, page: Id, hidden: &BTreeSet<Id>, max: usize) -> Json {
    let computed = ComputedValues::for_record(w, db.id, page, hidden);
    let cells = &db.records[&page];
    let mut fields = vec![];
    for p in db.properties.iter().filter(|p| !p.archived) {
        let mut field = json!({"property_id":p.id,"name":excerpt(&p.name,256)});
        if let Some(value) = computed.value(cells, page, p.id) {
            field["value"] = json!(excerpt(&display(w, hidden, p, value), max));
            if let Value::Number(number) = value {
                field["number"] = json!(number);
            }
            if let Value::Relation(ids) = value {
                field["page_ids"] = json!(
                    ids.iter()
                        .filter(|id| !hidden.contains(*id))
                        .take(100)
                        .collect::<Vec<_>>()
                );
            }
        } else if let Some(error) = computed.error(page, p.id) {
            field["error"] = json!(excerpt(error, 200));
        } else {
            continue;
        }
        fields.push(field);
    }
    Json::Array(fields)
}

pub(in crate::app) fn read_page(w: &Workspace, id: Id) -> Result<Json> {
    page(w, id, (0, 100))
}

pub(super) fn page(w: &Workspace, id: Id, (offset, limit): (usize, usize)) -> Result<Json> {
    let page = w
        .pages
        .get(&id)
        .filter(|_| !w.is_hidden(id))
        .context("Page not found")?;
    let mut blocks = vec![];
    let mut total = 0;
    let mut remaining = 48 * 1024;
    page.visit_blocks(&mut |b| {
        total += 1;
        if total <= offset || blocks.len() >= limit || remaining == 0 {
            return;
        }
        let text = body(b);
        let text = excerpt(&text, remaining);
        remaining = remaining.saturating_sub(text.len());
        let mut item = json!({"block_id":b.id,"kind":b.kind,"depth":b.depth,"text":text});
        if let BlockKind::PageEmbed { page: Some(source) } = b.kind
            && !b.embedded_blocks.is_empty()
            && !w.is_hidden(source)
        {
            // Preserve the scope of the reference without automatically
            // including content from a second page in this tool response.
            // A quoted UUID and its separator consume 39 bytes of the budget.
            let count = b.embedded_blocks.len().min(remaining / 39);
            item["embedded_blocks"] = json!(&b.embedded_blocks[..count]);
            item["embedded_block_count"] = json!(b.embedded_blocks.len());
            remaining -= count * 39;
        }
        blocks.push(item);
    });
    let mut result = json!({
        "page_id":id,"title":excerpt(page.display_title(),1024),"parent_id":page.parent,"locked":page.locked,
        "blocks":blocks,"total_blocks":total,"offset":offset
    });
    if let Some(db) = w
        .collections
        .values()
        .find(|db| db.records.contains_key(&id))
    {
        result["database_id"] = json!(db.id);
        result["database_name"] = json!(excerpt(&db.name, 256));
        result["fields"] = fields(w, db, id, &w.hidden_pages(), 2048);
    }
    Ok(result)
}

pub(super) fn database(w: &Workspace, id: Id, (offset, limit): (usize, usize)) -> Result<Json> {
    let db = w
        .collections
        .get(&id)
        .filter(|_| !w.is_hidden(id))
        .context("Database not found")?;
    let hidden = w.hidden_pages();
    let visible = db.records.keys().copied().filter(|id| !hidden.contains(id));
    let total = visible.clone().count();
    let mut properties = Vec::new();
    for p in db.properties.iter().filter(|p| !p.archived) {
        let mut prop = json!({
            "property_id": p.id, "name": excerpt(&p.name,256),
            "type": p.kind.label(), "read_only": p.kind.is_read_only() || p.kind==PropertyKind::Files
        });
        if !p.options.is_empty() {
            prop["options"] = json!(
                p.options
                    .iter()
                    .map(|o| excerpt(&o.name, 128))
                    .collect::<Vec<_>>()
            );
        }
        if let Some(target) = p.relation_target.filter(|&id| !w.is_hidden(id)) {
            prop["target_database_id"] = json!(target);
        }
        if let Some(formula) = &p.formula {
            prop["formula"] =
                json!(formula.to_source(|id| db.property(id).map(|f| f.name.clone())));
        }
        if let Some(rollup) = &p.rollup {
            prop["rollup"] = json!(rollup);
        }
        properties.push(prop);
    }
    let views = db
        .views
        .iter()
        .map(|v| {
            json!({
                "view_id":v.id, "name":excerpt(&v.name,256), "layout":v.layout.label(),
                "columns":v.columns, "group_by":v.group_by, "calendar_by":v.calendar_by
            })
        })
        .collect::<Vec<_>>();
    let mut records = vec![];
    let mut bytes = 0;
    for row in visible.skip(offset).take(limit) {
        let record = json!({"page_id":row,"title":excerpt(w.item_name(row),512),"fields":fields(w,db,row,&hidden,512)});
        bytes += serde_json::to_vec(&record)?.len();
        if bytes > 48 * 1024 && !records.is_empty() {
            break;
        }
        records.push(record);
    }
    Ok(
        json!({"database_id":id,"name":excerpt(&db.name,512),"properties":properties,"views":views,"records":records,"offset":offset,"total_records":total}),
    )
}
