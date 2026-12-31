use super::*;
use crate::dialog;
use egui::vec2;

pub(super) mod filters;
mod property_editor;
use filters::filters;
pub(super) use filters::{and_conditions, filter_kind, operator_name};
pub(super) use property_editor::color_button;
use property_editor::{column_settings, edit_property, page_icons};

// The parent owns its open state. egui's popup memory is then available
// to the field, operator, and value pickers inside the form.
#[derive(Clone, Copy)]
pub(super) struct Dropdown {
    pub(super) active: SettingsPanel,
    trigger: egui::Id,
    rect: egui::Rect,
    tabbed: bool,
    align_right: bool,
    child_open: bool,
    pub(super) reveal_column: bool,
}

impl Dropdown {
    pub(super) fn load(ui: &Ui, owner: egui::Id) -> Option<Self> {
        ui.data(|data| data.get_temp::<Self>(owner))
            .filter(|panel| ui.ctx().read_response(panel.popup_id(owner)).is_some())
    }

    pub(super) fn store(ui: &Ui, owner: egui::Id, panel: Option<Self>) {
        ui.data_mut(|data| {
            if let Some(panel) = panel {
                data.insert_temp(owner, panel);
            } else {
                data.remove::<Self>(owner);
            }
        });
    }

    pub(super) fn new(active: SettingsPanel, trigger: &egui::Response, align_right: bool) -> Self {
        Self {
            active,
            trigger: trigger.id,
            rect: trigger.interact_rect,
            tabbed: matches!(active, SettingsPanel::View | SettingsPanel::Properties),
            align_right,
            reveal_column: false,
            child_open: false,
        }
    }

    pub(super) fn toggle(
        panel: &mut Option<Self>,
        section: SettingsPanel,
        trigger: &egui::Response,
        align_right: bool,
    ) {
        if panel.is_some_and(|open| open.trigger == trigger.id) {
            *panel = None;
        } else {
            *panel = Some(Self::new(section, trigger, align_right));
        }
    }

    pub(super) fn popup_id(self, owner: egui::Id) -> egui::Id {
        owner.with(self.trigger)
    }
}

