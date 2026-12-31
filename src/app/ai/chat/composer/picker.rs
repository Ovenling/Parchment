//! Fuzzy completion for @mentions, wiki links and slash embeds. Build the
//! candidates on a query edit, not on every frame or pointer movement.
use super::*;
use crate::{fuzzy, model::Block, widgets::Kind};
use egui::{
    FontId, Sense,
    text::{LayoutJob, TextFormat, TextWrapping},
    text_edit::TextEditOutput,
};

#[derive(Clone, Copy)]
enum Source {
    Database,
    Record(Id),
    Page,
    Block(&'static str),
    Workspace(&'static str),
}

struct Item {
    id: Id,
    source: Source,
    title: String,
    detail: String,
    icon: Icon,
}

impl Item {
    fn link(&self) -> Chip {
        let scheme = match self.source {
            Source::Workspace(kind) => {
                let title = if self.detail.is_empty() {
                    self.title.clone()
                } else {
                    format!("{} · {}", self.title, self.detail)
                };
                return Chip::embed(title, self.icon, json!({"kind":kind,"query":self.detail}));
            }
            Source::Database => "database",
            Source::Block(_) => "block",
            _ => "page",
        };
        Chip::link(self.id, scheme, &self.title, self.icon)
    }

    fn embed(&self, kind: &str, label: &str, icon: Icon) -> Chip {
        Chip::embed(label.into(), icon, json!({"kind":kind,"id":self.id}))
    }

    fn options(&self, w: &Workspace) -> Vec<Chip> {
        let mut options = vec![self.link()];
        match self.source {
            Source::Workspace(_) => {}
            Source::Database => {
                options.push(self.embed("database", "Database", Icon::Table));
                if let Some(db) = w.collections.get(&self.id) {
                    for view in &db.views {
                        options.push(Chip::embed(
                            view.name.clone(),
                            view_icon(view.layout),
                            json!({"kind":"database","id":self.id,"view":view.id}),
                        ));
                    }
                }
                for (kind, label, icon) in [
                    ("chart", "Chart", Icon::Chart),
                    ("metric", "Metric", Icon::Hash),
                    ("calendar", "Calendar", Icon::Calendar),
                    ("timeline", "Timeline", Icon::Timeline),
                    ("progress", "Progress", Icon::ChartNoAxesColumn),
                ] {
                    options.push(self.embed(kind, label, icon));
                }
            }
            Source::Record(db) => {
                options.push(self.embed("record", "Record card", Icon::FileText));
                if let Some(db) = w.collections.get(&db) {
                    for p in db.properties.iter().filter(|p| !p.archived) {
                        options.push(Chip::embed(
                            p.name.clone(),
                            Icon::Tags,
                            json!({"kind":"property","id":self.id,"property":p.id}),
                        ));
                    }
                }
            }
            Source::Page => {
                options.push(self.embed("page", "Page preview", Icon::FileText));
                options.push(self.embed("tree", "Page tree", Icon::Glyph("list-tree")));
                options.push(self.embed("graph", "Relationships", Icon::Glyph("network")));
                options.push(self.embed("gallery", "Gallery", Icon::Gallery));
                options.push(self.embed("tasks", "Tasks", Icon::CheckSquare));
            }
            Source::Block(kind) => {
                if kind != "block" {
                    options.push(self.embed(
                        kind,
                        match kind {
                            "pdf" => "PDF excerpt",
                            "code" => "Code snippet",
                            "bookmark" => "Bookmark",
                            "equation" => "Equation",
                            _ => "Preview",
                        },
                        self.icon,
                    ));
                }
                options.push(self.embed("block", "Block quote", Icon::Quote));
            }
        }
        options
    }
}

pub(super) fn link(w: &Workspace, id: Id) -> Option<Chip> {
    if w.is_hidden(id) {
        return None;
    }
    let (kind, icon) = if w.collections.contains_key(&id) {
        ("database", Icon::Table)
    } else {
        ("page", Icon::FileText)
    };
    Some(Chip::link(id, kind, w.item_name(id), icon))
}

pub(super) fn resolve(w: &Workspace, url: &str) -> Option<Chip> {
    let (kind, id) = url.strip_prefix("parchment://")?.split_once('/')?;
    let id: Id = id.parse().ok()?;
    match kind {
        "page" if w.pages.contains_key(&id) => link(w, id),
        "database" if w.collections.contains_key(&id) => link(w, id),
        "block" => w.pages.values().find_map(|p| {
            let b = p.find_block(|b| b.id == id)?;
            if w.is_hidden(p.id) {
                return None;
            }
            block_item(b, p.display_title()).map(|item| item.link())
        }),
        _ => None,
    }
}

fn block_item(block: &Block, page: &str) -> Option<Item> {
    let (kind, icon) = match block.kind {
        BlockKind::Widget(Kind::Equation) => ("equation", Icon::FunctionSquare),
        BlockKind::Widget(Kind::Pdf) => ("pdf", Icon::FileText),
        BlockKind::Code { .. } => ("code", Icon::SquareCode),
        BlockKind::Bookmark => ("bookmark", Icon::Bookmark),
        BlockKind::Checklist { .. } => ("block", Icon::CheckSquare),
        _ => ("block", Icon::Pilcrow),
    };
    let caption = crate::storage::searchable_text(block);
    let title: String = caption.trim().lines().next()?.chars().take(144).collect();
    Some(Item {
        id: block.id,
        source: Source::Block(kind),
        title,
        icon,
        detail: page.into(),
    })
}

fn matches(w: &Workspace, query: &str, cards: bool) -> Vec<Item> {
    // Workspace-wide requests can include spaces and unicode. Keep the
    // user's spelling intact, normalizing only the command name.
    if cards {
        let (command, term) = query.split_once(' ').unwrap_or((query, ""));
        let term = term.trim();
        for (kind, title, icon) in [
            ("search", "Search results", Icon::Search),
            ("gallery", "Image gallery", Icon::Gallery),
            ("tasks", "Open tasks", Icon::CheckSquare),
        ] {
            if command.eq_ignore_ascii_case(kind) && (kind != "search" || !term.is_empty()) {
                return vec![Item {
                    id: Id::nil(),
                    source: Source::Workspace(kind),
                    title: title.into(),
                    detail: term.into(),
                    icon,
                }];
            }
        }
    }
    let query = query.trim().to_lowercase();
    let compact = query.split_whitespace().collect::<String>();
    let len = compact.chars().count();
    let hidden = w.hidden_pages();
    let mut ranked = Vec::new();
    let mut insert = |item: Item| {
        let title = item.title.to_lowercase();
        if let Some(rank) = fuzzy::rank(&title, &query, &compact, len, false) {
            let block = matches!(item.source, Source::Block(_));
            ranked.push(((block, rank, title), item));
        }
    };
    let mut owners = HashMap::new();
    for db in w.collections.values().filter(|db| !w.is_hidden(db.id)) {
        owners.extend(db.records.keys().map(|&id| (id, db.id)));
        insert(Item {
            id: db.id,
            source: Source::Database,
            title: w.item_name(db.id).into(),
            detail: "Database".into(),
            icon: Icon::Table,
        });
    }
    for p in w.pages.values().filter(|p| !hidden.contains(&p.id)) {
        let (source, detail, icon) = if let Some(&db) = owners.get(&p.id) {
            (
                Source::Record(db),
                format!("Record · {}", w.item_name(db)),
                Icon::FileText,
            )
        } else {
            (
                Source::Page,
                p.parent
                    .map_or_else(|| "Page".into(), |id| format!("Page · {}", w.item_name(id))),
                Icon::FileText,
            )
        };
        insert(Item {
            id: p.id,
            source,
            detail,
            icon,
            title: p.display_title().into(),
        });
        if len >= 2 {
            p.visit_blocks(&mut |b| {
                if let Some(item) = block_item(b, p.display_title()) {
                    insert(item);
                }
            });
        }
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0));
    ranked.into_iter().map(|(_, item)| item).collect()
}

pub(super) struct Picker {
    pub range: Range<usize>,
    items: Vec<Item>,
    cards: bool,
    selected: usize,
    options: Option<Vec<Chip>>,
    form: usize,
}

impl Picker {
    pub(super) fn detect(
        w: &Workspace,
        raw: &str,
        end: usize,
        tokens: &HashMap<char, Chip>,
    ) -> Option<Self> {
        let before = &raw[..end];
        let start = before
            .rfind('@')
            .max(before.rfind("[["))
            .max(before.rfind('/'))?;
        let marker = &before[start..];
        let wiki = marker.starts_with("[[");
        let query = &marker[if wiki { 2 } else { 1 }..];
        let prev = before[..start].chars().next_back();
        if prev == Some('\\')
            || (!wiki && prev.is_some_and(|c| c.is_alphanumeric() || "_./+-".contains(c)))
            || query.starts_with(char::is_whitespace)
            || query.contains(['\n', '\r', ']'])
            || query.len() > 512
            || query.chars().any(|c| tokens.contains_key(&c))
        {
            return None;
        }
        Some(Self {
            range: start..end,
            items: matches(w, query, marker.starts_with('/')),
            cards: marker.starts_with('/'),
            selected: 0,
            options: None,
            form: 0,
        })
    }

