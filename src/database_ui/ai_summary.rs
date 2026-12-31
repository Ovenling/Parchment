//! Summary cells are snapshots. Reading, filtering and exporting a record use
//! its stored text; only an explicit Generate or Regenerate can start a job.
use super::*;
use crate::app::ai;
use std::time::Duration;

#[derive(Clone, Copy)]
enum Status {
    Ready,
    Queued,
    Summarizing,
    Failed,
}

// Rotate the texture inside the same layout slot in both cell styles. A
// partially visible column can show text while the loader is scrolled away.
fn paint_loader(ui: &Ui, rect: egui::Rect) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let mut image =
        theme::icon(ui, Icon::Glyph("loader-circle"), rect.height()).tint(theme::palette().accent);
    if ui.style().animation_time > 0. {
        let turns = ui.input(|i| i.time.rem_euclid(1.)) as f32;
        image = image.rotate(turns * std::f32::consts::TAU, egui::Vec2::splat(0.5));
        ui.ctx()
            .request_repaint_after(Duration::from_secs_f64(1. / 30.));
    }
    image.paint_at(ui, rect);
}

fn summary_status(ui: &Ui, rect: egui::Rect, status: Status) {
    let slot = egui::Rect::from_center_size(
        rect.right_center() - egui::vec2(10., 0.),
        egui::Vec2::splat(14.),
    );
    let (icon, tint) = match status {
        Status::Summarizing => return paint_loader(ui, slot),
        Status::Queued => (Icon::Glyph("clock"), theme::palette().muted),
        Status::Failed => (
            Icon::Glyph("circle-exclamation-point"),
            theme::palette().danger,
        ),
        Status::Ready => (Icon::ChevronDown, theme::palette().muted),
    };
    theme::icon(ui, icon, 14.).tint(tint).paint_at(ui, slot);
}

fn summary_button(
    ui: &mut Ui,
    size: [f32; 2],
    name: &str,
    status: Status,
    disabled: Option<&'static str>,
) -> egui::Response {
    let fixed = |icon, text, tint: Color32| {
        (
            Atom::from(theme::icon(ui, Icon::Glyph(icon), 15.).tint(tint)),
            text,
            tint,
        )
    };
    let (leading, text, tint) = match (status, disabled) {
        (Status::Queued, _) => fixed("clock", "Queued", theme::palette().muted),
        (Status::Summarizing, _) => (
            Atom::paint(egui::Vec2::splat(15.), |ui, args| {
                paint_loader(ui, args.rect)
            }),
            "Summarizing…",
            theme::palette().accent,
        ),
        (_, Some(reason)) => fixed("sparkles", reason, theme::palette().muted),
        (Status::Failed, None) => fixed("refresh-cw", "Retry", theme::palette().danger),
        (Status::Ready, None) => fixed("sparkles", "Generate", theme::palette().accent),
    };
    let button = Button::new((
        leading,
        RichText::new(text).size(14.).color(tint),
        Atom::grow(),
    ));
    ui.add_sized(size, button.frame_when_inactive(false).gap(6.).truncate())
        .accessible_name(format!("{name} · {text}"))
}

