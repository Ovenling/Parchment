use super::*;

pub(super) fn column_settings(
    ui: &mut Ui,
    workspace: &mut Workspace,
    collection: Id,
    index: usize,
    column: Field,
    state: &mut PropertyForm,
) -> bool {
    if let Field::Property(id) = column {
        return edit_property(ui, workspace, collection, id, Some(index), state);
    }
    let view = &mut workspace.collections.get_mut(&collection).unwrap().views[index];
    let mut label = view.title_label().to_owned();
    ui.horizontal(|ui| {
        if name_editor(ui, Icon::FileText, &mut label, "Title column name", 50.0).changed() {
            view.set_title_label(label);
        }
        ui.label(
            RichText::new("Title")
                .size(13.0)
                .color(theme::palette().muted),
        )
        .on_hover_text("This column opens the record page");
    });
    ui.separator();
    page_icons(ui, view);
    if has_widths(view) && action(ui, Icon::Reset, "Reset column widths").clicked() {
        view.reset_column_widths();
        return true;
    }
    false
}

fn name_editor(
    ui: &mut Ui,
    icon: Icon,
    name: &mut String,
    label: &str,
    extra: f32,
) -> egui::Response {
    let w = ui.available_width() - extra - ui.spacing().item_spacing.x;
    let frame = Frame::new()
        .inner_margin(egui::Margin::symmetric(9, 6))
        .corner_radius(7)
        .fill(theme::palette().paper)
        .stroke(Stroke::new(1.0, theme::palette().line));
    let id = ui.make_persistent_id("column-name");
    let frame = if ui.memory(|m| m.has_focus(id)) {
        frame.stroke(Stroke::new(1.0, theme::palette().accent))
    } else {
        frame
    };
    let width = (w - frame.total_margin().sum().x).max(50.0);
    frame
        .show(ui, |ui| {
            ui.set_width(width);
            ui.spacing_mut().interact_size.y = 20.0;
            ui.add(theme::icon(ui, icon, 16.0).tint(theme::palette().accent));
            let field = ui
                .add(
                    TextEdit::singleline(name)
                        .id(id)
                        .desired_width(ui.available_width())
                        .font(theme::bold(15.0))
                        .hint_text("Column name")
                        .margin(egui::Margin::ZERO)
                        .frame(Frame::new()),
                )
                .accessible_name(label);
            crate::editor::block_field(&field);
            field
        })
        .inner
}

fn has_widths(view: &View) -> bool {
    view.table_fields()
        .iter()
        .any(|field| view.column_width(*field).is_some())
}

