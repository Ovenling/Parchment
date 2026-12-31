use eframe::egui::{self, Event as Input, Key, Modifiers, Pos2, RawInput, Rect, Ui, pos2, vec2};
use std::collections::HashMap;

pub(super) fn frame(
    ctx: &egui::Context,
    events: Vec<Input>,
    render: impl FnMut(&mut Ui),
) -> HashMap<String, Rect> {
    let output = ctx.run_ui(
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 900.))),
            ..Default::default()
        },
        render,
    );
    let bounds = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, node)| {
            let b = node.bounds()?;
            let rect = Rect::from_min_max(
                pos2(b.x0 as f32, b.y0 as f32),
                pos2(b.x1 as f32, b.y1 as f32),
            );
            Some((node.label()?.to_owned(), rect))
        })
        .collect();
    output.drop_without_applying_deltas();
    bounds
}

pub(super) fn click(pos: Pos2) -> [Vec<Input>; 2] {
    [true, false].map(|pressed| {
        vec![
            Input::PointerMoved(pos),
            Input::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    })
}

pub(super) fn key(key: Key, modifiers: Modifiers) -> Vec<Input> {
    [true, false]
        .into_iter()
        .map(|pressed| Input::Key {
            key,
            modifiers,
            pressed,
            repeat: false,
            physical_key: None,
        })
        .collect()
}
