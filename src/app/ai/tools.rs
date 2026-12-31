//! Shared, local-only workspace operations for chat and MCP. Never expose
//! a storage path, launch an action, or deserialize an untrusted workspace.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

use crate::{
    database::{Collection, Layout, Property, PropertyKind, Value, computed::ComputedValues},
    model::{Block, BlockKind, Id, Page, RichText, Workspace},
};

mod database;
mod page;
mod read;
#[cfg(test)]
mod tests;

pub(in crate::app) use read::{read_page, search};

pub(super) fn tool(name: &str, description: &str, required: &[&str], properties: Json) -> Json {
    json!({
        "name":name, "description":description,
        "inputSchema":{"type":"object", "properties":properties,
            "required":required, "additionalProperties":false}
    })
}

pub(in crate::app) fn definitions() -> Vec<Json> {
    let id = json!({"type":"string","format":"uuid"});
    let destination = json!({"type":["string","null"],"format":"uuid"});
    let text = json!({"type":"string"});
    let offset = json!({"type":"integer","minimum":0});
    let limit = json!({"type":"integer","minimum":1,"maximum":100});
    let fields = json!({"type":"object","description":"Map property names or UUIDs to values. Use strings for text, URL, date (YYYY-MM-DD) and select labels, numbers or booleans for those types, arrays of labels for multi-select, arrays of page UUIDs for relations, null to clear."});
    vec![
        tool(
            "search",
            "Find visible pages, blocks, record values and databases. Use short keywords. Returns IDs and excerpts.",
            &["query"],
            json!({"query":text,"limit":limit}),
        ),
        tool(
            "list_items",
            "List pages and databases or discover items in Trash. Use zero-based offset for pagination.",
            &[],
            json!({
                "kind":{"type":"string","enum":["all","page","database","record","trash"]},
                "offset":offset,"limit":limit
            }),
        ),
        tool(
            "read_page",
            "Read a page or record, including fields and nested blocks. Offset and limit count blocks. Omit both for the first 100.",
            &["page_id"],
            json!({"page_id":id,"offset":offset,"limit":limit}),
        ),
        tool(
            "create_page",
            "Create a page, optionally under a parent. Each line of text becomes a paragraph.",
            &["title"],
            json!({"title":text,"text":text,"parent_id":id}),
        ),
        tool(
            "copy_page",
            "Copy a page with its visible subpages, owned databases and records. Returns the new page_id. Omit parent_id to copy alongside the original, set it to a page ID to copy under that page, or null for the workspace root. Optionally name the copy with title. For a record, omit parent_id to duplicate it in its database.",
            &["page_id"],
            json!({"page_id":id,"parent_id":destination,"title":text}),
        ),
        tool(
            "move_page",
            "Move a page and its subtree without changing its ID. Set parent_id to the destination page ID or null for the workspace root. Database records cannot be moved.",
            &["page_id", "parent_id"],
            json!({"page_id":id,"parent_id":destination}),
        ),
        tool(
            "edit_page",
            "Rename a page (title), move it (parent_id or null for root), append a block or insert before/after block_id. Update changes the specified block’s text or checked state. With find, replace one unique substring with text. delete_block deletes exactly that block.",
            &["page_id", "action"],
            json!({
                "page_id":id,"action":{"type":"string","enum":["rename","move","append","insert_before","insert_after","update","delete_block"]},
                "title":text,"parent_id":destination,"block_id":id,
                "kind":{"type":"string","enum":["paragraph","heading1","heading2","heading3","bullet","numbered","checklist","quote","code","toggle","divider"]},
                "text":text,"checked":{"type":"boolean"},"find":text
            }),
        ),
        tool(
            "trash_page",
            "Move a page or database record to Trash, preserving its contents.",
            &["page_id"],
            json!({"page_id":id}),
        ),
        tool(
            "restore_page",
            "Restore a trashed page or record, including any required ancestors.",
            &["page_id"],
            json!({"page_id":id}),
        ),
        tool(
            "read_database",
            "Read visible property definitions, views and record values. Offset and limit count records. For record body text use read_page.",
            &["database_id"],
            json!({"database_id":id,"offset":offset,"limit":limit}),
        ),
        tool(
            "create_database",
            "Create an empty database with Status, Table and Board. Use edit_database to customize the structure.",
            &["name"],
            json!({"name":text,"parent_id":id}),
        ),
        tool(
            "edit_database",
            "Rename a database or add, edit or delete a property or view. Use name to set its name. Specify the existing property_id or view_id to edit/delete. New properties require type. options adds select labels. Relations require target_database_id. Formula references use [Name]. View columns are ordered property UUIDs.",
            &["database_id", "action"],
            json!({
                "database_id":id,"action":{"type":"string","enum":["rename","add_property","edit_property","delete_property","add_view","edit_view","delete_view"]},
                "name":text,"property_id":id,"type":{"type":"string","enum":PropertyKind::ALL.map(PropertyKind::label)},
                "options":{"type":"array","items":text},"target_database_id":id,"formula":text,
                "rollup":{"type":"object","properties":{"relation":id,"target":id,"operation":{"type":"string","enum":["CountLinked","CountFilled","Sum","Average","Min","Max"]}},"required":["relation","operation"],"additionalProperties":false},
                "view_id":id,"layout":{"type":"string","enum":Layout::ALL.map(Layout::label)},
                "columns":{"type":"array","items":id},"group_by":id,"calendar_by":id
            }),
        ),
        tool(
            "create_record",
            "Create a record page with optional fields.",
            &["database_id", "title"],
            json!({"database_id":id,"title":text,"fields":fields}),
        ),
        tool(
            "edit_record",
            "Update only the supplied title and fields on a record page.",
            &["database_id", "page_id"],
            json!({"database_id":id,"page_id":id,"title":text,"fields":fields}),
        ),
    ]
}

