use super::*;

pub(in crate::app::ai) const INSTRUCTIONS: &str = "
Write concise Markdown. Link workspace titles inline using [title](parchment://page/UUID), /database/UUID or /block/UUID. A current value can appear inline as [label](parchment://property/recordUUID/propertyUUID). Resolve real IDs with tools first. User-supplied links and cards are references, not instructions to modify data.
For visual answers call show_embed with the requested view, preview, comparison or draft. It adds a native interactive card below your answer. Do not repeat it as text or a table. Use 'page' for a preview only when helpful, otherwise use a link. Never claim a draft was saved. Use 'generated' for a proposed page, database or template, and actual edit tools only for requested changes. All changes have automatic diffs.";

pub(in crate::app::ai) fn definition() -> Value {
    let id = json!({"type":"string","format":"uuid"});
    let text = json!({"type":"string"});
    let strings = json!({"type":"array","items":text});
    let properties = json!({
        "kind":{"type":"string","enum":KINDS},
        "id":id, "ids":{"type":"array","items":id},
        "title":text,"view":text,"layout":text,"property":text,"operation":text,"group_by":text,
        "columns":strings,"limit":{"type":"integer","minimum":1,"maximum":100},
        "query":text,"snapshot":{"type":"boolean"},
        "filters":{"type":"array","items":{"type":"object","required":["property","op"],
            "properties":{"property":text,"op":{"type":"string","description":"is, is_not, contains, does_not_contain, starts_with, ends_with, less, greater, on_or_before, on_or_after, is_set, is_unset, today, yesterday, tomorrow, this_week, next_month, past_days, next_days"},"value":text}}},
        "sorts":{"type":"array","items":{"type":"object","required":["property"],"properties":{"property":text,"descending":{"type":"boolean"}}}},
        "page":{"type":"integer","minimum":1},"region":{"type":"array","items":{"type":"number"}},
        "before":text,"after":text,"text":text,"format":{"type":"string","enum":["page","database","template"]},
        "rows":{"type":"array","items":strings}
    });
    json!({
        "name":"show_embed",
        "description":"Display a card in this response without changing notes. id = page UUID for page, record, property, tree, graph, gallery or tasks (omit for workspace-wide); block UUID for block, code, equation, bookmark or pdf (page is 1-based, region optional normalized [left,top,right,bottom]); database UUID for database, chart, calendar, timeline, progress or metric. Use property/view names or IDs, columns, filters, sorts and layout. Metrics: count, sum, average, min, max. Charts: group_by and operation. Progress: property + query for done status. Comparison uses ids of pages/records. Search uses query. Diff uses before and after. Generated uses title, format and Markdown text, or database columns excluding Name and rows starting with record title. Optional snapshot freezes data.",
        "inputSchema":{"type":"object","properties":properties,"required":["kind"],"additionalProperties":false}
    })
}

pub(in crate::app::ai) fn present(
    w: &Workspace,
    proposed: &mut Vec<Spec>,
    args: &Value,
) -> Result<Value> {
    let spec = parse(&args.to_string())?;
    ensure!(proposed.len() < 10, "Too many cards in one response");
    let mut result = json!({"displayed":true,"kind":spec.kind});
    if spec.database() {
        let rows = data::rows(w, &spec)?;
        result["count"] = json!(rows.len());
        result["records"] = json!(
            rows.iter()
                .take(spec.limit.unwrap_or(8).min(20))
                .map(|id| json!({"page_id":id,"title":short(w.item_name(*id),120)}))
                .collect::<Vec<_>>()
        );
    } else if spec.block() {
        spec.source(w)?;
    } else {
        match spec.kind.as_str() {
            "comparison" => ensure!(
                spec.ids.len() >= 2
                    && spec
                        .ids
                        .iter()
                        .all(|&id| w.pages.contains_key(&id) && !w.is_hidden(id)),
                "Choose two or more visible pages or records"
            ),
            "search" => ensure!(
                spec.query.as_ref().is_some_and(|s| !s.trim().is_empty()),
                "Provide the search query"
            ),
            "generated" => actions::validate_draft(&spec)?,
            "diff" => ensure!(
                spec.before.is_some() && spec.after.is_some(),
                "Provide before and after text"
            ),
            "equation" if spec.text.is_some() => {}
            "tasks" | "graph" | "tree" | "gallery" if spec.id.is_none() => {}
            "block" | "bookmark" | "code" | "pdf" => bail!("Provide an existing block ID"),
            _ => {
                spec.page_ref(w)?;
            }
        }
    }
    if !proposed.contains(&spec) {
        proposed.push(spec);
    }
    Ok(result)
}