pub(super) fn cell(
    ui: &mut Ui,
    property: &Property,
    value: Option<&Value>,
    width: f32,
    context: RecordCellContext<'_>,
) {
    let page = context.current;
    let column = property.id;
    let summary = match value {
        Some(Value::Text(s)) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    };
    let enabled = ai::enabled(ui.ctx());
    let busy = ai::cell_busy(ui.ctx(), page, column);
    let queued = busy && ai::cell_queued(ui.ctx(), page, column);
    let error = ai::cell_error(ui.ctx(), page, column);
    let status = if queued {
        Status::Queued
    } else if busy {
        Status::Summarizing
    } else if error.is_some() {
        Status::Failed
    } else {
        Status::Ready
    };
    let locked = context.pages.get(&page).is_none_or(|p| p.locked);
    let unavailable = if !enabled {
        Some("Enable AI in Settings to generate summaries.")
    } else if locked {
        Some("Unlock this record to generate a summary.")
    } else {
        None
    };
    let can_run = !busy && unavailable.is_none();
    let run = |ui: &Ui| ai::request_cell(ui.ctx(), context.collection, page, column);
    let height = if theme::touch(ui.ctx()) { 34. } else { 28. };
    let trigger = if let Some(text) = summary {
        // Keep an existing answer in place while generating a replacement.
        let space = (width - wrapping::SUMMARY_GUTTER).max(1.);
        let galley = if property.wrap_text {
            wrapping::galley(ui, property.kind, text, space)
        } else {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.into(),
                egui::FontId::proportional(14.),
                theme::palette().ink,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(space);
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let size = egui::vec2(width, (galley.size().y + 8.).max(height));
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                ui.is_enabled(),
                format!("{} · {text}", property.name),
            )
        });
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, 5, theme::palette().control);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                5,
                Stroke::new(1., theme::palette().accent),
                egui::StrokeKind::Inside,
            );
        }
        let at = rect.left_center() + egui::vec2(3., -galley.size().y / 2.);
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(rect))
            .galley(at, galley, theme::palette().ink);
        summary_status(ui, rect, status);
        response
    } else {
        let disabled = unavailable.map(|_| if locked { "Locked" } else { "AI off" });
        summary_button(ui, [width, height], &property.name, status, disabled)
    }
    .on_hover_cursor(egui::CursorIcon::PointingHand);

    if summary.is_none() && error.is_none() && can_run {
        if trigger.on_hover_text("Summarize this record").clicked() {
            run(ui);
        }
        return;
    }
    if busy && summary.is_none() {
        return;
    }
    let screen = ui.ctx().content_rect().shrink(8.);
    let popup_width = screen.width().clamp(168., 414.);
    let room = (trigger.rect.top() - screen.top()).max(screen.bottom() - trigger.rect.bottom());
    let frame = Frame::popup(ui.style())
        .inner_margin(12)
        .corner_radius(10)
        .fill(theme::palette().surface)
        .stroke(Stroke::new(1., theme::palette().line));
    egui::Popup::menu(&trigger)
        .gap(5.)
        .width(popup_width)
        .frame(frame)
        .style(menu::style)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            crate::dialog::popup_style(ui);
            ui.set_width(popup_width - frame.total_margin().sum().x);
            ui.horizontal(|ui| {
                ui.add(theme::icon(ui, Icon::Glyph("sparkles"), 17.).tint(theme::palette().accent));
                let tool = if theme::touch(ui.ctx()) {
                    crate::dialog::TOUCH_SIZE
                } else {
                    crate::dialog::ICON_BUTTON_SIZE
                };
                let tools = if summary.is_some() { 2. } else { 1. };
                let width =
                    (ui.available_width() - tools * (tool + ui.spacing().item_spacing.x)).max(24.);
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 0.),
                    egui::Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 2.;
                        ui.add(
                            Label::new(RichText::new(&property.name).font(bold(14.5))).truncate(),
                        );
                        if let Some(record) = context.pages.get(&page) {
                            ui.add(
                                Label::new(
                                    RichText::new(record.display_title())
                                        .size(12.5)
                                        .color(theme::palette().muted),
                                )
                                .truncate(),
                            );
                        }
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if crate::dialog::touch_icon_button(ui, Icon::X, "Close summary", true)
                        .clicked()
                    {
                        ui.close();
                    }
                    if let Some(text) = summary
                        && crate::dialog::touch_icon_button(ui, Icon::Copy, "Copy summary", true)
                            .clicked()
                    {
                        ui.ctx().copy_text(text.to_owned());
                        ui.close();
                    }
                });
            });
            ui.separator();
            ScrollArea::vertical()
                .id_salt("summary-body")
                .max_height((room - 146.).clamp(52., 320.))
                .min_scrolled_height(32.)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if let Some(text) = summary {
                        let body = RichText::new(text)
                            .font(egui::FontId::proportional(15.))
                            .color(theme::palette().ink);
                        ui.with_layout(egui::Layout::top_down(Align::Min), |ui| {
                            ui.add(Label::new(body).wrap().selectable(true));
                        });
                    }
                    if let Some(reason) = unavailable {
                        ui.add(
                            Label::new(
                                RichText::new(reason)
                                    .size(13.)
                                    .color(theme::palette().muted),
                            )
                            .wrap(),
                        );
                    } else if let Some(msg) = error
                        && !busy
                    {
                        ui.add(
                            Label::new(RichText::new(msg).size(13.).color(theme::palette().danger))
                                .wrap(),
                        );
                    }
                });
            if !enabled {
                return;
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if queued {
                    ui.weak("Queued");
                } else if busy {
                    ui.spinner();
                    ui.weak("Summarizing…");
                } else if can_run {
                    let action = if summary.is_some() {
                        "Regenerate"
                    } else {
                        "Retry"
                    };
                    if ui
                        .add(
                            Button::new((
                                theme::icon(ui, Icon::RefreshCw, 14.).tint(theme::palette().accent),
                                RichText::new(action).color(theme::palette().accent),
                            ))
                            .gap(5.)
                            .fill(theme::palette().tint),
                        )
                        .accessible_name(action)
                        .clicked()
                    {
                        run(ui);
                        ui.close();
                    }
                }
                ai::column_button(ui, context.collection, column);
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{database::sheet::Sheet, storage::Store};

    #[test]
    fn both_summary_loaders_turn_in_place_only_while_visible_and_running() {
        use egui::{Rect, Shape, pos2, vec2};
        for saved in [false, true] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let frame = |time, status, clipped: bool| {
                let mut bounds = Rect::NOTHING;
                let output = ctx.run_ui(
                    egui::RawInput {
                        time: Some(time),
                        ..Default::default()
                    },
                    |ui| {
                        ui.horizontal(|ui| {
                            if clipped {
                                // The cell is still visible, but neither end is.
                                ui.shrink_clip_rect(Rect::from_min_max(
                                    pos2(60., 0.),
                                    pos2(120., 80.),
                                ));
                            }
                            if saved {
                                bounds = ui
                                    .allocate_exact_size(vec2(188., 28.), egui::Sense::click())
                                    .0;
                                summary_status(ui, bounds, status);
                            } else {
                                bounds =
                                    summary_button(ui, [188., 28.], "Summary", status, None).rect;
                            }
                        });
                    },
                );
                let loader = output.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                        let center = mesh.calc_bounds().center();
                        Some((center, mesh.vertices[0].pos - center))
                    }
                    _ => None,
                });
                let label = output.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Text(text) => Some(text.pos),
                    _ => None,
                });
                let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                output.drop_without_applying_deltas();
                ((bounds, label), loader, delay)
            };
            frame(0., Status::Summarizing, false);
            frame(0.5, Status::Summarizing, false);
            let (layout, initial, delay) = frame(1., Status::Summarizing, false);
            let (later, rotated, _) = frame(1.25, Status::Summarizing, false);
            assert_eq!(layout, later);
            let (a, start) = initial.unwrap();
            let (b, turned) = rotated.unwrap();
            assert!(a.distance(b) < 0.01);
            assert!(start.length() > 9. && (turned + start.rot90()).length() < 0.01);
            assert_eq!(delay, Duration::from_secs_f64(1. / 30.));

            for (time, status, clipped) in [
                (1.5, Status::Summarizing, true),
                (2., Status::Queued, false),
            ] {
                let (_, loader, delay) = frame(time, status, clipped);
                assert!(loader.is_none());
                assert!(delay > Duration::from_millis(34));
            }
        }
    }

    #[test]
    fn summary_popup_has_a_record_heading_and_copies_without_requesting_ai() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ctx.enable_accesskit();
        ai::enable_for_test(&ctx);
        let mut w = Workspace::default();
        let mut db = Collection::new("Books");
        let field = db.add_property("AI summary", PropertyKind::AiSummary);
        let page = db.add_record(&mut w.pages, "The Raven");
        let targets = RelationTargets::from_workspace(&w, db.id);
        let computed = ComputedValues::default();
        let record = RecordCellContext {
            collection: db.id,
            current: page,
            pages: &w.pages,
            targets: &targets,
            computed: &computed,
        };
        let summary = "A short summary saved on this record.";
        let value = Value::Text(summary.to_string());
        let frame = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(360., 620.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| {
                        cell(ui, db.property(field).unwrap(), Some(&value), 196., record)
                    });
                },
            );
            let labels = output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    let bounds = node.bounds()?;
                    Some((
                        node.label().or_else(|| node.value())?.to_string(),
                        egui::pos2(
                            ((bounds.x0 + bounds.x1) / 2.) as f32,
                            ((bounds.y0 + bounds.y1) / 2.) as f32,
                        ),
                    ))
                })
                .collect::<BTreeMap<_, _>>();
            let copied = output
                .platform_output
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(s) if s == summary));
            output.drop_without_applying_deltas();
            (labels, copied)
        };
        let click = |pos| {
            let press = |pressed| {
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]
            };
            frame(press(true));
            frame(press(false)).1
        };
        frame(vec![]);
        click(egui::pos2(40., 17.));
        frame(vec![]);
        frame(vec![]);
        let (labels, _) = frame(vec![]);
        assert!(labels.contains_key("The Raven"), "{labels:?}");
        assert!(labels.contains_key("Regenerate"), "{labels:?}");
        assert!(click(labels["Copy summary"]));
        assert!(!ai::cell_busy(&ctx, page, field));
    }

    #[test]
    fn only_clicking_generate_starts_a_job_for_that_record() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        ai::enable_for_test(&ctx);
        let mut workspace = Workspace::default();
        let mut db = Collection::new("Reading");
        let field = db.add_property("Summary", PropertyKind::AiSummary);
        let page = db.add_record(&mut workspace.pages, "A");
        let other = db.add_record(&mut workspace.pages, "B");
        let targets = RelationTargets::from_workspace(&workspace, db.id);
        let computed = ComputedValues::default();
        let record = RecordCellContext {
            collection: db.id,
            current: page,
            pages: &workspace.pages,
            targets: &targets,
            computed: &computed,
        };
        let pos = egui::pos2(40., 12.);
        let frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| cell(ui, db.property(field).unwrap(), None, 180., record));
                },
            )
            .drop_without_applying_deltas();
        };
        frame(vec![]);
        frame(vec![egui::Event::PointerMoved(pos)]);
        assert!(!ai::cell_busy(&ctx, page, field));
        for pressed in [true, false] {
            frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        assert!(ai::cell_busy(&ctx, page, field));
        assert!(!ai::cell_busy(&ctx, other, field));
        assert!(!db.records[&page].contains_key(&field));
    }

    #[test]
    fn saved_summary_survives_record_edits_and_is_searchable_as_text() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("summaries.sqlite3");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut workspace = empty.clone();
        let mut db = Collection::new("Reading");
        let field = db.add_property("Summary", PropertyKind::AiSummary);
        db.properties.last_mut().unwrap().wrap_text = true;
        let record = db.add_record(&mut workspace.pages, "Field guide");
        let other = db.add_record(&mut workspace.pages, "Atlas");
        let original = "A reference for local plants.";
        db.records
            .get_mut(&record)
            .unwrap()
            .insert(field, Value::Text(original.into()));
        let collection = db.id;
        let mut view = db.views[0].clone();
        assert_eq!(
            settings::filter_kind(db.property(field), &db.properties),
            PropertyKind::Text
        );
        assert!(db.property(field).unwrap().kind.is_read_only());
        view.filters.push(Filter {
            field: Field::Property(field),
            op: Operator::Contains,
            value: Some(Value::Text("local plants".into())),
        });
        db.views[0] = view.clone();
        workspace.collections.insert(collection, db);
        store.save(&empty, &workspace, Some(record))?;
        drop(store);
        let (_, mut loaded, _) = Store::open(&path)?;
        loaded.pages.get_mut(&record).unwrap().title = "Renamed book".into();
        loaded.track_edits(&workspace, chrono::Local::now().naive_local());
        let sheet = Sheet {
            db: collection,
            view: &view,
            rows: &[record],
            fields: &[Field::Property(field)],
        };
        assert_eq!(sheet.copy(&loaded)?, original);
        assert!(sheet.clear(&mut loaded).is_err());
        assert!(sheet.paste(&mut loaded, "Replace", &[record]).is_err());
        let db = &loaded.collections[&collection];
        assert!(db.property(field).unwrap().wrap_text);
        assert!(!db.records[&other].contains_key(&field));
        assert_eq!(
            db.rows(&loaded.pages, &view, &ComputedValues::default()),
            vec![record]
        );
        assert_eq!(db.records[&record][&field], Value::Text(original.into()));
        loaded.validate()
    }
}
