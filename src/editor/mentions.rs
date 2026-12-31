//! Keep the query as ordinary rich text until an item is chosen. Cancelling,
//! moving the cursor or switching panes therefore never loses typed text.
use super::*;

pub(super) struct Mention {
    start: Point,
    text: String,
    selected: usize,
    scroll: bool,
}

impl Mention {
    fn detect(
        page: &Page,
        selection: Selection,
        previous: Option<&Self>,
        input: &str,
    ) -> Option<Self> {
        let point = selection.focus;
        if point != selection.anchor || selection.scope != SelectionScope::Text {
            return None;
        }
        let block = &page.blocks[index(page, point.block)?];
        if !editable(block.kind) || plain_text(block.kind) {
            return None;
        }
        let head = block
            .text
            .slice(point.offset.saturating_sub(258)..point.offset)
            .plain();
        let wiki = head.rfind("[[");
        let at = head.rfind('@');
        let pos = wiki.max(at)?;
        let (prefix, text) = head.split_at(pos);
        let before = prefix.chars().next_back();
        if before == Some('\\')
            || text.contains(['\n', '\r'])
            || (text.starts_with('@')
                && (before.is_some_and(|c| c.is_alphanumeric() || "_./+-".contains(c))
                    || text[1..].starts_with(char::is_whitespace)))
        {
            return None;
        }
        let start = Point {
            block: point.block,
            offset: point.offset.checked_sub(text.chars().count())?,
        };
        // A dismissed query stays dismissed until a fresh marker is typed.
        let marker = if text.starts_with('@') { 1 } else { 2 };
        if previous.is_none_or(|old| old.start != start)
            && input.chars().count() <= point.offset - start.offset - marker
        {
            return None;
        }
        let marks = block.text.marks_at(start.offset + 1);
        if marks.code || marks.link.is_some() {
            return None;
        }
        Some(Self {
            start,
            text: text.to_owned(),
            selected: 0,
            scroll: true,
        })
    }

    fn current(&self, page: &Page, selection: Option<Selection>) -> bool {
        selection.is_some_and(|s| {
            s.anchor == s.focus
                && s.focus.block == self.start.block
                && s.focus.offset == self.start.offset + self.text.chars().count()
                && index(page, self.start.block).is_some_and(|i| {
                    let b = &page.blocks[i];
                    editable(b.kind)
                        && !plain_text(b.kind)
                        && b.text.slice(self.start.offset..s.focus.offset).plain() == self.text
                })
        })
    }

    fn matches<'a>(&self, names: &'a [PageLink]) -> Vec<&'a PageLink> {
        let query = self
            .text
            .strip_prefix('@')
            .unwrap_or_else(|| &self.text[2..])
            .trim_end_matches(']')
            .trim()
            .to_lowercase();
        let mut matches: Vec<_> = names
            .iter()
            .filter_map(|p| {
                let title = p.title.to_lowercase();
                title
                    .find(&query)
                    .map(|pos| ((title != query, pos != 0, title), p))
            })
            .collect();
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        matches.into_iter().map(|(_, p)| p).collect()
    }
}

impl Editor {
    pub(super) fn update_mention(
        &mut self,
        ui: &Ui,
        page: &mut Page,
        names: &[PageLink],
        input: &str,
    ) {
        if self.mention.is_none() && !input.contains(['@', '[']) {
            return;
        }
        self.mention = self
            .selection
            .and_then(|s| Mention::detect(page, s, self.mention.as_ref(), input));
        if let Some(m) = self.mention.as_ref()
            && let Some(query) = m.text.strip_prefix("[[").and_then(|s| s.strip_suffix("]]"))
        {
            let query = query.trim().to_lowercase();
            let mut exact = names.iter().filter(|p| p.title.to_lowercase() == query);
            if let Some(target) = exact.next()
                && exact.next().is_none()
            {
                self.choose_mention(ui, page, target);
            } else {
                self.mention = None;
            }
        }
    }

