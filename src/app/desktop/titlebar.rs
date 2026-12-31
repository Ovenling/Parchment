//! Detect the frame on the current window, including when it goes fullscreen.
use super::Desktop;
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::LazyLock;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xproto::{AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask},
    },
    rust_connection::RustConnection,
};

// Wayland doesn't expose the contents of server-side decorations. Only infer
// a title on Plasma, and never from a generic "decorated" flag on a tiler.
fn plasma(session: &str) -> bool {
    let mut tokens = session
        .split([':', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty());
    tokens.next().is_some_and(|name| {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "kde" | "plasma" | "plasmawayland" | "plasma-wayland"
        )
    })
}

static PLASMA: LazyLock<bool> = LazyLock::new(|| {
    [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ]
    .into_iter()
    .filter_map(|key| std::env::var(key).ok())
    .find(|s| !s.trim().is_empty())
    .is_some_and(|s| plasma(&s))
});

// Some window managers (including KWin on XWayland) set frame extents
// without reparenting, in which case winit reports zero margins. Subscribe
// on our own connection so we don't touch winit's event mask or queue.
pub(super) struct XFrame {
    conn: RustConnection,
    atom: u32,
    window: u32,
    insets: Option<(u32, u32)>,
}

impl XFrame {
    fn watch(window: u32) -> Option<Self> {
        let (conn, _) = x11rb::connect(None).ok()?;
        let atom = conn
            .intern_atom(false, b"_NET_FRAME_EXTENTS")
            .ok()?
            .reply()
            .ok()?
            .atom;
        let attrs = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        conn.change_window_attributes(window, &attrs)
            .ok()?
            .check()
            .ok()?;
        let mut frame = Self {
            conn,
            atom,
            window,
            insets: None,
        };
        frame.insets = frame.read();
        Some(frame)
    }

    fn read(&self) -> Option<(u32, u32)> {
        let reply = self
            .conn
            .get_property(false, self.window, self.atom, AtomEnum::CARDINAL, 0, 4)
            .ok()?
            .reply()
            .ok()?;
        let mut sides = reply.value32()?.skip(2);
        Some((sides.next()?, sides.next()?))
    }

    fn insets(&mut self) -> Option<(u32, u32)> {
        let mut changed = false;
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            changed |= matches!(event, Event::PropertyNotify(e) if e.atom == self.atom);
        }
        if changed {
            self.insets = self.read();
        }
        self.insets
    }
}

fn has_caption(top: f32, bottom: f32) -> bool {
    // Subtract borders and shadows shared by the top and bottom edges.
    top - bottom.max(0.) >= 12.
}

impl Desktop {
    pub(in crate::app) fn update_titlebar(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(window) = frame.winit_window() else {
            return;
        };
        if ctx.input(|i| i.viewport().fullscreen == Some(true)) || !window.is_decorated() {
            self.titled = false;
            return;
        }
        let xid = match frame.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Xlib(h)) => h.window as u32,
            Ok(RawWindowHandle::Xcb(h)) => h.window.get(),
            // Winit's own fallback frame has controls but no app title.
            Ok(RawWindowHandle::Wayland(_)) => {
                self.titled = *PLASMA && window.inner_size() == window.outer_size();
                return;
            }
            _ => return,
        };
        self.x_frame.get_or_init(|| XFrame::watch(xid));
        let insets = self
            .x_frame
            .get_mut()
            .and_then(Option::as_mut)
            .and_then(XFrame::insets);
        self.titled = ctx.input(|i| {
            let v = i.viewport();
            let scale = v.native_pixels_per_point.unwrap_or(1.);
            if let Some((top, bottom)) = insets {
                return has_caption(top as f32 / scale, bottom as f32 / scale);
            }
            v.inner_rect
                .zip(v.outer_rect)
                .is_some_and(|(inner, outer)| {
                    let zoom = i.pixels_per_point / scale;
                    has_caption(
                        (inner.top() - outer.top()) * zoom,
                        (outer.bottom() - inner.bottom()) * zoom,
                    )
                })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_inset_excludes_border_only_frames() {
        assert!(!has_caption(0., 0.));
        assert!(!has_caption(18., 18.));
        assert!(has_caption(36., 0.));
        assert!(has_caption(40., 18.));
    }

    #[test]
    fn wayland_only_assumes_a_caption_for_a_known_desktop() {
        for session in ["KDE", "Plasma", "plasmawayland", "KDE:Plasma"] {
            assert!(plasma(session));
        }
        for session in ["", "GNOME", "Hyprland", "sway", "niri", "Hyprland:KDE"] {
            assert!(!plasma(session));
        }
    }
}
