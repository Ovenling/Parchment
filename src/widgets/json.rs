//! A read-only tree over the original, editable JSON. Source spans let the
//! clipboard preserve object order, whitespace and arbitrary-precision numbers.
use super::Kind;
use crate::{
    editor::{self, TextColorUi as _},
    menu,
    model::TextColor,
    syntax,
    theme::{self, Icon},
};
use eframe::egui::{self, FontId, RichText, Ui, cache::FramePublisher, text::LayoutJob, vec2};
use parchment_core::widgets::json::State;
use serde::de::IgnoredAny;
use std::{collections::HashSet, ops::Range, sync::Arc};

struct Row {
    parent: Option<usize>,
    key: Option<Range<usize>>,
    index: usize,
    depth: usize,
    value: Range<usize>,
    children: usize,
    after: usize,
}

// Validate the entire document with serde first, then index the source in
// preorder. Both passes are iterative, even for deeply nested documents.
fn index(source: &str) -> Result<Vec<Row>, String> {
    serde_json::from_str::<IgnoredAny>(source).map_err(|e| e.to_string())?;
    let mut rows = Vec::<Row>::new();
    let mut parent: Option<usize> = None;
    let mut key = None;
    let mut at = 0;
    while let Some(&byte) = source.as_bytes().get(at) {
        match byte {
            b',' | b':' | b' ' | b'\n' | b'\r' | b'\t' => {
                at += 1;
                continue;
            }
            b']' | b'}' => {
                let i = parent.expect("validated JSON closing delimiter");
                at += 1;
                rows[i].value.end = at;
                rows[i].after = rows.len();
                parent = rows[i].parent;
                continue;
            }
            _ => {}
        }
        let container = matches!(byte, b'[' | b'{');
        let start = at;
        if container {
            at += 1;
        } else {
            let mut token =
                serde_json::Deserializer::from_str(&source[at..]).into_iter::<IgnoredAny>();
            token
                .next()
                .expect("validated JSON token")
                .map_err(|e| e.to_string())?;
            at += token.byte_offset();
            if byte == b'"' && source[at..].trim_start().starts_with(':') {
                key = Some(start..at);
                continue;
            }
        }
        let (depth, index) = parent.map_or((0, 0), |p| {
            let ancestor = &mut rows[p];
            ancestor.children += 1;
            (ancestor.depth + 1, ancestor.children - 1)
        });
        let i = rows.len();
        rows.push(Row {
            parent,
            key: key.take(),
            index,
            depth,
            value: start..at,
            children: 0,
            after: i + 1,
        });
        if container {
            parent = Some(i);
        }
    }
    Ok(rows)
}

fn path(source: &str, rows: &[Row], mut i: usize) -> String {
    let mut ancestors = Vec::new();
    while let Some(parent) = rows[i].parent {
        ancestors.push(i);
        i = parent;
    }
    let mut path = "$".to_owned();
    for i in ancestors.into_iter().rev() {
        path.push('[');
        if let Some(key) = &rows[i].key {
            path.push_str(&source[key.clone()]);
        } else {
            path.push_str(&rows[i].index.to_string());
        }
        path.push(']');
    }
    path
}

fn matches_text(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
        || text.contains('\\')
            && serde_json::from_str::<String>(text).is_ok_and(|s| s.to_lowercase().contains(query))
}

fn visible(source: &str, rows: &[Row], query: &str, open: &HashSet<usize>) -> Vec<usize> {
    let mut shown = Vec::new();
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        let mut i = 0;
        while i < rows.len() {
            shown.push(i);
            i = if open.contains(&i) {
                i + 1
            } else {
                rows[i].after
            };
        }
    } else {
        // Include the path to every match, keeping manual folds intact
        // for when the user clears the filter.
        let mut include = vec![false; rows.len()];
        for (i, row) in rows.iter().enumerate().rev() {
            if include[i]
                || row
                    .key
                    .as_ref()
                    .is_some_and(|key| matches_text(&source[key.clone()], &query))
                || row.children == 0 && matches_text(&source[row.value.clone()], &query)
            {
                shown.push(i);
                if let Some(p) = row.parent {
                    include[p] = true;
                }
            }
        }
        shown.reverse();
    }
    shown
}