fn action(ui: &mut Ui, icon: Icon, label: &str) -> egui::Response {
    ui.add(
        Button::new((
            theme::icon(ui, icon, 16.0).tint(theme::palette().muted),
            RichText::new(label).size(14.0).color(theme::palette().ink),
            Atom::grow(),
        ))
        .min_size(vec2(ui.available_width(), 30.0))
        .gap(8.0)
        .frame_when_inactive(false)
        .truncate(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn visibility(ui: &mut Ui, icon: Icon, name: &str, hidden: &mut bool) {
    ui.push_id(name, |ui| {
        ui.horizontal(|ui| {
            let width = ui.available_width() - 34.0 - ui.spacing().item_spacing.x;
            let label = ui
                .add(
                    Button::new((
                        theme::icon(ui, icon, 16.0).tint(theme::palette().muted),
                        RichText::new(name).size(14.0),
                        Atom::grow(),
                    ))
                    .min_size(vec2(width, 30.0))
                    .frame_when_inactive(false)
                    .gap(8.0)
                    .truncate(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let toggle = switch(ui, name, !*hidden);
            if label.clicked() || toggle.clicked() {
                *hidden = !*hidden;
            }
        });
    });
}

pub(super) fn page_icons(ui: &mut Ui, view: &mut View) {
    visibility(
        ui,
        Icon::Shapes,
        "Show page icons",
        &mut view.hide_page_icons,
    );
}

fn color_picker(ui: &mut Ui, choice: &mut Choice) {
    if let Some(color) = color_button(ui, choice.effective_color(), &choice.name) {
        choice.color = Some(color);
    }
}

pub(in crate::database_ui) fn color_button(
    ui: &mut Ui,
    selected: ChoiceColor,
    name: &str,
) -> Option<ChoiceColor> {
    use ChoiceColor::*;
    const COLORS: [(ChoiceColor, &str); 8] = [
        (Neutral, "No color"),
        (Red, "Red"),
        (Orange, "Orange"),
        (Lime, "Lime"),
        (Green, "Green"),
        (Blue, "Blue"),
        (Purple, "Purple"),
        (Pink, "Pink"),
    ];
    let mut change = None;
    let label = COLORS.iter().find(|(c, _)| *c == selected).unwrap().1;

    let (color, tint) = choice_palette(selected);
    let button = Button::new((
        dot(color, 11.0),
        theme::icon(ui, Icon::ChevronDown, 13.0).tint(color),
    ))
    .min_size(vec2(42.0, 25.0))
    .fill(tint)
    .gap(3.0)
    .corner_radius(6);
    menu::trigger(button)
        .ui(ui, |ui| {
            menu::bounded(ui, |ui| {
                for (color, name) in COLORS {
                    let content = (dot(choice_palette(color).0, 15.0), name);
                    if menu::option(ui, selected == color, content, name).clicked() {
                        change = Some(color);
                        ui.close();
                    }
                }
            });
        })
        .0
        .accessible_name(format!("Color for {name}: {label}"))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("Change color · {label}"));
    change
}

#[derive(Clone, Copy)]
struct OptionDrag {
    list: egui::Id,
    option: Id,
}

fn handle(ui: &mut Ui, list: egui::Id, choice: &Choice) {
    let size = if theme::touch(ui.ctx()) {
        vec2(32., TOUCH_TARGET)
    } else {
        vec2(18., 26.)
    };
    let (_, rect) = ui.allocate_space(size);
    let response = ui
        .interact(rect, list.with(choice.id), egui::Sense::drag())
        .accessible_name(format!("Move option {}", choice.name))
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text("Drag to reorder");
    if response.drag_started_by(egui::PointerButton::Primary) {
        response.request_focus();
        egui::DragAndDrop::set_payload(
            ui.ctx(),
            OptionDrag {
                list,
                option: choice.id,
            },
        );
    }
    let dragging = egui::DragAndDrop::payload::<OptionDrag>(ui.ctx())
        .is_some_and(|drag| drag.list == list && drag.option == choice.id);
    let color = if dragging {
        theme::palette().accent
    } else if response.hovered() {
        theme::palette().ink
    } else {
        theme::palette().control_outline
    };
    theme::icon(ui, Icon::GripVertical, 15.0)
        .tint(color)
        .paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), vec2(15.0, 15.0)),
        );
}

/// Keep the source in the layout while dragging. The same insertion slot
/// drives the indicator and the one mutation made on release.
fn reorder_options(ui: &mut Ui, list: egui::Id, options: &mut Vec<Choice>, rows: &[egui::Rect]) {
    let Some(drag) =
        egui::DragAndDrop::payload::<OptionDrag>(ui.ctx()).filter(|drag| drag.list == list)
    else {
        return;
    };
    let Some(from) = options.iter().position(|option| option.id == drag.option) else {
        return;
    };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let bounds = ui.min_rect().expand(4.0);
    if !ui.rect_contains_pointer(bounds) {
        return;
    }
    let Some(pointer) = ui.ctx().pointer_interact_pos() else {
        return;
    };
    let pointer = ui
        .ctx()
        .layer_transform_from_global(ui.layer_id())
        .unwrap_or_default()
        * pointer;
    let slot = rows.partition_point(|row| pointer.y >= row.center().y);
    let to = slot - usize::from(slot > from);
    if ui.input(|input| input.pointer.primary_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        if from != to {
            let choice = options.remove(from);
            options.insert(to, choice);
        }
        return;
    }
    if from != to {
        let y = if slot == 0 {
            rows[0].top() - 1.0
        } else if slot == rows.len() {
            rows[slot - 1].bottom() + 1.0
        } else {
            (rows[slot - 1].bottom() + rows[slot].top()) * 0.5
        };
        let line = bounds.shrink(5.0);
        ui.painter()
            .hline(line.x_range(), y, Stroke::new(2.0, theme::palette().accent));
        ui.painter()
            .circle_filled(egui::pos2(line.left(), y), 2.5, theme::palette().accent);
    }
    let viewport = ui.clip_rect();
    let delta = ui.input(|i| i.stable_dt.min(0.05)) * 350.0;
    if bounds.top() < viewport.top() && pointer.y < viewport.top() + 25.0 {
        ui.scroll_with_delta(vec2(0.0, delta));
        ui.ctx().request_repaint();
    } else if bounds.bottom() > viewport.bottom() && pointer.y > viewport.bottom() - 25.0 {
        ui.scroll_with_delta(vec2(0.0, -delta));
        ui.ctx().request_repaint();
    }
}

fn options(ui: &mut Ui, property: &mut Property) {
    ui.separator();
    let mut added = false;
    ui.horizontal(|ui| {
        dialog::section(ui, "Options");
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let add = Button::new((
                theme::icon(ui, Icon::Plus, 15.0).tint(theme::palette().accent),
                RichText::new("Add option")
                    .size(13.5)
                    .color(theme::palette().accent),
            ))
            .frame_when_inactive(false);
            if ui.add(add).clicked() {
                property.options.push(Choice::new(format!(
                    "Option {}",
                    property.options.len() + 1
                )));
                added = true;
            }
        });
    });
    let count = property.options.len();
    let list = ui.make_persistent_id(("option-list", property.id));
    Frame::new()
        .fill(theme::palette().paper)
        .corner_radius(7)
        .inner_margin(5)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let mut rows = Vec::with_capacity(count);
            for (i, option) in property.options.iter_mut().enumerate() {
                let row = ui.push_id((list, option.id), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().interact_size.y = if theme::touch(ui.ctx()) {
                            TOUCH_TARGET
                        } else {
                            26.0
                        };
                        ui.spacing_mut().button_padding.x = 6.0;
                        ui.spacing_mut().item_spacing.x = 5.0;
                        handle(ui, list, option);
                        let before = option.effective_color();
                        if property.kind == PropertyKind::Select {
                            color_picker(ui, option);
                        }
                        // Show the text-field outline only during interaction.
                        ui.visuals_mut().widgets.inactive.bg_stroke.color = Color32::TRANSPARENT;
                        let mut editor = TextEdit::singleline(&mut option.name)
                            .id(list.with(("name", option.id)))
                            .hint_text("Option name")
                            .desired_width(ui.available_width())
                            .margin(egui::Margin::symmetric(5, 4))
                            .show(ui);
                        let response = editor.response.response.accessible_name("Option name");
                        remember_local_undo(ui, &response);
                        if response.changed() && before != ChoiceColor::Neutral {
                            option.color = Some(before);
                        }
                        if added && i + 1 == count {
                            response.request_focus();
                            response.scroll_to_me(None);
                            editor.state.cursor.set_char_range(Some(
                                egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(option.name.chars().count()),
                                ),
                            ));
                            editor.state.store(ui.ctx(), response.id);
                        }
                    });
                });
                rows.push(row.response.rect);
            }
            reorder_options(ui, list, &mut property.options, &rows);
        });
}