pub(super) fn show(
    ui: &Ui,
    id: egui::Id,
    workspace: &mut Workspace,
    collection: Id,
    index: Option<usize>,
    mut panel: Dropdown,
    embedded: bool,
) -> Option<Dropdown> {
    let ctx = ui.ctx();
    if ctx.memory(|m| m.top_modal_layer().is_some()) {
        return None;
    }
    // Track the control during scrolling and resizing. A condition may
    // temporarily have no chip while its operand is being edited.
    if let Some(trigger) = ctx.read_response(panel.trigger) {
        panel.rect = trigger.interact_rect;
    }
    if !panel.rect.is_positive() || !ui.clip_rect().intersects(panel.rect) {
        return None;
    }
    let screen = ctx.content_rect().shrink(8.0);
    let width = screen.width().min(match panel.active {
        SettingsPanel::AddColumn => 246.0,
        SettingsPanel::Column(Field::Title) => 300.0,
        SettingsPanel::Column(Field::Property(id))
            if workspace.collections[&collection]
                .property(id)
                .is_some_and(|p| !p.kind.is_computed()) =>
        {
            346.0
        }
        SettingsPanel::Filters => 418.0,
        SettingsPanel::View
        | SettingsPanel::Properties
        | SettingsPanel::Computed(_)
        | SettingsPanel::Column(_) => 432.0,
        _ => 364.0,
    });
    let left = if panel.align_right {
        panel.rect.right() - width
    } else {
        panel.rect.left()
    };
    let mut anchor = panel.rect;
    anchor.set_left(left.clamp(screen.left(), (screen.right() - width).max(screen.left())));
    anchor.set_right(anchor.left() + width);
    let above = anchor.top() - screen.top();
    let below = screen.bottom() - anchor.bottom();
    let touch = theme::touch(ctx);
    let (align, room) = if touch && above.max(below) < 220. {
        // The keyboard or a landscape phone may leave too little space
        // on either side of the button. Allow the dropdown to overlap it.
        anchor.set_top(screen.top() - 6.);
        anchor.set_bottom(screen.top() - 5.);
        (egui::RectAlign::BOTTOM_START, screen.height())
    } else if below < 250.0 && above > below {
        (egui::RectAlign::TOP_START, above)
    } else {
        (egui::RectAlign::BOTTOM_START, below)
    };
    let popup_id = panel.popup_id(id);
    let opening = ctx.read_response(popup_id).is_none();
    let mut state = ctx
        .data_mut(|data| data.remove_temp::<PropertyForm>(popup_id))
        .filter(|_| !opening)
        .unwrap_or_default();
    let popup_before = egui::Popup::is_any_open(ctx);
    let child_open = panel.child_open && popup_before;
    let mut open = true;
    let frame = Frame::new()
        .inner_margin(12)
        .fill(theme::palette().surface)
        .corner_radius(10)
        .stroke(Stroke::new(1.0, theme::palette().line))
        .shadow(egui::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 1,
            color: Color32::from_black_alpha(105),
        });
    egui::Popup::new(popup_id, ctx.clone(), anchor, ui.layer_id())
        .anchor_widget(panel.trigger)
        .align(align)
        .align_alternatives(&[])
        .gap(5.0)
        .width(width)
        .accessible_name(match panel.active {
            SettingsPanel::View => "View settings",
            SettingsPanel::Visibility => "Visible properties",
            SettingsPanel::Properties => "Properties",
            SettingsPanel::Filters => "Filters",
            SettingsPanel::Sort => "Sort",
            SettingsPanel::Column(_) => "Edit column",
            SettingsPanel::AddColumn => "Add column",
            SettingsPanel::Computed(_) => "Edit calculation",
        })
        .frame(frame)
        .open_bool(&mut open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(width - frame.total_margin().sum().x);
            ui.set_max_height((room - 5.0 - frame.total_margin().sum().y).max(110.0));
            dialog::popup_style(ui);
            if touch {
                ui.spacing_mut().interact_size.y = TOUCH_TARGET;
            }
            if room < 320.0 {
                ui.spacing_mut().item_spacing.y = 4.0;
            }
            if panel.tabbed {
                let previous = panel.active;
                tabs(ui, &mut panel.active, embedded);
                if previous != panel.active {
                    state = PropertyForm::default();
                }
            }
            let key = id.with(panel.active);
            ScrollArea::vertical()
                .id_salt(key)
                .scroll_source(scroll_source(ui))
                .max_height(528.0)
                .min_scrolled_height(48.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.push_id(key, |ui| match panel.active {
                        SettingsPanel::Properties => {
                            show_properties(ui, workspace, collection, &mut state)
                        }
                        SettingsPanel::AddColumn => {
                            menu::style(ui.style_mut());
                            dialog::section(ui, "Add column");
                            ui.separator();
                            let names = database_names(workspace);
                            let db = workspace.collections.get_mut(&collection).unwrap();
                            if let Some(id) = add_property_options(ui, db, &names) {
                                panel.active = SettingsPanel::Column(Field::Property(id));
                                panel.reveal_column = true;
                                ui.ctx().request_repaint();
                            }
                        }
                        SettingsPanel::Column(field) => {
                            let Some(index) = index else { return };
                            if column_settings(ui, workspace, collection, index, field, &mut state)
                            {
                                ui.close();
                            }
                        }
                        SettingsPanel::Computed(id) => {
                            let catalog = property_catalog(workspace);
                            let db = workspace.collections.get_mut(&collection).unwrap();
                            if let Some(p) = db
                                .properties
                                .iter_mut()
                                .find(|p| p.id == id && p.kind.is_computed() && !p.archived)
                            {
                                dialog::section(ui, &p.name);
                                ui.label(
                                    RichText::new("Changes apply to all records.")
                                        .size(13.0)
                                        .color(theme::palette().muted),
                                );
                                if computed_properties::edit(ui, collection, p, &catalog, opening) {
                                    ui.close();
                                    ui.ctx().request_repaint();
                                }
                            } else {
                                ui.close();
                            }
                        }
                        section => {
                            let Some(index) = index else { return };
                            let db = workspace.collections.get_mut(&collection).unwrap();
                            let view = &mut db.views[index];
                            match section {
                                SettingsPanel::View => view_settings(ui, view, &db.properties),
                                SettingsPanel::Visibility => {
                                    page_icons(ui, view);
                                    ui.separator();
                                    visible_properties(ui, view, &db.properties);
                                }
                                SettingsPanel::Filters => filters(ui, view, &db.properties),
                                SettingsPanel::Sort => sorts(ui, view, &db.properties),
                                _ => unreachable!(),
                            }
                        }
                    });
                });
        });
    // Only popups opened inside this dropdown can keep it alive. A picker
    // in another pane shares the context but has its own owner.
    panel.child_open = (child_open || !popup_before) && egui::Popup::is_any_open(ctx);
    // Let a child popup handle its own selection and the first Escape.
    if child_open
        && (ctx.input(|i| i.key_pressed(egui::Key::Escape))
            || ctx
                .pointer_interact_pos()
                .and_then(|pos| ctx.layer_id_at(pos))
                .is_some_and(|layer| layer.order == egui::Order::Foreground))
    {
        open = true;
    }
    // Selecting a relation target also closes the nested submenu.
    // Keep the parent alive for the new column’s editor.
    open |= panel.reveal_column;
    if open && state.pending.is_some() {
        ctx.data_mut(|data| data.insert_temp(popup_id, state));
    }
    open.then_some(panel)
}