fn cached<T: Send + Sync + 'static>(ui: &Ui, key: u64, build: impl FnOnce() -> T) -> Arc<T> {
    type Cache<T> = FramePublisher<u64, Arc<T>>;
    let value = ui
        .memory_mut(|m| m.caches.cache::<Cache<T>>().get(&key).cloned())
        .unwrap_or_else(|| Arc::new(build()));
    ui.memory_mut(|m| m.caches.cache::<Cache<T>>().set(key, value.clone()));
    value
}

fn editor_field(ui: &mut Ui, source: &mut String, locked: bool, focus: bool) -> bool {
    let id = super::primary_input(ui);
    egui::Frame::new()
        .fill(theme::palette().sidebar)
        .corner_radius(7)
        .inner_margin(10)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("json-source")
                .max_height(330.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let font = FontId::monospace(14.);
                    let numbered = ui.available_width() >= 240.;
                    let gutter = if numbered { 40. } else { 0. };
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.;
                        ui.add_space(gutter);
                        let field = egui::TextEdit::multiline(source)
                            .id(id)
                            .font(font.clone())
                            .hint_text(RichText::new("Paste or type JSON…").font(font.clone()))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .interactive(!locked)
                            .frame(egui::Frame::NONE)
                            .layouter(&mut |ui, text, width| {
                                let source = text.as_str();
                                let job = cached(
                                    ui,
                                    egui::util::hash(("json-code", source, theme::palette().ink)),
                                    || {
                                        syntax::highlight(
                                            syntax::Language::Json,
                                            source,
                                            font.clone(),
                                        )
                                    },
                                );
                                let mut job = (*job).clone();
                                job.wrap.max_width = width;
                                ui.fonts_mut(|f| f.layout_job(job))
                            })
                            .show(ui);
                        if numbered {
                            let x = field.galley_pos.x - 10.;
                            ui.painter().vline(
                                x,
                                field.response.rect.y_range(),
                                egui::Stroke::new(1., theme::palette().line),
                            );
                            let mut line = 1;
                            let mut first = true;
                            for row in &field.galley.rows {
                                let y = field.galley_pos.y + row.rect().center().y;
                                if first && ui.clip_rect().y_range().contains(y) {
                                    ui.painter().text(
                                        egui::pos2(x - 8., y),
                                        egui::Align2::RIGHT_CENTER,
                                        line.to_string(),
                                        FontId::monospace(12.),
                                        theme::palette().control_outline,
                                    );
                                }
                                first = row.ends_with_newline;
                                line += usize::from(first);
                            }
                        }
                        let response = field.response.response.accessible_name("JSON source");
                        if focus {
                            response.request_focus();
                        }
                        editor::block_field(&response);
                        response.changed()
                    })
                    .inner
                })
                .inner
        })
        .inner
}

