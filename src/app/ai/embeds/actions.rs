use super::*;
use crate::database::{PropertyKind, Value as Cell, View};
use std::fmt::Write;

// Show the document changes, independently of the arguments the model sent.
// Bound the visual diff only. Revert uses the complete, checked undo delta.
pub(in crate::app::ai) fn diff(before: &Workspace, after: &Workspace) -> (String, String) {
    fn side(w: &Workspace, other: &Workspace) -> String {
        let mut out = String::new();
        for (&id, page) in &w.pages {
            if out.len() > 24_000 {
                break;
            }
            if Some(page) == other.pages.get(&id) {
                continue;
            }
            if page.trashed {
                out.push_str("[Trash] ");
            }
            if let Some(parent) = page.parent {
                let _ = writeln!(out, "In {}", w.item_name(parent));
            }
            out.push_str(&page_history::outline(w, page));
            out.push('\n');
        }
        for (&id, db) in &w.collections {
            let prior = other.collections.get(&id);
            if Some(db) == prior || out.len() > 24_000 {
                continue;
            }
            let _ = writeln!(out, "Database · {}", db.name);
            if prior.is_none_or(|d| d.properties != db.properties) {
                for p in &db.properties {
                    let _ = write!(out, "{} · {}", p.name, p.kind.label());
                    for opt in &p.options {
                        let _ = write!(out, " · {}", opt.name);
                    }
                    if let Some(f) = &p.formula {
                        let _ = write!(
                            out,
                            " = {}",
                            f.to_source(|k| db.property(k).map(|p| p.name.clone()))
                        );
                    }
                    if p.archived {
                        out.push_str(" · archived");
                    }
                    if let Some(target) = p.relation_target {
                        let _ = write!(out, " → {}", w.item_name(target));
                    }
                    if let Some(rollup) = &p.rollup {
                        let _ = write!(out, " · {rollup:?}");
                    }
                    out.push('\n');
                }
            }
            if prior.is_none_or(|d| d.views != db.views) {
                for v in &db.views {
                    let names = v
                        .columns
                        .iter()
                        .filter_map(|&i| db.property(i))
                        .map(|p| p.name.as_str())
                        .collect::<Vec<_>>();
                    let _ = writeln!(
                        out,
                        "{} · {} · {}",
                        v.name,
                        v.layout.label(),
                        names.join(", ")
                    );
                    for key in [v.group_by, v.calendar_by].into_iter().flatten() {
                        if let Some(p) = db.property(key) {
                            let _ = writeln!(out, "By {}", p.name);
                        }
                    }
                }
            }
            for (&page, cells) in &db.records {
                if out.len() > 24_000 {
                    break;
                }
                let old = prior.and_then(|d| d.records.get(&page));
                if old == Some(cells) {
                    continue;
                }
                let _ = writeln!(out, "  {}", w.item_name(page));
                for (&key, value) in cells {
                    if let Some(p) = db.property(key)
                        && old.and_then(|row| row.get(&key)) != Some(value)
                    {
                        let _ = writeln!(
                            out,
                            "  {} · {}",
                            p.name,
                            crate::database_ui::display_value(p, value, &w.pages)
                        );
                    }
                }
            }
        }
        if out.len() > 24_000 {
            out.truncate(out.floor_char_boundary(24_000));
            out.push_str("\n…");
        }
        out
    }
    (side(before, after), side(after, before))
}

pub(super) fn validate_draft(s: &Spec) -> Result<()> {
    match s.format.as_deref().unwrap_or("page") {
        "database" => {
            ensure!(
                s.columns.iter().all(|name| !name.trim().is_empty())
                    && s.columns.iter().collect::<HashSet<_>>().len() == s.columns.len(),
                "Each property needs a unique name"
            );
            ensure!(
                s.rows
                    .iter()
                    .all(|row| !row.is_empty() && row.len() <= s.columns.len() + 1),
                "Start each row with its record title, followed by its property values"
            );
        }
        "page" | "template" => ensure!(
            s.text.as_ref().is_some_and(|v| !v.trim().is_empty()),
            "This draft is empty"
        ),
        _ => bail!("Unknown draft format"),
    }
    Ok(())
}