fn tabs(ui: &mut Ui, active: &mut SettingsPanel, embedded: bool) {
    let rect = ui.available_rect_before_wrap();
    let mut line = None;
    let response = ui
        .horizontal(|ui| {
            let wide = ui.available_width() >= 378.0;
            ui.visuals_mut().widgets.hovered.bg_stroke.color = Color32::TRANSPARENT;
            ui.spacing_mut().item_spacing.x = if wide { 7.0 } else { 2.0 };
            ui.spacing_mut().button_padding.x = if wide { 8.0 } else { 5.0 };
            for (tab, label, icon) in [
                (SettingsPanel::View, "View", Icon::Table),
                (SettingsPanel::Filters, "Filters", Icon::Filter),
                (SettingsPanel::Sort, "Sort", Icon::ArrowUpDown),
                (SettingsPanel::Properties, "Properties", Icon::Columns3),
            ] {
                if embedded && tab == SettingsPanel::Properties {
                    continue;
                }
                let selected = *active == tab;
                let color = if selected {
                    theme::palette().accent
                } else {
                    theme::palette().muted
                };
                let glyph = wide.then(|| theme::icon(ui, icon, 15.0).tint(color));
                let response = ui.add(
                    dialog::labeled_button(glyph, RichText::new(label).size(14.0).color(color))
                        .gap(5.0)
                        .min_size(vec2(0.0, 32.0))
                        .frame_when_inactive(false),
                );
                if response.clicked() {
                    *active = tab;
                }
                if selected {
                    line = Some(response.rect.x_range());
                }
            }
        })
        .response;
    let bottom = response.rect.bottom() + 1.0;
    ui.painter().hline(
        rect.x_range(),
        bottom,
        Stroke::new(1.0, theme::palette().line),
    );
    if let Some(range) = line {
        ui.painter().hline(
            range,
            bottom - 0.5,
            Stroke::new(2.0, theme::palette().accent),
        );
    }
    ui.add_space(3.0);
}

pub(super) fn field(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let width = (ui.available_width() * 0.31).min(116.0);
        ui.allocate_ui_with_layout(
            vec2(width, 30.0),
            egui::Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(width);
                ui.add(
                    Label::new(RichText::new(name).size(14.0).color(theme::palette().muted))
                        .truncate(),
                )
                .on_hover_text(name);
            },
        );
        content(ui);
    });
}

fn property_picker(
    ui: &mut Ui,
    name: &str,
    kind: PropertyKind,
    value: &mut Option<Id>,
    properties: &[Property],
    optional: bool,
    except: Option<Id>,
) {
    field(ui, name, |ui| {
        let current = *value;
        let selected = properties.iter().find(|p| Some(p.id) == current);
        let empty = if optional { "None" } else { "Choose property" };
        let text = selected.map_or_else(|| empty.to_owned(), property_name);
        let icon = theme::icon(
            ui,
            selected.map_or_else(|| kind_icon(kind), property_icon),
            16.0,
        )
        .tint(theme::palette().muted);
        menu::combo(("view-property", name))
            .width(ui.available_width())
            .truncate()
            .selected_text((icon, text))
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                if optional {
                    menu::choose(ui, value, None, "None");
                }
                for p in properties.iter().filter(|p| {
                    p.kind == kind && Some(p.id) != except && (!p.archived || Some(p.id) == current)
                }) {
                    menu::choose(ui, value, Some(p.id), property_name(p));
                }
            })
            .response
            .accessible_name(name);
    });
}

