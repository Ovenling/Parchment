//! Translate the final egui pass into Android keyboard requests.
use eframe::egui::{Context, IMEPurpose, Id, output::IMEOutput};

#[derive(Default)]
pub(in crate::app) struct Keyboard {
    mode: Option<&'static str>,
    owner: Option<Id>,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) enum Request {
    Set(&'static str),
    Reopen,
}

impl Keyboard {
    pub(in crate::app) fn update(
        &mut self,
        ctx: &Context,
        ime: Option<&IMEOutput>,
    ) -> Option<Request> {
        let pin = ctx
            .data_mut(|d| d.remove_temp::<bool>(Id::unique("android-pin-input")))
            .unwrap_or(false);
        if ctx.will_discard() {
            return None;
        }
        let focused = ctx.memory(|m| m.focused());
        // Resizing for the keyboard can temporarily clip a focused text field
        // while a centered dialog still has the previous frame's height. egui
        // omits IME output for clipped fields. Hiding the keyboard immediately
        // would resize the dialog back and start a show/hide loop. Allow one
        // more pass only if the same field still owns focus.
        if ime.is_none() && self.owner.take().is_some_and(|id| Some(id) == focused) {
            ctx.request_repaint();
            return None;
        }
        self.owner = ime.and(focused);
        let next = ime.map(|i| match i.purpose {
            _ if pin => "pin",
            IMEPurpose::Password => "password",
            _ => "text",
        });
        if self.mode != next || ime.is_some_and(|i| i.should_interrupt_composition) {
            self.mode = next;
            return Some(Request::Set(next.unwrap_or("hide")));
        }
        let tapped = ime.is_some_and(|i| {
            ctx.input(|input| {
                input.pointer.any_click()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|pos| i.rect.contains(pos))
            })
        });
        tapped.then_some(Request::Reopen)
    }
}