    fn choose_mention(&mut self, ui: &Ui, page: &mut Page, target: &PageLink) {
        let Some(m) = self.mention.take() else {
            return;
        };
        if page.locked || !m.current(page, self.selection) {
            return;
        }
        self.set_point(m.start.block, m.start.offset, true);
        let mut marks = self.selected_marks(page);
        marks.link = Some(target.inline_link());
        self.typing = Some(marks.clone());
        self.insert_text(page, &target.title);
        marks.link = None;
        self.typing = Some(marks);
        self.request_focus = true;
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::unique("markdown-converted"), true));
    }

    pub(super) fn mention_input(
        &mut self,
        ui: &Ui,
        page: &mut Page,
        names: &[PageLink],
        event: &Event,
    ) -> bool {
        let Some(m) = self.mention.as_mut() else {
            return false;
        };
        if !m.current(page, self.selection) {
            self.mention = None;
            return false;
        }
        match event {
            Event::Key {
                key: Key::Escape, ..
            } => {
                self.mention = None;
                true
            }
            Event::Key { key, modifiers, .. }
                if modifiers.is_none()
                    && self.preedit.is_empty()
                    && matches!(key, Key::ArrowUp | Key::ArrowDown | Key::Enter | Key::Tab) =>
            {
                let matches = m.matches(names);
                if matches.is_empty() {
                    self.mention = None;
                    return false;
                }
                let count = matches.len();
                if matches!(key, Key::Enter | Key::Tab) {
                    let target = matches[m.selected.min(count - 1)];
                    self.choose_mention(ui, page, target);
                } else {
                    let step = if *key == Key::ArrowDown { 1 } else { count - 1 };
                    m.selected = (m.selected + step) % count;
                    m.scroll = true;
                }
                ui.memory_mut(|mem| mem.move_focus(egui::FocusDirection::None));
                true
            }
            Event::Key {
                key: Key::Backspace | Key::A,
                ..
            }
            | Event::Text(_)
            | Event::Ime(_) => false,
            _ => {
                self.mention = None;
                false
            }
        }
    }

    pub(super) fn mention_popup(
        &mut self,
        ui: &Ui,
        page: &mut Page,
        names: &[PageLink],
        rows: &[Row],
        caret: Option<Rect>,
        editor_id: egui::Id,
    ) {
        let Some(m) = self.mention.as_mut() else {
            return;
        };
        let id = editor_id.with("page-mention");
        let over = ui
            .input(|i| i.pointer.interact_pos())
            .and_then(|p| ui.ctx().layer_id_at(p))
            .is_some_and(|layer| layer.id == id);
        if !m.current(page, self.selection)
            || self.link_query.is_some()
            || (!over
                && (!ui.memory(|mem| mem.has_focus(editor_id))
                    || ui.input(|i| i.pointer.any_pressed())))
        {
            self.mention = None;
            return;
        }
        let Some(caret) = caret.filter(|r| ui.is_rect_visible(*r)) else {
            return;
        };
        if !self.preedit.is_empty() {
            return;
        }
        // Follow scrolling while keeping the left edge at the original
        // marker. A longer query should not push the picker across the page.
        let marker = rows
            .iter()
            .find(|r| r.block == m.start.block)
            .map(|row| {
                row.galley
                    .pos_from_cursor(CCursor::new(m.start.offset))
                    .translate(row.rect.min.to_vec2())
            })
            .unwrap_or(caret);
        let to_global = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default();
        let caret = to_global * caret;
        let screen = ui.ctx().content_rect().shrink(8.);
        let width = screen.width().clamp(140., 324.);
        let left = (to_global * marker)
            .left()
            .min(screen.right() - width)
            .max(screen.left());
        let anchor =
            Rect::from_min_size(egui::pos2(left, caret.top()), vec2(width, caret.height()));
        let below = screen.bottom() - anchor.bottom();
        let above = anchor.top() - screen.top();
        let upward = below < 300. && above > below;
        let room = if upward { above } else { below };
        let mut open = true;
        let mut pick = None;
        let mut dismiss = false;
        egui::Popup::new(id, ui.ctx().clone(), anchor, ui.layer_id())
            .open_bool(&mut open)
            .align(if upward {
                egui::RectAlign::TOP_START
            } else {
                egui::RectAlign::BOTTOM_START
            })
            .align_alternatives(&[])
            .width(width)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .style(menu::style)
            .frame(
                egui::Frame::popup(ui.style())
                    .fill(theme::palette().surface)
                    .stroke(Stroke::new(1., theme::palette().line))
                    .inner_margin(7)
                    .corner_radius(10),
            )
            .layout(egui::Layout::top_down(egui::Align::Min))
            .gap(6.)
            .show(|ui| {
                ui.set_width(width - 16.);
                ui.spacing_mut().item_spacing.y = 2.;
                let pages = m.matches(names);
                if pages.is_empty() {
                    dismiss = empty_results(ui);
                    return;
                }
                ui.horizontal(|ui| {
                    ui.add_space(5.);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new("Pages and databases")
                                .font(theme::bold(12.5))
                                .color(theme::palette().muted),
                        )
                        .selectable(false)
                        .truncate(),
                    );
                });
                m.selected = m.selected.min(pages.len() - 1);
                let height = menu::row_size(ui).y.max(34.);
                let stride = height + ui.spacing().item_spacing.y;
                let mut scroll = egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .animated(false)
                    .max_height(
                        (7. * stride - ui.spacing().item_spacing.y).min((room - 56.).max(height)),
                    );
                if std::mem::take(&mut m.scroll) {
                    scroll =
                        scroll.vertical_scroll_offset(m.selected.saturating_sub(3) as f32 * stride);
                }
                scroll.show_rows(ui, height, pages.len(), |ui, range| {
                    for i in range {
                        let p = pages[i];
                        let icon = crate::page_icons::image(
                            ui,
                            p.icon.as_deref(),
                            p.fallback_icon(),
                            16.,
                            theme::palette().muted,
                        );
                        let mut row =
                            egui::Button::new((icon, p.title.as_str(), egui::Atom::grow()))
                                .selected(i == m.selected)
                                .gap(8.)
                                .truncate();
                        if p.database {
                            row = row.right_text(
                                egui::RichText::new("Database")
                                    .size(12.)
                                    .color(theme::palette().muted),
                            );
                        }
                        let response = ui
                            .add_sized([ui.available_width(), height], row)
                            .accessible_name(&p.title)
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if response.clicked() {
                            pick = Some(p);
                        }
                    }
                });
            });
        if let Some(target) = pick {
            self.choose_mention(ui, page, target);
        } else if dismiss || !open {
            self.mention = None;
            if dismiss {
                ui.memory_mut(|m| m.request_focus(editor_id));
            }
        }
    }
}