fn view_settings(ui: &mut Ui, view: &mut View, properties: &[Property]) {
    field(ui, "View name", |ui| {
        let name = ui
            .add(TextEdit::singleline(&mut view.name).desired_width(f32::INFINITY))
            .accessible_name("View name");
        crate::editor::block_field(&name);
    });
    ui.add_space(2.0);
    field(ui, "Layout", |ui| {
        menu::combo("database-layout")
            .width(ui.available_width())
            .selected_text((
                theme::icon(ui, view_icon(view.layout), 16.0).tint(theme::palette().muted),
                view.layout.label(),
            ))
            .show_ui(ui, |ui| {
                menu::prepare_combo(ui);
                for layout in Layout::ALL {
                    let content = (
                        theme::icon(ui, view_icon(layout), 16.0).tint(theme::palette().muted),
                        layout.label(),
                    );
                    if menu::option(ui, view.layout == layout, content, layout.label()).clicked() {
                        if view.layout != layout {
                            let defaults =
                                crate::database::visual::Visual::for_layout(layout, properties);
                            if layout == Layout::Pivot
                                && view.visual.pivot_rows.is_none()
                                && view.visual.pivot_columns.is_none()
                            {
                                view.visual.pivot_rows = defaults.pivot_rows;
                                view.visual.pivot_columns = defaults.pivot_columns;
                            }
                            if layout == Layout::Heatmap && view.visual.axis_date.is_none() {
                                view.visual.axis_date = defaults.axis_date;
                            }
                        }
                        view.layout = layout;
                        ui.close();
                    }
                }
            })
            .response
            .accessible_name("View layout");
    });
    if matches!(view.layout, Layout::Calendar | Layout::Timeline) {
        property_picker(
            ui,
            "Date property",
            PropertyKind::Date,
            &mut view.calendar_by,
            properties,
            false,
            None,
        );
        if view.calendar_by.is_none()
            && !properties
                .iter()
                .any(|p| p.kind == PropertyKind::Date && !p.archived)
        {
            ui.weak("Add a Date property in Properties to schedule records.");
        }
    }
    let can_group = view.group_by.is_some()
        || properties
            .iter()
            .any(|p| p.kind == PropertyKind::Select && !p.archived);
    if matches!(view.layout, Layout::Table | Layout::List)
        && (can_group || view.section_by.is_some())
    {
        property_picker(
            ui,
            "Group by",
            PropertyKind::Select,
            &mut view.section_by,
            properties,
            true,
            None,
        );
    } else if view.layout == Layout::Board {
        property_picker(
            ui,
            "Group by",
            PropertyKind::Select,
            &mut view.group_by,
            properties,
            false,
            None,
        );
        if view.subgroup_by == view.group_by {
            view.subgroup_by = None;
        }
        if view.group_by.is_some()
            && (view.subgroup_by.is_some()
                || properties.iter().any(|p| {
                    p.kind == PropertyKind::Select && !p.archived && Some(p.id) != view.group_by
                }))
        {
            property_picker(
                ui,
                "Subgroup by",
                PropertyKind::Select,
                &mut view.subgroup_by,
                properties,
                true,
                view.group_by,
            );
        }
        if !can_group {
            ui.weak("Add a Select property in Properties to group records.");
        }
    } else if matches!(view.layout, Layout::Calendar | Layout::Timeline) && can_group {
        property_picker(
            ui,
            "Color by",
            PropertyKind::Select,
            &mut view.group_by,
            properties,
            true,
            None,
        );
    }

    additional_views::settings(ui, view, properties);
    page_icons(ui, view);
    if matches!(view.layout, Layout::Table | Layout::List) {
        ui.separator();
        formatting::settings(ui, view, properties);
    }
    ui.add_space(2.0);
    ui.separator();
    visible_properties(ui, view, properties);
}