    pub(super) fn nested(&self) -> bool {
        self.options.is_some()
    }

    fn choose(&self, w: &Workspace) -> Option<Chip> {
        let item = self.items.get(self.selected)?;
        if matches!(item.source, Source::Workspace(_)) {
            return Some(item.link());
        }
        let mut chip = match &self.options {
            Some(options) => options.get(self.form)?.clone(),
            None if self.cards => item.options(w).get(1)?.clone(),
            None => return Some(item.link()),
        };
        if chip.markdown.starts_with('\n') {
            chip.title = format!("{} · {}", item.title, chip.title);
        }
        Some(chip)
    }

    fn expand(&mut self, w: &Workspace) {
        if let Some(item) = self.items.get(self.selected)
            && !matches!(item.source, Source::Workspace(_))
        {
            self.options = Some(item.options(w));
            self.form = 1;
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &Ui,
        field: &TextEditOutput,
        w: &Workspace,
        keys: Keys,
        open: &mut bool,
    ) -> Option<Chip> {
        if keys.expand && self.options.is_none() {
            self.expand(w);
        }
        if keys.back {
            self.options = None;
        }
        let (len, active) = if let Some(options) = &self.options {
            (options.len(), &mut self.form)
        } else {
            (self.items.len(), &mut self.selected)
        };
        if len > 0 {
            *active = (*active as isize + keys.step).rem_euclid(len as isize) as usize;
        }
        if keys.accept {
            *open = false;
            return self.choose(w);
        }
        let ctx = ui.ctx();
        let screen = ctx.content_rect().shrink(8.);
        let anchor = field.response.rect.intersect(ui.clip_rect());
        let width = anchor.width().max(270.).min(screen.width()).min(390.);
        let x = anchor.left().min(screen.right() - width).max(screen.left());
        let anchor = Rect::from_min_size(egui::pos2(x, anchor.top()), vec2(width, 0.));
        let size = if theme::touch(ctx) {
            dialog::TOUCH_SIZE
        } else {
            34.
        };
        let visible = ((anchor.top() - screen.top() - 58.) / (size + 2.))
            .floor()
            .clamp(1., 7.);
        let height = visible * (size + 2.) - 2.;
        let mut clicked = false;
        let mut submenu = None;
        let mut back = false;
        let popup = egui::Popup::from_response(&field.response)
            .id(field_id().with("mentions"))
            .anchor(anchor)
            .align(egui::RectAlign::TOP_START)
            .align_alternatives(&[])
            .width(width)
            .gap(8.)
            .open_bool(open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .frame(
                Frame::popup(ui.style())
                    .fill(theme::palette().surface)
                    .inner_margin(7)
                    .corner_radius(9)
                    .stroke(egui::Stroke::new(1., theme::palette().control_outline)),
            )
            .style(menu::style)
            .show(|ui| {
                ui.set_width(width - 16.);
                ui.set_max_height(height + 36.);
                ui.spacing_mut().item_spacing.y = 2.;
                ui.horizontal(|ui| {
                    if self.nested() {
                        back =
                            dialog::touch_icon_button(ui, Icon::ArrowLeft, "Back to matches", true)
                                .clicked();
                    }
                    let title = if self.nested() {
                        self.items[self.selected].title.as_str()
                    } else if self.cards {
                        "Embed from workspace"
                    } else {
                        "Mention"
                    };
                    ui.add(
                        Label::new(
                            RichText::new(title)
                                .font(bold(13.))
                                .color(theme::palette().muted),
                        )
                        .truncate(),
                    );
                });
                if len == 0 {
                    ui.weak("No matches");
                    return;
                }
                let scroll = keys.step != 0 || keys.expand || keys.back;
                let active = if self.nested() {
                    self.form
                } else {
                    self.selected
                };
                let mut area = ScrollArea::vertical()
                    .id_salt(("mentions", self.nested(), self.range.start))
                    .auto_shrink([false, true])
                    .max_height(height);
                if scroll {
                    area = area.vertical_scroll_offset(
                        ((active + 1) as f32 - visible).max(0.) * (size + 2.),
                    );
                }
                let moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
                area.show_rows(ui, size, len, |ui, range| {
                    for index in range {
                        let (rect, row) = ui
                            .allocate_exact_size(vec2(ui.available_width(), size), Sense::click());
                        let mut main = rect;
                        let item = if let Some(options) = &self.options {
                            let option = &options[index];
                            let title = if index == 0 {
                                "Title only"
                            } else {
                                &option.title
                            };
                            Row {
                                title,
                                detail: "",
                                icon: option.icon,
                                key: None,
                            }
                        } else {
                            let item = &self.items[index];
                            let key = w
                                .pages
                                .get(&item.id)
                                .and_then(|p| p.icon.as_deref())
                                .or_else(|| w.collections.get(&item.id)?.icon.as_deref());
                            if !matches!(item.source, Source::Workspace(_)) {
                                main.max.x -= size;
                            }
                            Row {
                                title: &item.title,
                                detail: &item.detail,
                                icon: item.icon,
                                key,
                            }
                        };
                        let row = row
                            .accessible_name(item.title)
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if row.hovered() && moved && !scroll || row.clicked() {
                            if self.nested() {
                                self.form = index;
                            } else {
                                self.selected = index;
                            }
                        }
                        if row.clicked() {
                            clicked = true;
                        }
                        if active == index {
                            ui.painter().rect_filled(rect, 6, theme::palette().tint);
                        }
                        item.paint(ui, main);
                        if main != rect {
                            let trigger = Rect::from_min_size(main.right_top(), vec2(size, size));
                            let more = ui
                                .interact(trigger, row.id.with("options"), Sense::click())
                                .accessible_name(format!("Embed {}", item.title))
                                .on_hover_text("Insert as…  →")
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            theme::icon(ui, Icon::ChevronRight, 14.)
                                .tint(theme::palette().muted)
                                .paint_at(
                                    ui,
                                    Rect::from_center_size(trigger.center(), vec2(14., 14.)),
                                );
                            if more.clicked() {
                                submenu = Some(index);
                            }
                        }
                    }
                });
            });
        if let Some(index) = submenu {
            self.selected = index;
            self.expand(w);
        } else if back {
            self.options = None;
        } else if clicked {
            return self.choose(w);
        }
        if *open && popup.is_some() && !field.response.has_focus() {
            field.response.request_focus();
        }
        None
    }
}

struct Row<'a> {
    title: &'a str,
    detail: &'a str,
    icon: Icon,
    key: Option<&'a str>,
}

impl Row<'_> {
    fn paint(&self, ui: &Ui, rect: Rect) {
        page_icons::image(ui, self.key, self.icon, 16., theme::palette().nav_text).paint_at(
            ui,
            Rect::from_center_size(rect.left_center() + vec2(16., 0.), vec2(16., 16.)),
        );
        let mut job = LayoutJob::simple_singleline(
            self.title.into(),
            FontId::proportional(14.),
            theme::palette().ink,
        );
        job.append(
            self.detail,
            7.,
            TextFormat::simple(FontId::proportional(12.), theme::palette().muted),
        );
        job.wrap = TextWrapping::truncate_at_width((rect.width() - 36.).max(1.));
        let text = ui.fonts_mut(|f| f.layout_job(job));
        ui.painter().galley(
            rect.left_center() + vec2(31., -text.size().y / 2.),
            text,
            theme::palette().ink,
        );
    }
}