fn node_detail(source: &str, row: &Row) -> String {
    let n = row.children;
    let unit = match source.as_bytes()[row.value.start] {
        b'{' => "key",
        b'[' => "item",
        b'"' => return "String".to_owned(),
        b'n' => return "Null".to_owned(),
        b't' | b'f' => return "Boolean".to_owned(),
        _ => return "Number".to_owned(),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

fn label(source: &str, row: &Row) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut append = |s: &str, color| {
        // A long base64 string should not need a full galley for a single row.
        let style = egui::TextFormat::simple(FontId::monospace(13.5), color);
        job.append(&s[..s.floor_char_boundary(1024)], 0., style);
    };
    if let Some(key) = &row.key {
        append(&source[key.clone()], theme::palette().accent);
        append(": ", theme::palette().muted);
    } else if row.parent.is_some() {
        append(&format!("[{}]  ", row.index), theme::palette().muted);
    }
    let raw = &source[row.value.clone()];
    match raw.as_bytes()[0] {
        b'{' | b'[' => append(&node_detail(source, row), theme::palette().muted),
        b'"' => append(raw, TextColor::Green.foreground()),
        b'n' => append(raw, theme::palette().muted),
        b't' | b'f' => append(raw, TextColor::Purple.foreground()),
        _ => append(raw, TextColor::Orange.foreground()),
    }
    job
}

#[derive(Default, Clone)]
struct View {
    editing: bool,
    searching: bool,
    query: String,
    revision: Option<u64>,
    open: HashSet<usize>,
    visible: Option<Arc<Vec<usize>>>,
}

fn tree_row(ui: &mut Ui, source: &str, rows: &[Row], i: usize, view: &mut View) {
    let row = &rows[i];
    let filtering = !view.query.trim().is_empty();
    let expanded = filtering || view.open.contains(&i);
    let can_fold = row.children > 0 && !filtering;
    let text = egui::WidgetText::from(label(source, row));
    // Keep the text width stable when the two hover actions appear. Very
    // narrow columns still expose both actions through the context menu.
    let bounds = ui.available_rect_before_wrap();
    let compact = bounds.width() < 152.;
    let show_tools = !compact && (theme::touch(ui.ctx()) || ui.rect_contains_pointer(bounds));
    let indent = (row.depth.saturating_sub(1) as f32 * 18.).min(ui.available_width() * 0.32);
    for level in 0..(indent / 18.) as usize {
        let x = bounds.left() + level as f32 * 18. + 11.;
        ui.painter().vline(
            x,
            bounds.top() - 1. ..=bounds.bottom() + 1.,
            egui::Stroke::new(1., theme::palette().surface),
        );
    }
    ui.add_space(indent);
    let width = (ui.available_width() - if compact { 0. } else { 62. }).max(1.);
    let marker = egui::Atom::paint(vec2(14., 14.), move |ui, args| {
        if can_fold {
            let icon = if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            theme::icon(ui, icon, 14.)
                .tint(theme::palette().muted)
                .paint_at(ui, args.rect);
        }
    });
    let button = egui::Button::new((marker, text, egui::Atom::grow())).gap(5.);
    let response = ui.add_sized([width, 28.], button.frame_when_inactive(false).truncate());
    let ctx = ui.ctx().clone();
    let copy_value = || ctx.copy_text(source[row.value.clone()].to_owned());
    let copy_path = || ctx.copy_text(path(source, rows, i));
    if response.clicked() {
        if can_fold {
            if !view.open.remove(&i) {
                view.open.insert(i);
            }
            view.visible = None;
        } else {
            copy_value();
        }
    }
    menu::context(&response).show(|ui| {
        if menu::action(ui, Icon::Copy, "Copy value").clicked() {
            copy_value();
            ui.close();
        }
        if menu::action(ui, Icon::Glyph("route"), "Copy path").clicked() {
            copy_path();
            ui.close();
        }
    });
    response.on_hover_ui(|ui| {
        let p = path(source, rows, i);
        ui.monospace(&p[..p.floor_char_boundary(1024)]);
        if row.children == 0 {
            let value = &source[row.value.clone()];
            ui.label(&value[..value.floor_char_boundary(1024)]);
        }
    });
    if show_tools {
        if super::tool(ui, Icon::Glyph("route"), "Copy path", false, true).clicked() {
            copy_path();
        }
        if super::tool(ui, Icon::Copy, "Copy value", false, true).clicked() {
            copy_value();
        }
    }
}

impl View {
    fn close_search(&mut self, ui: &Ui, id: egui::Id) {
        self.searching = false;
        self.query.clear();
        self.visible = None;
        ui.memory_mut(|m| m.surrender_focus(id));
    }
}

fn tree(
    ui: &mut Ui,
    source: &str,
    rows: &[Row],
    view: &mut View,
    search_id: egui::Id,
    focus: bool,
) {
    let mut changed = false;
    if view.searching {
        let dismiss = ui.memory(|m| m.has_focus(search_id))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if dismiss {
            view.close_search(ui, search_id);
            changed = true;
        } else {
            let query = ui
                .add(theme::search_field(&mut view.query, "Search keys and values").id(search_id))
                .accessible_name("Search keys and values");
            // Focus after mounting the field so the click on the toolbar
            // doesn't immediately surrender it again.
            if focus {
                query.request_focus();
            }
            editor::block_field(&query);
            changed |= query.changed();
            if query.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                view.close_search(ui, search_id);
                changed = true;
            }
        }
    }
    if changed {
        view.visible = None;
    }
    let shown = view
        .visible
        .get_or_insert_with(|| Arc::new(visible(source, rows, &view.query, &view.open)))
        .clone();
    // Root metadata lives in the header. A scalar document still needs
    // its one row, as do empty objects and arrays.
    let shown = if rows[0].children > 0 && shown.first() == Some(&0) {
        &shown[1..]
    } else {
        shown.as_slice()
    };
    if shown.is_empty() {
        ui.label(
            RichText::new("No matching keys or values")
                .color(theme::palette().muted)
                .size(13.),
        );
    } else {
        egui::Frame::new()
            .fill(theme::palette().sidebar)
            .inner_margin(5)
            .corner_radius(7)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(2., 1.);
                ui.spacing_mut().interact_size.y = 28.;
                let mut list = egui::ScrollArea::vertical()
                    .id_salt("json-tree")
                    .max_height(345.)
                    .auto_shrink([false, true]);
                if changed {
                    list = list.vertical_scroll_offset(0.);
                }
                list.show_rows(ui, 28., shown.len(), |ui, range| {
                    for &i in &shown[range] {
                        ui.push_id(i, |ui| {
                            ui.horizontal(|ui| tree_row(ui, source, rows, i, view))
                        });
                    }
                });
            });
    }
}