pub(super) fn edit_property(
    ui: &mut Ui,
    workspace: &mut Workspace,
    collection: Id,
    property: Id,
    view_index: Option<usize>,
    state: &mut PropertyForm,
) -> bool {
    let Some(p) = workspace.collections[&collection]
        .property(property)
        .filter(|p| !p.archived)
    else {
        return true;
    };
    if state
        .pending
        .as_ref()
        .is_some_and(|request| request.property == property)
    {
        return state.confirm(ui, workspace, collection, property);
    }
    state.pending = None;
    let databases = database_names(workspace);
    let catalog = if p.kind.is_computed() {
        property_catalog(workspace)
    } else {
        BTreeMap::new()
    };
    let db = workspace.collections.get_mut(&collection).unwrap();
    let p = db.properties.iter_mut().find(|p| p.id == property).unwrap();
    let mut change = None;
    let mut close = false;
    ui.horizontal(|ui| {
        name_editor(ui, property_icon(p), &mut p.name, "Property name", 30.0);
        let more =
            Button::image(theme::icon(ui, Icon::Ellipsis, 17.0).tint(theme::palette().muted))
                .frame_when_inactive(false)
                .min_size(vec2(30.0, 30.0));
        menu::trigger(more)
            .ui(ui, |ui| {
                if let Some(index) = view_index {
                    let view = &mut db.views[index];
                    if has_widths(view)
                        && menu::action(ui, Icon::Reset, "Reset column widths").clicked()
                    {
                        view.reset_column_widths();
                        close = true;
                        ui.close();
                    }
                }
                if menu::action(ui, Icon::Archive, "Archive property")
                    .on_hover_text("Keep values and hide this property in all views")
                    .clicked()
                {
                    p.archived = true;
                    ui.close();
                }
                ui.separator();
                if menu::danger(ui, Icon::Trash2, "Delete column…").clicked() {
                    change = Some(Change::Delete);
                    ui.close();
                }
            })
            .0
            .accessible_name("Column actions")
            .on_hover_text("Column actions");
    });
    let button = Button::new((
        theme::icon(ui, Icon::RefreshCw, 15.0).tint(theme::palette().muted),
        RichText::new("Property type").size(14.0),
        Atom::grow(),
    ))
    .right_text((
        RichText::new(p.kind.label())
            .size(14.0)
            .color(theme::palette().muted),
        theme::icon(ui, Icon::ChevronDown, 15.0).tint(theme::palette().muted),
    ))
    .min_size(vec2(ui.available_width(), 30.0))
    .gap(8.0)
    .frame_when_inactive(false)
    .truncate();
    menu::trigger(button)
        .ui(ui, |ui| {
            menu::bounded(ui, |ui| {
                if let Some(choice) = type_options(ui, collection, &databases) {
                    if choice.kind != p.kind || choice.target != p.relation_target {
                        change = Some(Change::Convert(choice));
                    }
                    ui.close();
                }
            });
        })
        .0
        .accessible_name("Column type");
    if p.kind != PropertyKind::AutoId
        && p.result_kind(catalog.get(&collection).map_or(&[], |v| v.as_slice()))
            .is_numeric()
    {
        field(ui, "Currency", |ui| {
            menu::combo("currency")
                .width(ui.available_width())
                .selected_text(p.currency.as_deref().unwrap_or("None"))
                .show_ui(ui, |ui| {
                    menu::prepare_combo(ui);
                    menu::choose(ui, &mut p.currency, None, "None");
                    for symbol in ["€", "$", "£", "¥", "₹", "₽"] {
                        menu::choose(ui, &mut p.currency, Some(symbol.to_owned()), symbol);
                    }
                });
        });
    }
    if matches!(p.kind, PropertyKind::Select | PropertyKind::MultiSelect) {
        options(ui, p);
    }
    if p.kind == PropertyKind::AiSummary {
        let help = if crate::app::ai::enabled(ui.ctx()) {
            "Generate a summary from the record. It stays unchanged until you choose Regenerate."
        } else {
            "Enable AI in Settings to generate summaries. Saved summaries stay readable."
        };
        ui.add(
            egui::Label::new(RichText::new(help).size(13.).color(theme::palette().muted)).wrap(),
        );
        crate::app::ai::column_button(ui, collection, p.id);
    }
    if p.kind.is_computed() {
        ui.separator();
        dialog::section(
            ui,
            if p.kind == PropertyKind::Formula {
                "Formula expression"
            } else {
                "Rollup source"
            },
        );
        computed_properties::edit(ui, collection, p, &catalog, false);
    }

    if p.kind == PropertyKind::Relation {
        relations::settings(ui, workspace, collection, property);
    }
    // A reverse relation can add a property to this same database.
    let db = workspace.collections.get_mut(&collection).unwrap();
    let p = db.properties.iter_mut().find(|p| p.id == property).unwrap();
    ui.separator();
    if matches!(p.kind, PropertyKind::Text | PropertyKind::AiSummary) {
        let mut clipped = !p.wrap_text;
        visibility(ui, Icon::Glyph("text-wrap"), "Wrap text", &mut clipped);
        p.wrap_text = !clipped;
    }
    visibility(
        ui,
        Icon::PanelRight,
        "Show on record pages",
        &mut p.hidden_in_record,
    );
    if let Some(index) = view_index
        && action(ui, Icon::EyeOff, "Hide in this view").clicked()
    {
        db.views[index].hide_column(property);
        close = true;
    }
    close |= p.archived;
    if let Some(change) = change {
        state.request(workspace, collection, property, change);
    }
    close
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        }
    }

    fn frame(
        ctx: &egui::Context,
        p: &mut Property,
        events: Vec<Event>,
    ) -> (Vec<(Rect, Rect)>, Rect, f32) {
        let mut rects = Vec::new();
        let mut viewport = Rect::NOTHING;
        let mut offset = 0.0;
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(320.0);
                dialog::popup_style(ui);
                rects.clear();
                let area = ScrollArea::vertical()
                    .max_height(199.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let list = ui.make_persistent_id(("option-list", p.id));
                        options(ui, p);
                        for choice in &p.options {
                            let handle = ctx.read_response(list.with(choice.id)).unwrap();
                            let input = ctx.read_response(list.with(("name", choice.id))).unwrap();
                            rects.push((handle.rect, input.rect));
                        }
                    });
                viewport = area.inner_rect;
                offset = area.state.clamped_offset().y;
            },
        )
        .drop_without_applying_deltas();
        (rects, viewport, offset)
    }

    #[test]
    fn option_handle_moves_whole_choices_only_on_release_and_cancels_cleanly() {
        for kind in [PropertyKind::Select, PropertyKind::MultiSelect] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let mut p = Collection::new("Tasks").properties.remove(0);
            p.kind = kind;
            p.options[0].color = Some(ChoiceColor::Purple);
            let before = p.options.clone();
            let (rows, _, _) = frame(&ctx, &mut p, vec![]);
            let first = rows[0].0.center();
            let last = rows[2].1.center_bottom() - vec2(0.0, 2.0);
            assert_eq!(
                rows,
                frame(&ctx, &mut p, vec![Event::PointerMoved(first)]).0
            );
            for (cancel, outside) in [(true, false), (false, true), (false, false)] {
                frame(
                    &ctx,
                    &mut p,
                    vec![Event::PointerMoved(first), button(first, true)],
                );
                frame(&ctx, &mut p, vec![Event::PointerMoved(last)]);
                assert!(egui::DragAndDrop::has_payload_of_type::<OptionDrag>(&ctx));
                assert_eq!(p.options, before);
                if cancel {
                    frame(
                        &ctx,
                        &mut p,
                        vec![Event::Key {
                            key: egui::Key::Escape,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: Modifiers::NONE,
                        }],
                    );
                }
                let release = if outside {
                    last + vec2(525.0, 0.0)
                } else {
                    last
                };
                frame(
                    &ctx,
                    &mut p,
                    vec![Event::PointerMoved(release), button(release, false)],
                );
                assert!(!egui::DragAndDrop::has_any_payload(&ctx));
                if cancel || outside {
                    assert_eq!(p.options, before);
                }
            }
            let mut expected = before;
            expected.rotate_left(1);
            assert_eq!(p.options, expected);
            frame(&ctx, &mut p, vec![]);
            assert_eq!(p.options, expected);
        }
    }

    #[test]
    fn long_option_lists_scroll_while_dragging_at_the_edge() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut p = Collection::new("Tasks").properties.remove(0);
        p.options
            .extend((0..30).map(|n| Choice::new(format!("Stage {n}"))));
        let first_id = p.options[0].id;
        let (rows, viewport, _) = frame(&ctx, &mut p, vec![]);
        let first = rows[0].0.center();
        let edge = viewport.center_bottom() - vec2(0.0, 6.0);
        frame(
            &ctx,
            &mut p,
            vec![Event::PointerMoved(first), button(first, true)],
        );
        frame(&ctx, &mut p, vec![Event::PointerMoved(edge)]);
        let mut offset = 0.0;
        for _ in 0..8 {
            offset = frame(&ctx, &mut p, vec![]).2;
        }
        assert!(offset > 0.0);
        assert_eq!(p.options[0].id, first_id);
        frame(&ctx, &mut p, vec![button(edge, false)]);
        assert_ne!(p.options[0].id, first_id);
    }
}