fn visible_properties(ui: &mut Ui, view: &mut View, properties: &[Property]) {
    dialog::section(ui, "Visible properties");
    let mut reordered = None;
    let mut toggle = None;
    let visible: Vec<_> = view
        .columns
        .iter()
        .enumerate()
        .filter_map(|(index, id)| {
            properties
                .iter()
                .find(|p| p.id == *id && !p.archived)
                .map(|p| (index, p))
        })
        .collect();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (pos, &(idx, property)) in visible.iter().enumerate() {
            property_row(ui, property, true, &mut toggle, |ui| {
                if dialog::touch_icon_button(
                    ui,
                    Icon::ArrowDown,
                    "Move later",
                    pos + 1 < visible.len(),
                )
                .clicked()
                {
                    reordered = Some((idx, visible[pos + 1].0));
                }
                if dialog::touch_icon_button(ui, Icon::ArrowUp, "Move earlier", pos > 0).clicked() {
                    reordered = Some((idx, visible[pos - 1].0));
                }
            });
        }
        for p in properties
            .iter()
            .filter(|p| !p.archived && !view.columns.contains(&p.id))
        {
            property_row(ui, p, false, &mut toggle, |_| {});
        }
    });
    if let Some((a, b)) = reordered {
        view.columns.swap(a, b);
    }
    if let Some(id) = toggle
        && !view.hide_column(id)
    {
        view.columns.push(id);
    }
}

pub(super) use crate::dialog::switch;

fn property_row(
    ui: &mut Ui,
    property: &Property,
    visible: bool,
    toggle: &mut Option<Id>,
    controls: impl FnOnce(&mut Ui),
) {
    ui.push_id(property.id, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 4.0;
            let controls_width = if theme::touch(ui.ctx()) { 140. } else { 112. };
            let width = (ui.available_width() - controls_width).max(70.0);
            if ui
                .add(
                    Button::new((
                        theme::icon(ui, property_icon(property), 16.0).tint(theme::palette().muted),
                        RichText::new(&property.name).size(14.5),
                        Atom::grow(),
                    ))
                    .frame_when_inactive(false)
                    .min_size(vec2(width, 30.0))
                    .gap(8.0)
                    .truncate(),
                )
                .on_hover_text(&property.name)
                .clicked()
            {
                *toggle = Some(property.id);
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if switch(ui, &property.name, visible).clicked() {
                    *toggle = Some(property.id);
                }
                ui.add_space(5.0);
                ui.spacing_mut().item_spacing.x = 1.0;
                controls(ui);
            });
        });
    });
}

fn pick_field(ui: &mut Ui, properties: &[Property], title: &str) -> Option<Field> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut choice = |field, glyph, name: &str| {
            let response = ui.add(
                Button::new((
                    theme::icon(ui, glyph, 16.0).tint(theme::palette().muted),
                    RichText::new(name).size(14.5),
                    Atom::grow(),
                ))
                .min_size(vec2(ui.available_width(), 30.0))
                .gap(8.0)
                .truncate()
                .frame_when_inactive(false),
            );
            if response.clicked() {
                picked = Some(field);
            }
        };
        choice(Field::Title, Icon::FileText, title);
        for p in properties.iter().filter(|p| !p.archived) {
            choice(Field::Property(p.id), property_icon(p), &p.name);
        }
    });
    picked
}

pub(super) fn add_rule(
    ui: &mut Ui,
    name: &str,
    properties: &[Property],
    title: &str,
) -> Option<Field> {
    let mut picked = None;
    menu::trigger(add_button(ui, name)).ui(ui, |ui| {
        ui.set_width(204.0);
        ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
            picked = pick_field(ui, properties, title);
            if picked.is_some() {
                ui.close();
            }
        });
    });
    picked
}

fn add_button(ui: &Ui, name: &str) -> Button<'static> {
    Button::new((
        theme::icon(ui, Icon::Plus, 16.0).tint(theme::palette().accent),
        RichText::new(name).color(theme::palette().accent),
    ))
    .gap(7.0)
    .frame_when_inactive(false)
}

