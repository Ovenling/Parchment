//! winit 0.30 reports native file drops on X11 only. On Wayland we listen on
//! egui's existing clipboard data device and provide a surface-local position.
use std::path::PathBuf;

use eframe::egui::{Context, Pos2};

#[derive(Default)]
pub(crate) struct WaylandDrop {
    #[cfg(target_os = "linux")]
    pending: Option<linux::Shared>,
}

impl WaylandDrop {
    /// None means idle. An empty path list is hover feedback. Completed drops
    /// are delivered once, even when egui puts several passes in one frame.
    pub(crate) fn update(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
    ) -> Option<(Pos2, Vec<PathBuf>)> {
        #[cfg(target_os = "linux")]
        {
            let shared = self
                .pending
                .get_or_insert_with(|| linux::listen(ctx, frame));
            let mut pending = shared.lock().ok()?;
            let (point, paths) = pending.next()?;
            drop(pending);
            // Wayland has already accounted for monitor scaling.
            Some((point / ctx.zoom_factor(), paths))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (ctx, frame);
            None
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        ffi::OsString,
        os::unix::ffi::OsStringExt,
        sync::{Arc, Mutex},
    };

    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use smithay_clipboard::FileDrag;

    use super::*;

    pub(super) type Shared = Arc<Mutex<Pending>>;

    #[derive(Default)]
    pub(super) struct Pending {
        hover: Option<Pos2>,
        dropped: Option<(Pos2, Vec<PathBuf>)>,
    }

    impl Pending {
        fn receive(&mut self, event: FileDrag<'_>) -> bool {
            match event {
                FileDrag::Hover(x, y) => self.hover = Some(Pos2::new(x as f32, y as f32)),
                FileDrag::Leave => self.hover = None,
                FileDrag::Drop(x, y, bytes) => {
                    self.hover = None;
                    let paths: Vec<_> = bytes
                        .split(|&b| b == b'\n')
                        .filter_map(|line| local_path(line.strip_suffix(b"\r").unwrap_or(line)))
                        .collect();
                    if paths.is_empty() || self.dropped.is_some() {
                        return false;
                    }
                    self.dropped = Some((Pos2::new(x as f32, y as f32), paths));
                }
            }
            true
        }

        pub(super) fn next(&mut self) -> Option<(Pos2, Vec<PathBuf>)> {
            self.dropped
                .take()
                .or_else(|| self.hover.map(|p| (p, Vec::new())))
        }
    }

    pub(super) fn listen(ctx: &Context, frame: &eframe::Frame) -> Shared {
        let shared = Shared::default();
        let Ok(display) = frame.display_handle() else {
            return shared;
        };
        crate::editor::html::bind(ctx, display.as_raw());
        if let RawDisplayHandle::Wayland(display) = display.as_raw()
            && let Ok(window) = frame.window_handle()
            && let RawWindowHandle::Wayland(window) = window.as_raw()
        {
            let pending = Arc::downgrade(&shared);
            let ctx = ctx.clone();
            smithay_clipboard::set_file_drop_handler(
                display.display.as_ptr(),
                window.surface.as_ptr(),
                move |event| {
                    let Some(pending) = pending.upgrade() else {
                        return false;
                    };
                    let accepted = pending.lock().is_ok_and(|mut p| p.receive(event));
                    ctx.request_repaint();
                    accepted
                },
            );
        }
        shared
    }

    // Decode URI bytes directly so non-UTF-8 Unix filenames survive. Only
    // absolute local file URIs are eligible. Ignore comments and malformed URLs.
    fn local_path(uri: &[u8]) -> Option<PathBuf> {
        let (scheme, mut path) = uri.split_at_checked(5)?;
        if !scheme.eq_ignore_ascii_case(b"file:") {
            return None;
        }
        if let Some(rest) = path.strip_prefix(b"//") {
            let (host, local) = rest.split_at(rest.iter().position(|&b| b == b'/')?);
            if !host.is_empty() && !host.eq_ignore_ascii_case(b"localhost") {
                return None;
            }
            path = local;
        }
        if !path.starts_with(b"/") || path.starts_with(b"//") {
            return None;
        }
        let mut decoded = Vec::with_capacity(path.len());
        let mut bytes = path.iter().copied();
        while let Some(b) = bytes.next() {
            let byte = match b {
                b'%' => {
                    let high = char::from(bytes.next()?).to_digit(16)?;
                    let low = char::from(bytes.next()?).to_digit(16)?;
                    ((high << 4) | low) as u8
                }
                b'?' | b'#' => return None,
                b if b.is_ascii_whitespace() || b.is_ascii_control() => return None,
                b => b,
            };
            if byte == 0 {
                return None;
            }
            decoded.push(byte);
        }
        Some(PathBuf::from(OsString::from_vec(decoded)))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn hover_persists_but_completed_drops_are_delivered_once_at_release() {
            let mut pending = Pending::default();
            pending.receive(FileDrag::Hover(85.0, 65.0));
            for _ in 0..2 {
                assert_eq!(pending.next(), Some((Pos2::new(85.0, 65.0), vec![])));
            }
            pending.receive(FileDrag::Leave);
            assert_eq!(pending.next(), None);
            let bytes = b"# files\r\nfile:///a%20%23%25.png\r\nFILE://localhost/tmp/%FF\n";
            assert!(pending.receive(FileDrag::Drop(90.0, 55.0, bytes)));
            pending.receive(FileDrag::Leave);
            let (position, paths) = pending.next().unwrap();
            assert_eq!(position, Pos2::new(90.0, 55.0));
            assert_eq!(
                paths,
                [
                    PathBuf::from("/a #%.png"),
                    PathBuf::from(OsString::from_vec(b"/tmp/\xff".to_vec())),
                ]
            );
            assert_eq!(pending.next(), None);
        }

        #[test]
        fn rejects_nonlocal_and_invalid_file_offers() {
            let mut pending = Pending::default();
            let invalid = b"https://example.org/a\nfile://host/tmp/x\nfile:relative\nfile:///bad%00\nfile:///x%GG\nfile:///tmp/a?b\n";
            assert!(!pending.receive(FileDrag::Drop(1.0, 1.0, invalid)));
            assert_eq!(pending.next(), None);
        }
    }
}
