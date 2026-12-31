//! The QR is computed locally from editable settings. Only the source images
//! are attachments. Preview textures and generated PNGs never enter SQLite.
use super::{Attachment, Event, FileSlot};
#[cfg(test)]
use parchment_core::widgets::qr::{BLACK, WHITE};
use parchment_core::widgets::qr::{
    Color, Level, MAX_PAYLOAD_BYTES, MAX_WIDTH, Rounding, Shape, State,
};
pub(crate) use render::QrRender;
pub(super) use ui::QrUi;

mod geometry;
mod limits;
mod matrix;
mod preview;
#[cfg(any(target_os = "android", windows, test))]
mod raster;
mod render;
#[cfg(test)]
mod tests;
mod ui;