fn sorts(ui: &mut Ui, view: &mut View, properties: &[Property]) {
    let title = title_label(view).to_owned();
    if view.layout == Layout::Board && view.group_by.is_some() {
        dialog::section(ui, "Card order");
        let mut manual = view.manual_order();
        dialog::segmented(
            ui,
            &mut manual,
            &[
                (true, "Manual", Some(Icon::GripVertical)),
                (false, "Sort rules", Some(Icon::ArrowUpDown)),
            ],
        );
        view.set_manual_order(manual);
        if manual {
            ui.label(
                RichText::new("Drag cards to arrange them. Your sort rules are saved.")
                    .color(theme::palette().muted)
                    .size(14.0),
            );
            return;
        }
        ui.separator();
    }
    dialog::section(ui, "Sort by");
    if view.sorts.is_empty() {
        if let Some(field) = pick_field(ui, properties, &title) {
            view.sorts.push(Sort {
                field,
                descending: false,
            });
        }
        return;
    }
    let mut remove = None;
    for (i, sort) in view.sorts.iter_mut().enumerate() {
        ui.push_id(("sort", i), |ui| {
            ui.horizontal(|ui| {
                let remove_size = if theme::touch(ui.ctx()) {
                    dialog::TOUCH_SIZE
                } else {
                    dialog::ICON_BUTTON_SIZE
                };
                let width =
                    (ui.available_width() - remove_size - 2.0 * ui.spacing().item_spacing.x) * 0.5;
                field_selector(ui, &mut sort.field, &title, properties, width);
                menu::combo("direction")
                    .width(width)
                    .truncate()
                    .selected_text(if sort.descending {
                        "Descending"
                    } else {
                        "Ascending"
                    })
                    .show_ui(ui, |ui| {
                        menu::prepare_combo(ui);
                        menu::choose(ui, &mut sort.descending, false, "Ascending");
                        menu::choose(ui, &mut sort.descending, true, "Descending");
                    });
                if dialog::touch_icon_button(ui, Icon::X, "Remove sort", true).clicked() {
                    remove = Some(i);
                }
            })
        });
    }
    if let Some(i) = remove {
        view.sorts.remove(i);
    }
    if let Some(field) = add_rule(ui, "Add sort", properties, &title) {
        view.sorts.push(Sort {
            field,
            descending: false,
        });
    }
}

pub(super) fn property_name(property: &Property) -> String {
    if property.archived {
        format!("{} (archived)", property.name)
    } else {
        property.name.clone()
    }
}

fn field_selector(
    ui: &mut Ui,
    field: &mut Field,
    title: &str,
    properties: &[Property],
    width: f32,
) -> bool {
    let old = *field;
    let name = match *field {
        Field::Title => title.into(),
        Field::Property(id) => properties
            .iter()
            .find(|p| p.id == id)
            .map_or_else(|| "Missing property".into(), property_name),
    };
    menu::combo("field")
        .width(width)
        .truncate()
        .selected_text(name)
        .show_ui(ui, |ui| {
            menu::prepare_combo(ui);
            menu::choose(ui, field, Field::Title, title);
            for p in properties.iter().filter(|p| !p.archived) {
                menu::choose(ui, field, Field::Property(p.id), &p.name);
            }
        });
    old != *field
}

fn database_name(db: &Collection) -> &str {
    if db.name.trim().is_empty() {
        "Untitled database"
    } else {
        &db.name
    }
}

fn next_property_name(db: &Collection, base: &str) -> String {
    let mut name = base.to_owned();
    let mut suffix = 1;
    while db.properties.iter().any(|p| p.name == name) {
        suffix += 1;
        name = format!("{base} {suffix}");
    }
    name
}

fn database_names(workspace: &Workspace) -> BTreeMap<Id, String> {
    workspace
        .collections
        .iter()
        .filter(|(id, _)| !workspace.is_hidden(**id))
        .map(|(&id, db)| (id, database_name(db).to_owned()))
        .collect()
}

#[test]
fn trash_excludes_databases_from_relation_and_rollup_menus() {
    let mut workspace = Workspace::default();
    let db = Collection::new("Receipts");
    let id = db.id;
    workspace.collections.insert(id, db);
    workspace.library.trashed_databases.insert(id);
    assert!(!database_names(&workspace).contains_key(&id));
    assert!(!property_catalog(&workspace).contains_key(&id));
    workspace.restore_item(id);
    assert!(database_names(&workspace).contains_key(&id));
    assert!(property_catalog(&workspace).contains_key(&id));
}