pub(super) fn draft(
    ui: &mut Ui,
    w: &Workspace,
    s: &Spec,
    body: Option<&markdown::Document>,
    actions: &mut Vec<Action>,
    expanded: bool,
) -> Result<()> {
    validate_draft(s)?;
    let format = s.format.as_deref().unwrap_or("page");
    ScrollArea::new([format == "database", true])
        .id_salt("draft-preview")
        .max_height(if expanded { 540. } else { 215. })
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if format == "database" {
                egui::Grid::new(ui.scope_id().with("proposed-records"))
                    .striped(true)
                    .show(ui, |ui| {
                        ui.strong("Name");
                        for name in &s.columns {
                            ui.strong(name);
                        }
                        ui.end_row();
                        for row in &s.rows {
                            for field in row {
                                ui.label(field);
                            }
                            ui.end_row();
                        }
                    });
            } else if let Some(body) = body {
                markdown::show(ui, body, w, actions, &mut |ui, spec, _| {
                    // Don't turn examples inside a proposed document into nested actions.
                    ui.add(Label::new(RichText::new(spec.fence()).monospace()).wrap());
                });
            }
        });
    ui.horizontal_wrapped(|ui| {
        let title = match format {
            "template" => "Save template",
            "database" => "Create database",
            _ => "Create page",
        };
        if dialog::primary(ui, title).clicked() {
            actions.push(Action::Generate(Box::new(s.clone())));
        }
        if format == "page" && ui.button("Insert into page").clicked() {
            actions.push(Action::Insert(Box::new(s.clone())));
        }
    });
    Ok(())
}

fn insert_blocks(w: &mut Workspace, page: Id, blocks: Vec<Block>) -> Result<()> {
    ensure!(!w.is_hidden(page), "Page unavailable");
    let p = w
        .pages
        .get_mut(&page)
        .filter(|p| !p.locked)
        .context("Choose an unlocked page first")?;
    if p.mind_map.is_none()
        && p.blocks
            .last()
            .is_some_and(|b| b.kind == BlockKind::Paragraph && b.text.is_empty())
    {
        p.blocks.pop();
    }
    p.blocks.extend(blocks);
    Ok(())
}

fn create(w: &mut Workspace, s: &Spec, insert: Option<Id>) -> Result<Option<Id>> {
    validate_draft(s)?;
    let title = s
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Untitled");
    if s.format.as_deref() == Some("database") {
        let mut db = Collection::new(title);
        // The draft defines the complete schema. Default Status and Board
        // would introduce a second column if the draft also defines Status.
        db.properties.clear();
        db.views.clear();
        let fields = s
            .columns
            .iter()
            .map(|name| db.add_property(name, PropertyKind::Text))
            .collect::<Vec<_>>();
        db.add_view("Table", crate::database::Layout::Table);
        for row in &s.rows {
            let id = db.add_record(&mut w.pages, &row[0]);
            let cells = db.records.get_mut(&id).unwrap();
            for (&key, val) in fields.iter().zip(&row[1..]) {
                if !val.is_empty() {
                    cells.insert(key, Cell::Text(val.clone()));
                }
            }
        }
        let id = db.id;
        w.collections.insert(id, db);
        return Ok(Some(id));
    }
    let page = crate::markdown_io::import(s.text.as_deref().unwrap_or_default(), title)?;
    if let Some(target) = insert {
        insert_blocks(w, target, page.blocks)?;
        return Ok(None);
    }
    let id = page.id;
    w.pages.insert(id, page);
    if s.format.as_deref() == Some("template") {
        w.save_template(id, title, false)?;
        w.pages.remove(&id);
        return Ok(None);
    }
    Ok(Some(id))
}

fn persist_view(w: &mut Workspace, id: Id, mut view: View, insert: Option<Id>) -> Result<Id> {
    ensure!(!w.is_hidden(id), "Database unavailable");
    let db = w.collections.get_mut(&id).context("Database removed")?;
    view.id = Id::new_v4();
    let key = view.id;
    let name = if view.name.trim().is_empty() {
        "From chat".into()
    } else {
        view.name.clone()
    };
    let mut n = 1;
    view.name.clone_from(&name);
    while db.views.iter().any(|v| v.name == view.name) {
        n += 1;
        view.name = format!("{name} {n}");
    }
    db.views.push(view);
    if let Some(page) = insert {
        insert_blocks(
            w,
            page,
            vec![Block::of(BlockKind::DatabaseView { view: key })],
        )?;
    }
    Ok(key)
}

