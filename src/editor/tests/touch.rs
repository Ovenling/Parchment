//! Reproduce winit's touch stream, including PointerGone in the release frame.
use super::*;
use egui::{Pos2, TouchPhase, pos2};

fn events(pos: Pos2, phase: TouchPhase) -> Vec<Event> {
    let mut events = vec![Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    }];
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    match phase {
        TouchPhase::Start => events.extend([Event::PointerMoved(pos), button(true)]),
        TouchPhase::Move => events.push(Event::PointerMoved(pos)),
        TouchPhase::End => events.extend([button(false), Event::PointerGone]),
        TouchPhase::Cancel => events.push(Event::PointerGone),
    }
    events
}

struct Phone {
    ctx: egui::Context,
    page: Page,
    editor: Editor,
    offset: f32,
}

impl Phone {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::configure(&ctx);
        Self {
            ctx,
            page: Page::new("Touch"),
            editor: Editor::default(),
            offset: 0.,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 568.))),
                events,
                ..Default::default()
            },
            |ui| {
                let area = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.editor.show(ui, &mut self.page, &[], false, |_, _| {});
                        ui.add_space(60.);
                    });
                self.offset = area.state.clamped_offset().y;
                assert!(area.content_size.x <= 321., "{:?}", area.content_size);
            },
        )
    }

    fn step(&mut self, events: Vec<Event>) {
        self.frame(events).drop_without_applying_deltas();
    }

    fn tap(&mut self, label: &str) {
        self.step(vec![]);
        let output = self.frame(vec![]);
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, n)| (n.label() == Some(label)).then(|| n.bounds()).flatten())
            .unwrap_or_else(|| panic!("Missing {label}"));
        assert!(
            bounds.x0 >= 0. && bounds.x1 <= 320. && bounds.y1 <= 568.,
            "{label} {bounds:?}"
        );
        let pos = pos2(
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        );
        output.drop_without_applying_deltas();
        self.step(events(pos, TouchPhase::Start));
        self.step(events(pos, TouchPhase::End));
    }
}

#[test]
fn tap_then_format_and_add_a_block_without_a_slash() {
    let mut phone = Phone::new();
    phone.step(vec![]);
    let pos = pos2(68., 15.);
    phone.step(events(pos, TouchPhase::Start));
    assert!(phone.editor.selection.is_none());
    phone.step(events(pos, TouchPhase::End));
    assert_eq!(phone.editor.selection.unwrap().focus.offset, 0);
    phone.tap("Bold");
    phone.step(vec![Event::Text("Résumé".into())]);
    assert!(phone.page.blocks[0].text.marks_at(1).bold);
    phone.tap("Add block");
    phone.step(vec![]);
    phone.step(vec![Event::Text("h3".into())]);
    phone.step(vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(phone.page.blocks.len(), 2);
    assert_eq!(phone.page.blocks[0].kind, BlockKind::Paragraph);
    assert_eq!(phone.page.blocks[0].text.plain(), "Résumé");
    assert_eq!(phone.page.blocks[1].kind, BlockKind::Heading3);
    phone.tap("Finish editing");
    assert!(phone.editor.selection.is_none());
}

#[test]
fn swiping_over_text_and_block_actions_scrolls_without_selecting_or_dragging() {
    for x in [16., 96.] {
        let mut phone = Phone::new();
        phone.page.blocks = (0..30)
            .map(|i| {
                let mut block = Block::of(BlockKind::Paragraph);
                block.text = RichText::from_plain(format!("Row {i}"));
                block
            })
            .collect();
        let before = phone.page.clone();
        // Establish the touch device so ScrollArea registers its drag target.
        let outside = pos2(-50., -50.);
        phone.step(events(outside, TouchPhase::Start));
        phone.step(events(outside, TouchPhase::End));
        phone.step(vec![]);
        phone.step(events(pos2(x, 15. + 8. * 39.), TouchPhase::Start));
        for y in [300., 240., 180.] {
            phone.step(events(pos2(x, y), TouchPhase::Move));
            assert!(!phone.editor.dragging);
            assert!(phone.editor.selection.is_none());
            assert!(!egui::DragAndDrop::has_any_payload(&phone.ctx));
        }
        phone.step(events(pos2(x, 180.), TouchPhase::End));
        assert!(phone.offset > 40., "Swipe at x={x} moved {}", phone.offset);
        assert!(phone.editor.selection.is_none());
        assert_eq!(phone.page, before);
    }
}

#[test]
fn long_touch_selects_one_word_and_copy_does_not_unlock_a_locked_page() {
    let mut phone = Phone::new();
    phone.page.locked = true;
    phone.page.blocks[0].text = RichText::from_plain("Parchment notes");
    phone.step(vec![]);
    let pos = pos2(20., 16.);
    phone.step(events(pos, TouchPhase::Start));
    for _ in 0..60 {
        phone.step(vec![]);
    }
    phone.step(events(pos, TouchPhase::End));
    assert_eq!(
        edit::clipboard_text(&phone.editor.copy_blocks(&phone.page)),
        "Parchment"
    );
    let output = phone.frame(vec![]);
    let end = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Circle(circle)
                if circle.fill == theme::palette().accent && circle.center.x > 40. =>
            {
                Some(circle.center)
            }
            _ => None,
        })
        .expect("end handle");
    output.drop_without_applying_deltas();
    phone.step(events(end, TouchPhase::Start));
    let target = pos2(209., end.y);
    phone.step(events(target, TouchPhase::Move));
    phone.step(events(target, TouchPhase::End));
    assert_eq!(
        edit::clipboard_text(&phone.editor.copy_blocks(&phone.page)),
        "Parchment notes"
    );
    phone.tap("Copy");
    assert!(phone.page.locked);
    assert_eq!(phone.page.blocks[0].text.plain(), "Parchment notes");
}