fn property_catalog(workspace: &Workspace) -> BTreeMap<Id, Vec<Property>> {
    workspace
        .collections
        .iter()
        .filter(|(id, _)| !workspace.is_hidden(**id))
        .map(|(&id, db)| (id, db.properties.clone()))
        .collect()
}

fn show_properties(
    ui: &mut Ui,
    workspace: &mut Workspace,
    collection: Id,
    state: &mut PropertyForm,
) {
    let databases = database_names(workspace);
    let db = workspace.collections.get_mut(&collection).unwrap();
    let key = ui.make_persistent_id("editing-property");
    let mut editing = ui.data(|data| data.get_temp::<Id>(key));
    ui.horizontal(|ui| {
        dialog::section(
            ui,
            if ui.available_width() < 300. {
                "Properties"
            } else {
                "Database properties"
            },
        );
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            menu::trigger(add_button(ui, "Add property")).ui(ui, |ui| {
                menu::bounded(ui, |ui| {
                    if let Some(id) = add_property_options(ui, db, &databases) {
                        editing = Some(id);
                        state.pending = None;
                        ui.close();
                    }
                });
            });
        });
    });
    let properties: Vec<_> = db
        .properties
        .iter()
        .filter(|p| !p.archived)
        .map(|p| p.id)
        .collect();
    for id in properties {
        ui.push_id(id, |ui| {
            let p = workspace.collections[&collection].property(id).unwrap();
            let expanded = editing == Some(id);
            let glyph = if expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let header = ui.add(
                Button::new((
                    theme::icon(ui, property_icon(p), 16.0).tint(theme::palette().muted),
                    RichText::new(&p.name).size(14.5),
                ))
                .right_text((
                    RichText::new(p.kind.label())
                        .size(13.0)
                        .color(theme::palette().muted),
                    theme::icon(ui, glyph, 15.0).tint(theme::palette().muted),
                ))
                .min_size(vec2(ui.available_width(), 31.0))
                .frame_when_inactive(expanded)
                .selected(expanded)
                .gap(8.0)
                .truncate(),
            );
            if header.clicked() {
                editing = (!expanded).then_some(id);
                state.pending = None;
            } else if expanded {
                if edit_property(ui, workspace, collection, id, None, state) {
                    editing = None;
                }
                ui.separator();
            }
        });
    }
    ui.data_mut(|data| {
        if let Some(id) = editing {
            data.insert_temp(key, id);
        } else {
            data.remove::<Id>(key);
        }
    });
    let db = workspace.collections.get_mut(&collection).unwrap();
    if db.properties.iter().any(|p| p.archived) {
        ui.collapsing("Archived properties", |ui| {
            ui.weak("Archived properties keep their values and saved filters.");
            for p in db.properties.iter_mut().filter(|p| p.archived) {
                ui.horizontal(|ui| {
                    ui.label(&p.name);
                    if ui.small_button("Restore").clicked() {
                        p.archived = false;
                    }
                });
            }
        });
    }
}

#[derive(Clone, Copy, PartialEq)]
struct TypeChoice {
    kind: PropertyKind,
    target: Option<Id>,
}

fn type_options(
    ui: &mut Ui,
    collection: Id,
    databases: &BTreeMap<Id, String>,
) -> Option<TypeChoice> {
    let mut picked = None;
    menu::prepare(ui);
    for kind in PropertyKind::ALL {
        if kind == PropertyKind::Relation {
            menu::submenu(ui, Icon::Link, kind.label(), |ui| {
                let mut targets: Vec<_> = databases.iter().collect();
                targets.sort_by_cached_key(|(_, name)| name.to_lowercase());
                ScrollArea::vertical().max_height(230.0).show(ui, |ui| {
                    for (&target, name) in targets {
                        let label = if target == collection {
                            format!("{name} (this database)")
                        } else {
                            name.clone()
                        };
                        if menu::action(ui, Icon::Table, &label).clicked() {
                            picked = Some(TypeChoice {
                                kind,
                                target: Some(target),
                            });
                            ui.close();
                        }
                    }
                });
            });
        } else if menu::action(ui, kind_icon(kind), kind.label()).clicked() {
            picked = Some(TypeChoice { kind, target: None });
        }
    }
    picked
}