pub(super) trait JsonUi {
    fn show(&mut self, ui: &mut Ui, locked: bool);
}

impl JsonUi for State {
    fn show(&mut self, ui: &mut Ui, locked: bool) {
        let id = ui.make_persistent_id("json-inspector");
        let mut view = ui
            .data_mut(|d| d.remove_temp::<View>(id))
            .unwrap_or_default();
        let revision = egui::util::hash(&self.source);
        let mut document = cached(ui, revision, || index(&self.source));
        if view.revision != Some(revision) {
            view.revision = Some(revision);
            view.open = HashSet::from([0]);
            view.visible = None;
            view.query.clear();
        }
        let valid = document.is_ok();
        view.editing |= !valid;
        let detail = match document.as_ref() {
            Ok(_) if view.editing => "Valid JSON".to_owned(),
            Ok(rows) => node_detail(&self.source, &rows[0]),
            Err(_) => String::new(),
        };
        let search_id = ui.make_persistent_id("json-filter");
        let wide = ui.available_width() >= 192.;
        let toggle_width = if !wide {
            60.
        } else if ui.available_width() < 385. {
            108.
        } else {
            128.
        };
        let tools_width = toggle_width + 64.;
        let editing = view.editing;
        let searching = view.searching;
        super::block_header(ui, Kind::Json, &detail, tools_width, |ui| {
            if wide {
                let mut mode = usize::from(!editing);
                ui.add_enabled_ui(valid, |ui| {
                    super::switcher(ui, &mut mode, &["Source", "Tree"], toggle_width);
                });
                view.editing = mode == 0;
            } else {
                if super::tool(ui, Icon::Code, "Source", editing, true).clicked() {
                    view.editing = true;
                }
                if super::tool(ui, Icon::Glyph("list-tree"), "Tree", !editing, valid).clicked() {
                    view.editing = false;
                }
            }
            if super::tool(ui, Icon::Search, "Search JSON", view.searching, valid).clicked() {
                if view.searching {
                    view.close_search(ui, search_id);
                } else {
                    view.editing = false;
                    view.searching = true;
                }
            }
            let copy = super::tool(ui, Icon::Copy, "Copy JSON", false, !self.source.is_empty());
            if copy.clicked() {
                ui.ctx().copy_text(self.source.clone());
            }
            menu::context(&copy).show(|ui| {
                if menu::action(ui, Icon::Copy, "Copy JSON").clicked() {
                    ui.ctx().copy_text(self.source.clone());
                    ui.close();
                }
                if valid && menu::action(ui, Icon::Glyph("route"), "Copy root path").clicked() {
                    ui.ctx().copy_text("$".to_owned());
                    ui.close();
                }
            });
        });
        if view.editing && view.searching {
            view.close_search(ui, search_id);
        }
        if view.editing {
            if editor_field(ui, &mut self.source, locked, !editing && !locked) {
                document = cached(ui, egui::util::hash(&self.source), || index(&self.source));
                ui.ctx().request_repaint();
            }
            if !self.source.trim().is_empty()
                && let Err(message) = document.as_ref()
            {
                ui.horizontal_top(|ui| {
                    ui.add(
                        theme::icon(ui, Icon::Glyph("circle-exclamation-point"), 15.)
                            .tint(theme::palette().danger),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(message)
                                .color(theme::palette().danger)
                                .size(13.),
                        )
                        .wrap(),
                    );
                });
            }
        } else if let Ok(rows) = document.as_ref() {
            tree(ui, &self.source, rows, &mut view, search_id, !searching);
        }
        ui.data_mut(|d| d.insert_temp(id, view));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_focus_and_mode_switches_keep_the_toolbar_still() {
        use crate::widgets::test_ui::{click, frame, key};
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        let mut state = State {
            source: r#"{"records":[{"price":14}]}"#.into(),
        };
        let mut render = |events| {
            frame(&ctx, events, |ui| {
                ui.set_width(318.);
                state.show(ui, false);
            })
        };
        render(vec![]);
        let controls = render(vec![]);
        for events in click(controls["Search JSON"].center()) {
            render(events);
        }
        let search = ctx
            .memory(|m| m.focused())
            .expect("search should have focus");
        render(vec![egui::Event::Text("price".into())]);
        assert_eq!(
            egui::TextEdit::load_state(&ctx, search)
                .unwrap()
                .cursor
                .char_range()
                .unwrap()
                .primary
                .index
                .0,
            5
        );
        render(key(egui::Key::Escape, egui::Modifiers::NONE));
        assert!(!render(vec![]).contains_key("Search keys and values"));
        for events in click(controls["Source"].center()) {
            render(events);
        }
        let source = render(vec![]);
        assert!(source.contains_key("JSON source"));
        for name in ["Source", "Tree", "Search JSON", "Copy JSON"] {
            assert_eq!(controls[name], source[name]);
        }
    }

