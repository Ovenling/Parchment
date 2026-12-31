use parchment_core::{automations, fuzzy};
pub use parchment_core::{database, model, storage};
use parchment_sync as sync;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod android_sync;
pub mod app;
mod attachments;
mod bookmarks;
mod csv_io;
mod database_ui;
mod dialog;
mod editor;
#[cfg_attr(target_os = "android", path = "file_chooser/android.rs")]
#[cfg_attr(windows, path = "file_chooser/windows.rs")]
mod file_chooser;
mod gallery_media;
mod icon_catalog;
mod images;
mod markdown_io;
mod menu;
mod notice;
mod page_icons;
#[cfg(target_os = "linux")]
mod pdf_output;
mod security;
mod shortcuts;
pub mod syntax;
mod theme;
mod twemoji;
mod wayland_drop;
mod widgets;