fn add_property_options(
    ui: &mut Ui,
    db: &mut Collection,
    names: &BTreeMap<Id, String>,
) -> Option<Id> {
    let TypeChoice { kind, target } = type_options(ui, db.id, names)?;
    if let Some(id) = target {
        return Some(db.add_relation(next_property_name(db, &names[&id]), id));
    }
    let id = db.add_property(next_property_name(db, kind.label()), kind);
    if matches!(kind, PropertyKind::Select | PropertyKind::MultiSelect) {
        db.properties
            .last_mut()
            .unwrap()
            .options
            .push(Choice::new("Option 1"));
    }
    Some(id)
}

#[derive(Clone, Copy)]
enum Change {
    Delete,
    Convert(TypeChoice),
}

impl Change {
    fn apply(
        self,
        workspace: &mut Workspace,
        collection: Id,
        property: Id,
    ) -> anyhow::Result<usize> {
        match self {
            Self::Delete => {
                workspace.delete_property(collection, property)?;
                Ok(0)
            }
            Self::Convert(choice) => {
                workspace.change_property_type(collection, property, choice.kind, choice.target)
            }
        }
    }
}

#[derive(Clone)]
struct Pending {
    property: Id,
    change: Change,
    preview: Result<usize, String>,
}

#[derive(Clone, Default)]
struct PropertyForm {
    pending: Option<Pending>,
}

impl PropertyForm {
    fn request(&mut self, workspace: &Workspace, collection: Id, property: Id, change: Change) {
        // Preview the exact conversion once, including dependent formulas and
        // rollups in other databases. Nothing is written until confirmation.
        let preview = change
            .apply(&mut workspace.clone(), collection, property)
            .map_err(|err| err.to_string());
        self.pending = Some(Pending {
            property,
            change,
            preview,
        });
    }

    fn confirm(
        &mut self,
        ui: &mut Ui,
        workspace: &mut Workspace,
        collection: Id,
        property: Id,
    ) -> bool {
        let mut pending = self.pending.take().unwrap();
        let p = workspace.collections[&collection]
            .property(property)
            .unwrap();
        let deleting = matches!(pending.change, Change::Delete);
        let prompt = match pending.change {
            Change::Delete => format!("Delete “{}”?", p.name),
            Change::Convert(choice) => {
                let target = choice.target.map_or_else(
                    || choice.kind.label().to_owned(),
                    |id| {
                        format!(
                            "a relation to “{}”",
                            workspace
                                .collections
                                .get(&id)
                                .map_or("Missing database", database_name)
                        )
                    },
                );
                format!("Change “{}” to {target}?", p.name)
            }
        };
        dialog::section(ui, &prompt);
        if let Err(error) = &pending.preview {
            ui.colored_label(theme::palette().danger, error);
            if !ui.button("Back").clicked() {
                self.pending = Some(pending);
            }
            return false;
        }
        if p.inverse.is_some() {
            ui.label("The reverse property will keep its values and become independent.");
        }
        if deleting {
            ui.label(
                "This removes the column from all views and deletes its values from every record.",
            );
        } else {
            ui.label("This changes all records and removes incompatible filters, summaries and grouping settings.");
            if p.kind.is_computed() {
                ui.label("The current calculation will be removed.");
            }
            if let Ok(count) = pending.preview
                && count > 0
            {
                let noun = if count == 1 { "value" } else { "values" };
                ui.colored_label(
                    theme::palette().danger,
                    format!("{count} {noun} cannot be converted and will be cleared."),
                );
            }
        }
        let (apply, cancel) = ui
            .horizontal(|ui| {
                let apply = if deleting {
                    dialog::danger(ui, "Delete column")
                } else {
                    dialog::primary(ui, "Change type")
                };
                (apply.clicked(), ui.button("Cancel").clicked())
            })
            .inner;
        if apply {
            match pending.change.apply(workspace, collection, property) {
                Ok(_) => return deleting,
                Err(err) => pending.preview = Err(err.to_string()),
            }
        }
        if !cancel {
            self.pending = Some(pending);
        }
        false
    }
}