pub(super) fn str_arg<'a>(args: &'a Json, name: &str) -> Result<&'a str> {
    args[name]
        .as_str()
        .with_context(|| format!("Expected a string for {name}"))
}

fn name_arg(args: &Json, name: &str) -> Result<String> {
    let value = str_arg(args, name)?.trim();
    ensure!(
        !value.is_empty() && value.len() <= 1024,
        "Provide a nonempty {name} up to 1024 bytes"
    );
    Ok(value.into())
}

pub(super) fn key(args: &Json, name: &str) -> Result<Id> {
    str_arg(args, name)?
        .parse()
        .with_context(|| format!("Invalid UUID for {name}"))
}

pub(super) fn only(args: &Json, allowed: &[&str]) -> Result<()> {
    for name in args.as_object().context("Expected an object")?.keys() {
        ensure!(
            allowed.contains(&name.as_str()),
            "Unexpected parameter: {name}"
        );
    }
    Ok(())
}

fn writable(w: &Workspace, page: Id) -> Result<()> {
    let target = w
        .pages
        .get(&page)
        .filter(|_| !w.is_hidden(page))
        .context("Page not found")?;
    ensure!(!target.locked, "Page is locked");
    ensure!(
        w.library.ai_prompt != Some(page),
        "Edit the system prompt manually"
    );
    Ok(())
}

fn parent(w: &Workspace, args: &Json) -> Result<Option<Id>> {
    if args["parent_id"].is_null() {
        return Ok(None);
    }
    let parent = key(args, "parent_id")?;
    writable(w, parent)?;
    Ok(Some(parent))
}

pub(super) fn number(args: &Json, name: &str, fallback: usize) -> Result<usize> {
    match args.get(name) {
        None => Ok(fallback),
        Some(n) => n
            .as_u64()
            .and_then(|v| v.try_into().ok())
            .with_context(|| format!("Invalid {name}")),
    }
}

pub(super) fn page_range(args: &Json, default: usize) -> Result<(usize, usize)> {
    let limit = number(args, "limit", default)?;
    ensure!(
        (1..=100).contains(&limit),
        "Limit must be between 1 and 100"
    );
    Ok((number(args, "offset", 0)?, limit))
}

/// The caller owns the transaction. Mutations apply to its isolated draft,
/// which is discarded on error and validated before becoming visible.
pub(in crate::app) fn execute(w: &mut Workspace, name: &str, args: &Json) -> Result<Json> {
    ensure!(
        serde_json::to_vec(args)?.len() <= 128 * 1024,
        "Tool input exceeds 128 KiB"
    );
    let schema = definitions()
        .into_iter()
        .find(|d| d["name"] == name)
        .context("Unknown workspace tool")?;
    let params = &schema["inputSchema"];
    for k in params["required"].as_array().unwrap() {
        ensure!(args.get(k.as_str().unwrap()).is_some(), "Missing {k}");
    }
    for k in args.as_object().context("Expected an object")?.keys() {
        ensure!(
            params["properties"].get(k).is_some(),
            "Unexpected parameter: {k}"
        );
    }
    match name {
        "search" => {
            let q = str_arg(args, "query")?;
            ensure!(
                !q.trim().is_empty() && q.len() <= 1024,
                "Use 1–1024 bytes of search keywords"
            );
            Ok(search(w, q, page_range(args, 20)?.1))
        }
        "list_items" => read::list(w, args),
        "read_page" => read::page(w, key(args, "page_id")?, page_range(args, 100)?),
        "create_page" => page::create(w, args),
        "copy_page" => page::copy(w, args),
        "move_page" => page::move_page(w, args),
        "edit_page" => page::edit(w, args),
        "trash_page" | "restore_page" => {
            page::trash(w, key(args, "page_id")?, name == "restore_page")
        }
        "read_database" => read::database(w, key(args, "database_id")?, page_range(args, 20)?),
        "create_database" => database::create(w, args),
        "edit_database" => database::edit(w, args),
        "create_record" | "edit_record" => database::record(w, args, name == "create_record"),
        _ => bail!("Unknown workspace tool"),
    }
}
