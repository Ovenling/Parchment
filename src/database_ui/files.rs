use super::*;
use crate::attachments::{Placement, Request};
use crate::dialog;

fn key() -> egui::Id {
    egui::Id::unique("record-file-request")
}
pub(crate) fn take_file_request(ctx: &egui::Context) -> Option<(Id, Request)> {
    ctx.data_mut(|d| d.remove_temp::<Option<(Id, Request)>>(key()).flatten())
}

pub(super) fn cell(
    ui: &mut Ui,
    value: Option<&Value>,
    width: f32,
    page: Id,
    column: Id,
) -> Option<Option<Value>> {
    picker(ui, value, width, page, Placement::Property(column))
}

pub(super) fn picker(
    ui: &mut Ui,
    value: Option<&Value>,
    width: f32,
    page: Id,
    placement: Placement,
) -> Option<Option<Value>> {
    let files = match value {
        Some(Value::Files(files)) => files.as_slice(),
        _ => &[],
    };
    let add = || Request::Choose(placement, false);
    let send = |ui: &Ui, request| ui.data_mut(|d| d.insert_temp(key(), Some((page, request))));
    let label = match files {
        [] => "Add file".to_owned(),
        [file] => file.name.clone(),
        [first, rest @ ..] => format!("+{}  {}", rest.len(), first.name),
    };
    let icon = if files.is_empty() {
        Icon::Plus
    } else {
        Icon::Glyph("paperclip")
    };
    let trigger = ui
        .add_sized(
            [width, 27.0],
            Button::new((
                theme::icon(ui, icon, 14.0).tint(theme::palette().muted),
                RichText::new(&label).size(13.5),
                Atom::grow(),
            ))
            .frame_when_inactive(false)
            .truncate(),
        )
        .on_hover_text(&label);
    if files.is_empty() {
        if trigger.clicked() {
            send(ui, add());
        }
        return None;
    }
    let mut remove = None;
    egui::Popup::menu(&trigger)
        .style(menu::style)
        .gap(4.0)
        .show(|ui| {
            ui.set_width(288.0);
            ScrollArea::vertical().max_height(250.0).show(ui, |ui| {
                for (index, file) in files.iter().enumerate() {
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            let name = Button::new((
                                theme::icon(ui, Icon::FileText, 15.0).tint(theme::palette().muted),
                                file.name.as_str(),
                                Atom::grow(),
                            ))
                            .truncate();
                            if ui
                                .add_sized([208.0, 28.0], name)
                                .on_hover_text(format!(
                                    "{} · {} bytes",
                                    file.name,
                                    file.bytes.len()
                                ))
                                .clicked()
                            {
                                send(ui, Request::Open(file.clone()));
                                ui.close();
                            }
                            if dialog::icon_button(ui, Icon::Download, "Save as…", true).clicked()
                            {
                                send(ui, Request::Save(file.clone()));
                                ui.close();
                            }
                            if dialog::icon_button(ui, Icon::X, "Remove file", true).clicked() {
                                remove = Some(index);
                                ui.close();
                            }
                        });
                    });
                }
            });
            ui.separator();
            if menu::action(ui, Icon::Plus, "Add file").clicked() {
                send(ui, add());
                ui.close();
            }
        });
    remove.map(|index| {
        let mut remaining = files.to_vec();
        remaining.remove(index);
        (!remaining.is_empty()).then_some(Value::Files(remaining))
    })
}