impl Notebook {
    fn current_note(&self) -> Result<Id> {
        match self.route() {
            Route::Page(id) | Route::Record { page: id, .. } => Ok(id),
            _ => bail!("Open the destination page first"),
        }
    }

    fn visit(&mut self, ctx: &egui::Context, id: Id, dst: Option<menu::PageOpen>) -> Result<()> {
        if self.workspace.collections.contains_key(&id) || self.workspace.pages.contains_key(&id) {
            ensure!(!self.workspace.is_hidden(id), "The item is in Trash");
            let route = if self.workspace.collections.contains_key(&id) {
                Route::Collection(id)
            } else {
                Route::Page(id)
            };
            self.open_destination(route, dst);
        } else {
            ensure!(
                self.workspace.block_owner(id).is_some(),
                "Source no longer available"
            );
            self.follow_block(id, dst);
        }
        self.ai.expanded = None;
        if theme::phone(ctx) {
            self.ai.open = false;
        }
        Ok(())
    }

    pub(in crate::app::ai) fn chat_action(
        &mut self,
        ctx: &egui::Context,
        action: Action,
    ) -> Result<()> {
        match action {
            Action::Open(id) | Action::Block(id) => self.visit(ctx, id, None)?,
            Action::Pdf(id, n) => {
                self.visit(ctx, id, None)?;
                self.pdf_index.reveal(ctx, id, n, "");
            }
            Action::Shortcut(id, dest) => self.visit(ctx, id, Some(dest))?,
            Action::External(url) => {
                let url = crate::bookmarks::bookmark_url(&url)
                    .context("Open a public HTTP or HTTPS link")?;
                ctx.open_url(egui::OpenUrl::new_tab(url.to_string()));
            }
            Action::Expand(spec) => {
                self.ai.expanded = Some(Card::new(*spec, self.snapshot().workspace));
            }
            Action::Popout(card) => self.ai.expanded = Some(*card),
            Action::Search(text) => {
                self.ai.expanded = None;
                self.start_search(ctx);
                if let Some(search) = self.search.as_mut() {
                    search.set_query(ctx, text);
                }
            }
            Action::Task(block, checked) => {
                let page = self
                    .workspace
                    .block_owner(block)
                    .context("Task no longer available")?;
                let mut next = self.workspace.clone();
                let b = next
                    .pages
                    .get_mut(&page)
                    .filter(|p| !p.locked)
                    .and_then(|p| p.containing(block))
                    .and_then(|p| p.blocks.iter_mut().find(|b| b.id == block))
                    .context("Unlock this task first")?;
                ensure!(
                    matches!(b.kind, BlockKind::Checklist { .. }),
                    "Task changed"
                );
                b.kind = BlockKind::Checklist { checked };
                self.commit_user_result(next)?;
            }
            Action::SaveView(id, v) => {
                let mut next = self.workspace.clone();
                let key = persist_view(&mut next, id, *v, None)?;
                self.commit_user_result(next)?;
                self.visit(ctx, id, None)?;
                self.tabs.current_mut().databases.select_view(id, key);
            }
            Action::Insert(s) => {
                let target = self.current_note()?;
                let mut next = self.workspace.clone();
                if s.database() {
                    let v = data::view(&next, &s)?;
                    persist_view(&mut next, s.target()?, v, Some(target))?;
                } else {
                    create(&mut next, &s, Some(target))?;
                }
                self.commit_user_result(next)?;
                self.ai.expanded = None;
                self.status = Some(Notice::success(
                    "Inserted into page",
                    self.workspace.item_name(target),
                ));
            }
            Action::Generate(s) => {
                let mut next = self.workspace.clone();
                let target = create(&mut next, &s, None)?;
                self.commit_user_result(next)?;
                self.ai.expanded = None;
                if let Some(id) = target {
                    self.visit(ctx, id, None)?;
                } else {
                    self.status = Some(Notice::success("Template saved", "Available in Templates"));
                }
            }
        }
        ctx.request_repaint();
        Ok(())
    }
}