fn empty_results(ui: &mut Ui) -> bool {
    let touch = theme::touch(ui.ctx());
    let mut dismiss = false;
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(5, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.;
                let (rect, _) = ui.allocate_exact_size(vec2(32., 32.), Sense::hover());
                ui.painter().rect_filled(rect, 8, theme::palette().tint);
                theme::icon(ui, Icon::Glyph("search-x"), 18.)
                    .tint(theme::palette().accent)
                    .paint_at(ui, Rect::from_center_size(rect.center(), vec2(18., 18.)));
                let button = if touch {
                    crate::dialog::TOUCH_SIZE
                } else {
                    34.
                };
                let width = (ui.available_width() - button - 9.).max(48.);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 3.;
                    ui.add(
                        egui::Label::new(egui::RichText::new("No matches").font(theme::bold(14.)))
                            .selectable(false),
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new("Try a page or database name.")
                                .size(12.5)
                                .color(theme::palette().muted),
                        )
                        .wrap()
                        .selectable(false),
                    );
                });
                dismiss = if touch {
                    crate::dialog::touch_icon_button(ui, Icon::X, "Dismiss", true).clicked()
                } else {
                    ui.spacing_mut().interact_size.y = 23.;
                    ui.add_sized(
                        [button, 23.],
                        egui::Button::new(
                            egui::RichText::new("Esc")
                                .size(12.)
                                .color(theme::palette().nav_text),
                        )
                        .fill(theme::palette().control)
                        .stroke(Stroke::new(1., theme::palette().line))
                        .corner_radius(5),
                    )
                    .on_hover_text("Dismiss and keep typing")
                    .clicked()
                };
            });
        });
    dismiss
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> [PageLink; 2] {
        ["Paper", "Pasta"].map(|title| PageLink {
            id: crate::model::new_id(),
            database: false,
            mind_map: false,
            title: title.into(),
            icon: None,
            blocks: Default::default(),
            source: None,
        })
    }

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn frame(
        ctx: &egui::Context,
        editor: &mut Editor,
        page: &mut Page,
        names: &[PageLink],
        events: Vec<Event>,
    ) -> Option<egui::Pos2> {
        text_position(ctx, editor, page, names, events, "Pasta")
    }

    fn text_position(
        ctx: &egui::Context,
        editor: &mut Editor,
        page: &mut Page,
        names: &[PageLink],
        events: Vec<Event>,
        label: &str,
    ) -> Option<egui::Pos2> {
        let output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(380.);
                editor.show(ui, page, names, false, |_, _| {});
            },
        );
        let center = output.shapes.iter().find_map(|shape| {
            if let egui::Shape::Text(text) = &shape.shape
                && text.galley.job.text == label
            {
                Some(text.pos + text.galley.size() * 0.5)
            } else {
                None
            }
        });
        output.drop_without_applying_deltas();
        center
    }

    #[test]
    fn empty_mention_stays_by_the_marker_and_dismissal_keeps_the_text() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let mut page = Page::new("Notes");
        editor.focus_block(page.blocks[0].id);
        let names = names();
        let mut draw =
            |events, label| text_position(&ctx, &mut editor, &mut page, &names, events, label);
        draw(vec![Event::Text("@stu".into())], "No matches");
        let pos = draw(vec![], "No matches").unwrap();
        draw(vec![Event::Text("dio".into())], "No matches");
        assert_eq!(draw(vec![], "No matches"), Some(pos));
        let escape = draw(vec![], "Esc").unwrap();
        for pressed in [true, false] {
            draw(
                vec![
                    Event::PointerMoved(escape),
                    Event::PointerButton {
                        pos: escape,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
                "Esc",
            );
        }
        assert!(draw(vec![Event::Text("!".into())], "No matches").is_none());
        assert!(editor.mention.is_none());
        assert_eq!(page.blocks[0].text.plain(), "@studio!");
    }

    #[test]
    fn database_mention_is_a_link_to_the_collection_even_when_a_page_shares_its_name() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let mut names = names();
        names[1].title = names[0].title.clone();
        names[1].database = true;
        let mut page = Page::new("Notes");
        editor.focus_block(page.blocks[0].id);
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![Event::Text("@pap".into())],
        );
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![
                key(Key::ArrowDown),
                key(Key::Enter),
                Event::Text("!".into()),
            ],
        );
        let text = &page.blocks[0].text;
        assert_eq!(text.plain(), "Paper!");
        assert_eq!(text.marks_at(1).link, Some(Link::Database(names[1].id)));
        assert_eq!(text.marks_at(6).link, None);
    }

    #[test]
    fn mention_replaces_only_the_query_and_keeps_typing_unlinked() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let names = names();
        let mut page = Page::new("Notes");
        page.blocks[0].text = RichText::from_plain("🍝 •");
        editor.set_point(page.blocks[0].id, 2, false);
        editor.request_focus = true;
        editor.typing = Some(Marks {
            bold: true,
            ..Default::default()
        });
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![Event::Text("@PA".into())],
        );
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![
                key(Key::ArrowDown),
                key(Key::Enter),
                Event::Text("!".into()),
            ],
        );
        let text = &page.blocks[0].text;
        assert_eq!(text.plain(), "🍝 Pasta!•");
        assert_eq!(text.marks_at(3).link, Some(Link::Page(names[1].id)));
        assert!(text.marks_at(3).bold);
        assert!(text.marks_at(8).bold);
        assert_eq!(text.marks_at(8).link, None);
    }

    #[test]
    fn wiki_links_complete_on_exact_close_or_picker_click() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let names = names();
        let mut page = Page::new("Notes");
        editor.focus_block(page.blocks[0].id);
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![
                Event::Text("[[paper]]".into()),
                Event::Text(" and [[pa".into()),
            ],
        );
        let pos = frame(&ctx, &mut editor, &mut page, &names, vec![]).unwrap();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut editor,
                &mut page,
                &names,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
        let text = &page.blocks[0].text;
        assert_eq!(text.plain(), "Paper and Pasta");
        assert_eq!(text.marks_at(1).link, Some(Link::Page(names[0].id)));
        assert_eq!(text.marks_at(11).link, Some(Link::Page(names[1].id)));
    }

    #[test]
    fn dismissed_queries_emails_and_code_are_literal() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut editor = Editor::default();
        let names = names();
        let mut page = Page::new("Notes");
        editor.focus_block(page.blocks[0].id);
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![Event::Text("me@paper.org".into())],
        );
        assert!(editor.mention.is_none());
        // egui installs the editor's Escape filter after one focused frame.
        frame(&ctx, &mut editor, &mut page, &names, vec![]);
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![
                Event::Text(" [[pa".into()),
                key(Key::Escape),
                Event::Text("sta]]".into()),
            ],
        );
        assert_eq!(page.blocks[0].text.plain(), "me@paper.org [[pasta]]");
        assert!(editor.mention.is_none());
        page.blocks[0].kind = BlockKind::Code {
            language: Language::Auto,
        };
        frame(
            &ctx,
            &mut editor,
            &mut page,
            &names,
            vec![Event::Text(" @pa".into())],
        );
        assert!(editor.mention.is_none());
    }
}