    #[test]
    fn tree_summaries_use_plain_counts_and_align_fields_without_a_root_prefix() {
        let text = r#"{"orders":[{"amount":12}],"complete":true}"#;
        let rows = index(text).unwrap();
        assert_eq!(node_detail(text, &rows[0]), "2 keys");
        assert_eq!(label(text, &rows[1]).text, r#""orders": 1 item"#);
        assert_eq!(label(text, &rows[2]).text, "[0]  1 key");
        assert_eq!(label(text, &rows[4]).text, r#""complete": true"#);
        let scalar = index("false").unwrap();
        assert_eq!(label("false", &scalar[0]).text, "false");
    }

    #[test]
    fn paths_and_values_preserve_order_escapes_and_number_spelling() {
        let text =
            r#"  { "z" : [1e999, {"a.b\"/文": 123456789012345678901234567890}], "a":null } "#;
        let rows = index(text).unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].children, 2);
        assert_eq!(&text[rows[0].value.clone()], text.trim());
        assert_eq!(&text[rows[2].value.clone()], "1e999");
        assert_eq!(
            &text[rows[3].value.clone()],
            r#"{"a.b\"/文": 123456789012345678901234567890}"#
        );
        assert_eq!(path(text, &rows, 4), r#"$["z"][1]["a.b\"/文"]"#);
        assert_eq!(path(text, &rows, 0), "$");
        assert_eq!(path(text, &rows, 5), r#"$["a"]"#);
    }

    #[test]
    fn filtering_reveals_ancestors_and_keeps_fold_state() {
        let text = r#"{"list":[{"title":"Caf\u00e9"},false],"size":4}"#;
        let rows = index(text).unwrap();
        let mut open = HashSet::from([0]);
        assert_eq!(visible(text, &rows, "", &open), [0, 1, 5]);
        for query in [" CAFÉ ", "titLE"] {
            assert_eq!(visible(text, &rows, query, &open), [0, 1, 2, 3]);
        }
        assert_eq!(visible(text, &rows, "FALSE", &open), [0, 1, 4]);
        assert!(visible(text, &rows, "missing", &open).is_empty());
        assert_eq!(visible(text, &rows, "", &open), [0, 1, 5]);
        open.insert(1);
        assert_eq!(visible(text, &rows, "", &open), [0, 1, 2, 4, 5]);
        open.clear();
        assert_eq!(visible(text, &rows, "", &open), [0]);
    }

    #[test]
    fn validates_complete_documents_and_handles_deep_arrays() {
        for invalid in ["", "{", "null null", "[1,]", "{\"a\":1,}"] {
            let err = index(invalid).err().unwrap();
            assert!(err.contains("line") && err.contains("column"), "{err}");
        }
        for leaf in ["[]", "{}", "null", r#""hello""#, "true", "0"] {
            assert_eq!(index(leaf).unwrap().len(), 1);
        }
        let text = format!("{}123{}", "[".repeat(2048), "]".repeat(2048));
        let rows = index(&text).unwrap();
        assert_eq!(rows.len(), 2049);
        assert_eq!(visible(&text, &rows, "123", &HashSet::new()).len(), 2049);
    }
}
