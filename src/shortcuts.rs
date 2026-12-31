//! One list drives the command palette, the shortcut recorder and keyboard dispatch.
use crate::theme::Icon;
use eframe::egui::{self, Key, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Chord {
    #[serde(with = "key_name")]
    key: Key,
    ctrl: bool,
    shift: bool,
    alt: bool,
}

mod key_name {
    use super::Key;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(key: &Key, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(key.name())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Key, D::Error> {
        let name = String::deserialize(deserializer)?;
        Key::from_name(&name).ok_or_else(|| serde::de::Error::custom("Unknown shortcut key"))
    }
}

impl Chord {
    pub fn new(key: Key, mods: Modifiers) -> Self {
        let ctrl = mods.command || mods.ctrl;
        // Keyboards may send Ctrl+=, Ctrl+Shift+= or Ctrl+Plus for zoom.
        let plus = ctrl && !mods.alt && matches!(key, Key::Plus | Key::Equals);
        Self {
            key: if plus { Key::Plus } else { key },
            ctrl,
            shift: mods.shift && !plus,
            alt: mods.alt,
        }
    }

    pub fn label(self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(match self.key {
            Key::ArrowLeft => "Left",
            Key::ArrowRight => "Right",
            Key::Plus => "+",
            key => key.symbol_or_name(),
        });
        parts.join("+")
    }

    fn validate(self, action: Action) -> Result<(), String> {
        let function = (Key::F1..=Key::F12).contains(&self.key);
        if !self.ctrl && !self.alt && !function {
            return Err("Use Ctrl or Alt with a key, or press F1–F12.".into());
        }
        if self.ctrl && self.alt {
            return Err("Ctrl+Alt is reserved for typing with AltGr.".into());
        }
        if matches!(
            self.key,
            Key::Escape
                | Key::Enter
                | Key::Space
                | Key::Insert
                | Key::Delete
                | Key::Backspace
                | Key::Copy
                | Key::Cut
                | Key::Paste
                | Key::BrowserBack
                | Key::BrowserForward
                | Key::Home
                | Key::End
                | Key::ArrowUp
                | Key::ArrowDown
                | Key::PageUp
                | Key::PageDown
        ) || (matches!(self.key, Key::ArrowLeft | Key::ArrowRight) && !self.alt)
            || (self.ctrl && matches!(self.key, Key::A | Key::C | Key::V | Key::X))
            || (self.alt && matches!(self.key, Key::Tab | Key::F4))
        {
            return Err("This combination is reserved for navigation or editing.".into());
        }
        if self == Self::new(Key::D, Modifiers::COMMAND) && !action.editor() {
            return Err("Ctrl+D is used for Fill down in tables.".into());
        }
        Ok(())
    }
}

fn ctrl(key: Key) -> Option<Chord> {
    Some(Chord::new(key, Modifiers::COMMAND))
}
fn shift(key: Key) -> Option<Chord> {
    Some(Chord::new(key, Modifiers::COMMAND | Modifiers::SHIFT))
}
fn alt(key: Key) -> Option<Chord> {
    Some(Chord::new(key, Modifiers::ALT))
}

macro_rules! commands {
    ($($group:literal => { $($(#[$attr:meta])* $id:ident, $name:literal, $icon:expr, $keywords:literal, $shortcut:expr;)+ })+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub(crate) enum Action { $($($(#[$attr])* $id,)+)+ }

        impl Action {
            pub const ALL: &'static [Self] = &[$($($(#[$attr])* Self::$id,)+)+];
            pub fn label(self) -> &'static str {match self { $($($(#[$attr])* Self::$id => $name,)+)+ }}
            pub fn group(self) -> &'static str {match self { $($($(#[$attr])* Self::$id => $group,)+)+ }}
            pub fn icon(self) -> Icon {match self { $($($(#[$attr])* Self::$id => $icon,)+)+ }}
            pub fn keywords(self) -> &'static str {match self { $($($(#[$attr])* Self::$id => $keywords,)+)+ }}
            pub fn default_chord(self) -> Option<Chord> {match self { $($($(#[$attr])* Self::$id => $shortcut,)+)+ }}
        }
    };
}

commands! {
    "Workspace" => {
        Palette, "Command palette", Icon::Glyph("terminal"), "actions run commands", shift(Key::P);
        AiChat, "Open AI chat", Icon::Glyph("sparkles"), "assistant changes mcp", None;
        Search, "Search workspace", Icon::Search, "find saved searches pages records properties pdf filters", ctrl(Key::K);
        WorkspaceReplace, "Find and replace across workspace", Icon::Glyph("replace-all"), "replace all text in pages and records", shift(Key::H);
        Capture, "Quick capture", Icon::Glyph("square-pen"), "inbox write note task", shift(Key::Q);
        Today, "Open today’s note", Icon::Glyph("calendar-days"), "daily note today journal", shift(Key::J);
        Journal, "Daily notes", Icon::Glyph("calendar-range"), "journal templates calendar date", None;
        Tasks, "Tasks & reminders", Icon::Glyph("list-checks"), "dashboard checklist todo snooze due", shift(Key::T);
        NewPage, "New page", Icon::FilePlus, "create note", ctrl(Key::N);
        NewMindMap, "New mind map", Icon::Glyph("git-fork"), "create brainstorm branches", None;
        NewDatabase, "New database", Icon::Table, "create table collection", shift(Key::N);
        Templates, "Browse templates", Icon::Template, "library", None;
        Trash, "Open Trash", Icon::Trash2, "restore deleted", None;
        Sidebar, "Toggle sidebar", Icon::PanelLeft, "show hide navigation", ctrl(Key::Backslash);
        Settings, "Settings", Icon::Settings, "preferences workspace", ctrl(Key::Comma);
        LockWorkspace, "Lock workspace", Icon::Glyph("lock-keyhole"), "security password privacy", shift(Key::L);
        #[cfg(any(target_os = "linux", windows))]
        Appearance, "Appearance", Icon::Glyph("sliders-horizontal"), "font type size spacing width scale writing sidebar block editing", None;
        #[cfg(any(target_os = "linux", windows))]
        ThemeSettings, "Theme", Icon::Glyph("palette"), "themes ambient animations dark light colors", None;
        #[cfg(not(any(target_os = "linux", windows)))]
        Appearance, "Appearance", Icon::Glyph("palette"), "theme font type size spacing width scale", None;
        Shortcuts, "Keyboard shortcuts", Icon::Glyph("keyboard"), "keys configure bindings", None;
        ImportMarkdown, "Import Markdown…", Icon::Glyph("file-input"), "load md note", None;
        ImportCsv, "Import CSV…", Icon::Glyph("table-2"), "load database spreadsheet", None;
        ExportDatabase, "Export database as CSV…", Icon::Table, "save all fields records", None;
        ExportView, "Export current view as CSV…", Icon::Glyph("sheet"), "save filtered records", None;
        Open, "Switch workspace…", Icon::FolderOpen, "open create workspace import", ctrl(Key::O);
        Backup, "Back up workspace…", Icon::Archive, "backup copy", None;
        Restore, "Restore backup…", Icon::ArchiveRestore, "recover workspace", None;
    }
    "Page" => {
        PageHistory, "Page history…", Icon::Glyph("file-clock"), "versions compare restore", None;
        ExportMarkdown, "Export Markdown…", Icon::Glyph("file-output"), "save md page", None;
        ExportPdf, "Export PDF…", Icon::FileText, "save printable document", None;
        Print, "Print page…", Icon::Glyph("printer"), "paper", ctrl(Key::P);
        Find, "Find in page", Icon::Search, "locate text", ctrl(Key::F);
        Replace, "Find and replace", Icon::Glyph("replace"), "change text", ctrl(Key::H);
        Subpage, "Add subpage", Icon::FilePlus, "new child page", None;
        Favorite, "Toggle favorite", Icon::Star, "star pin unstar", None;
        Lock, "Lock or unlock page", Icon::Glyph("lock"), "protect read only edit", None;
        Width, "Toggle full width", Icon::Maximize2, "writing width", None;
        DuplicatePage, "Duplicate page", Icon::CopyPlus, "copy record", None;
        MovePage, "Move page…", Icon::FolderInput, "parent relocate", None;
        FullPage, "Open record as full page", Icon::ExternalLink, "expand inspector", None;
    }
    "Editing" => {
        Undo, "Undo", Icon::Undo, "revert", ctrl(Key::Z);
        Redo, "Redo", Icon::Glyph("redo-2"), "repeat", shift(Key::Z);
        Duplicate, "Duplicate block", Icon::Copy, "copy subtree", ctrl(Key::D);
        MoveBlock, "Move block to page…", Icon::FolderInput, "transfer subtree", None;
        Bold, "Bold", Icon::Bold, "format strong", ctrl(Key::B);
        Italic, "Italic", Icon::Italic, "format emphasis", ctrl(Key::I);
        Underline, "Underline", Icon::Glyph("underline"), "format", ctrl(Key::U);
        Strike, "Strikethrough", Icon::Strikethrough, "format strike", shift(Key::S);
        Code, "Inline code", Icon::Code, "format monospace", ctrl(Key::E);
        Link, "Insert link", Icon::Link, "page URL hyperlink", shift(Key::K);
    }
    "Navigation" => {
        Back, "Go back", Icon::ArrowLeft, "history previous", alt(Key::ArrowLeft);
        Forward, "Go forward", Icon::ArrowRight, "history next", alt(Key::ArrowRight);
        NewTab, "New tab", Icon::Plus, "open", ctrl(Key::T);
        CloseTab, "Close tab", Icon::X, "remove", ctrl(Key::W);
        NextTab, "Next tab", Icon::ChevronRight, "cycle", ctrl(Key::Tab);
        PreviousTab, "Previous tab", Icon::ChevronLeft, "cycle", shift(Key::Tab);
        DuplicateTab, "Duplicate tab", Icon::AppWindow, "copy", None;
        Beside, "Open beside", Icon::Columns2, "split tab", None;
        CloseOthers, "Close other tabs", Icon::Layers, "keep tab", None;
    }
    "Layout" => {
        Single, "Single pane", Icon::AppWindow, "layout focus tab", None;
        Columns, "Side by side", Icon::Columns2, "split vertical two panes", None;
        Rows, "Stacked panes", Icon::Glyph("rows-2"), "split horizontal two panes", None;
        Left, "Large left pane", Icon::PanelLeft, "split three", None;
        Right, "Large right pane", Icon::PanelRight, "split three", None;
        Grid, "Four panes", Icon::LayoutGrid, "split grid", None;
        ZoomIn, "Zoom in", Icon::Glyph("zoom-in"), "interface scale larger", ctrl(Key::Plus);
        ZoomOut, "Zoom out", Icon::Glyph("zoom-out"), "interface scale smaller", ctrl(Key::Minus);
        ResetZoom, "Reset zoom", Icon::Reset, "interface scale 100%", ctrl(Key::Num0);
    }
}

impl Action {
    pub fn editor(self) -> bool {
        matches!(
            self,
            Self::Duplicate
                | Self::MoveBlock
                | Self::Bold
                | Self::Italic
                | Self::Underline
                | Self::Strike
                | Self::Code
                | Self::Link
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Bindings(
    #[cfg_attr(not(target_os = "android"), serde(with = "desktop_bindings"))]
    BTreeMap<Action, Option<Chord>>,
);

// TOML has no null. An absent action inherits its default, while an explicit
// "unbound" must stay disabled after saving and reopening the editor.
#[cfg(not(target_os = "android"))]
mod desktop_bindings {
    use super::*;
    use serde::{Deserializer, Serializer};

    #[derive(Serialize, Deserialize)]
    enum Binding {
        #[serde(rename = "unbound")]
        Unbound,
        #[serde(untagged)]
        Assigned(Chord),
    }

    pub fn serialize<S: Serializer>(
        bindings: &BTreeMap<Action, Option<Chord>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            bindings
                .iter()
                .map(|(action, chord)| (action, chord.map_or(Binding::Unbound, Binding::Assigned))),
        )
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<Action, Option<Chord>>, D::Error> {
        let bindings = BTreeMap::<Action, Binding>::deserialize(deserializer)?;
        let parsed = Bindings(
            bindings
                .into_iter()
                .map(|(action, binding)| {
                    (
                        action,
                        match binding {
                            Binding::Unbound => None,
                            Binding::Assigned(chord) => Some(chord),
                        },
                    )
                })
                .collect(),
        );
        parsed.validate().map_err(serde::de::Error::custom)?;
        Ok(parsed.0)
    }
}

impl Bindings {
    pub fn from_context(ctx: &egui::Context) -> Self {
        ctx.data(|d| d.get_temp(egui::Id::unique("keyboard-bindings")))
            .unwrap_or_default()
    }

    pub fn install(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("keyboard-bindings"), self.clone()));
    }

    pub fn get(&self, action: Action) -> Option<Chord> {
        self.0
            .get(&action)
            .copied()
            .unwrap_or_else(|| action.default_chord())
    }

    pub fn label(&self, action: Action) -> String {
        self.get(action).map_or_else(String::new, Chord::label)
    }

    pub fn custom(&self, action: Action) -> bool {
        self.0.contains_key(&action)
    }

    pub fn action(&self, key: Key, mods: Modifiers) -> Option<Action> {
        let chord = Chord::new(key, mods);
        if !chord.ctrl && !chord.alt && !(Key::F1..=Key::F12).contains(&key) {
            return None;
        }
        Action::ALL
            .iter()
            .copied()
            .find(|&action| self.get(action) == Some(chord))
            .or_else(|| {
                (!self.custom(Action::Redo) && Some(chord) == ctrl(Key::Y)).then_some(Action::Redo)
            })
    }

    pub fn set(&mut self, action: Action, chord: Option<Chord>) -> Result<(), String> {
        if let Some(chord) = chord {
            chord.validate(action)?;
            if let Some(taken) = self.action(
                chord.key,
                Modifiers {
                    ctrl: chord.ctrl,
                    shift: chord.shift,
                    alt: chord.alt,
                    ..Default::default()
                },
            ) && taken != action
                && self.get(taken) == Some(chord)
            {
                return Err(format!(
                    "{} already runs “{}”. Clear that shortcut first.",
                    chord.label(),
                    taken.label()
                ));
            }
        }
        if chord == action.default_chord() {
            self.0.remove(&action);
        } else {
            self.0.insert(action, chord);
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        for &action in Action::ALL {
            if let Some(chord) = self.get(action) {
                chord.validate(action)?;
                if Action::ALL
                    .iter()
                    .any(|&other| other != action && self.get(other) == Some(chord))
                {
                    return Err(format!("Duplicate shortcut {}", chord.label()));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn hint(ctx: &egui::Context, action: Action, name: &str) -> String {
    match Bindings::from_context(ctx).get(action) {
        Some(chord) => format!("{name} ({})", chord.label()),
        None => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shortcuts_are_distinct_and_preserve_editor_combinations() {
        let bindings = Bindings::default();
        bindings.validate().unwrap();
        for &action in Action::ALL {
            if let Some(chord) = action.default_chord() {
                let encoded = serde_json::to_string(&chord).unwrap();
                assert_eq!(serde_json::from_str::<Chord>(&encoded).unwrap(), chord);
            }
        }
        assert_eq!(
            bindings.action(Key::K, Modifiers::COMMAND),
            Some(Action::Search)
        );
        assert_eq!(
            bindings.action(Key::K, Modifiers::COMMAND | Modifiers::SHIFT),
            Some(Action::Link)
        );
        assert_eq!(
            bindings.action(Key::Equals, Modifiers::CTRL),
            Some(Action::ZoomIn)
        );
        assert_eq!(
            bindings.action(Key::Y, Modifiers::COMMAND),
            Some(Action::Redo)
        );
    }

    #[test]
    fn shortcuts_can_be_reassigned_without_conflicts_or_stealing_typing() {
        let mut bindings = Bindings::default();
        assert_eq!(
            bindings.action(Key::P, Modifiers::COMMAND),
            Some(Action::Print)
        );
        assert!(bindings.set(Action::Search, ctrl(Key::P)).is_err());
        bindings.set(Action::Print, None).unwrap();
        assert!(bindings.set(Action::Search, ctrl(Key::P)).is_ok());
        assert_eq!(bindings.action(Key::K, Modifiers::COMMAND), None);
        assert!(bindings.set(Action::NewTab, ctrl(Key::P)).is_err());
        assert!(bindings.set(Action::NewTab, ctrl(Key::C)).is_err());
        assert!(
            bindings
                .set(Action::NewTab, Some(Chord::new(Key::S, Modifiers::NONE)))
                .is_err()
        );
        bindings.set(Action::Search, None).unwrap();
        bindings.set(Action::NewTab, ctrl(Key::P)).unwrap();
        assert_eq!(
            bindings.action(Key::P, Modifiers::COMMAND),
            Some(Action::NewTab)
        );
        assert_eq!(
            bindings.action(Key::P, Modifiers::COMMAND | Modifiers::SHIFT),
            Some(Action::Palette)
        );
        assert_eq!(bindings.action(Key::T, Modifiers::COMMAND), None);
    }
}
