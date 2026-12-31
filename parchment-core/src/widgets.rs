//! Serializable structured blocks and the operations shared by editing, storage and sync.
use crate::model::{Attachment, Block, BlockKind, Id, Page, Workspace, new_id};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub mod actions;
pub mod ai;
pub mod calculator;
pub mod compare;
pub mod connected;
pub mod countdown;
pub mod diff;
pub mod drawing;
pub mod equation;
pub mod gallery;
pub mod json;
pub mod pdf;
pub mod progress;
pub mod qr;
pub mod quick_log;
pub mod records;
pub mod sections;
pub mod table;
pub mod timer;
pub use crate::storage::searchable_text as block_text;
pub use connected::refresh_synced;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSlot {
    Image,
    SecondImage,
    Pdf,
    Gallery,
}

macro_rules! widgets {
    ($($name:ident : $state:ty, $label:literal, $icon:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Kind { $($name),+ }

        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        pub enum Widget { $($name($state)),+ }

        impl Kind {
            pub const ALL: &[Self] = &[$(Self::$name),+];
            pub const fn label(self) -> &'static str {
                match self { $(Self::$name => $label),+ }
            }
            pub const fn icon_name(self) -> &'static str {
                match self { $(Self::$name => $icon),+ }
            }
            pub fn create(self) -> Widget {
                match self { $(Self::$name => Widget::$name(Default::default())),+ }
            }
        }
        impl Widget {
            pub fn kind(&self) -> Kind { match self { $(Self::$name(_) => Kind::$name),+ } }
            pub fn search_text(&self) -> String { match self { $(Self::$name(s) => s.search_text()),+ } }
        }
    }
}
widgets! {
    Table: table::State, "Simple table", "table-2";
    Columns: sections::State, "Columns", "columns-2";
    Tabs: sections::State, "Tabbed section", "notebook-tabs";
    Synced: connected::Synced, "Synced block", "repeat";
    Footnotes: connected::Footnotes, "Footnotes", "book-open-text";
    Index: connected::Index, "Subpage index", "list-tree";
    Backlinks: connected::Backlinks, "Backlinks", "corner-down-right";
    Query: connected::Query, "Query", "search";
    Action: actions::State, "Action button", "mouse-pointer-click";
    Ai: ai::State, "AI instructions", "sparkles";
    Equation: equation::State, "Equation", "square-function";
    Calculator: calculator::State, "Calculator", "calculator";
    Diff: diff::State, "Diff", "git-compare";
    Drawing: drawing::State, "Drawing canvas", "pencil-ruler";
    Pdf: pdf::State, "PDF viewer", "file-text";
    PdfExcerpt: pdf::Excerpt, "PDF excerpt", "file-text";
    RecordComparison: records::Comparison, "Record comparison", "columns-3";
    Compare: compare::State, "Image comparison", "images";
    Qr: qr::State, "QR code", "qr-code";
    Timer: timer::State, "Timer", "timer";
    Countdown: countdown::State, "Countdown", "calendar-clock";
    QuickLog: quick_log::State, "Quick log", "logs";
    Json: json::State, "JSON inspector", "braces";
    Gallery: gallery::State, "Image gallery", "images";
}

impl Kind {
    pub fn aliases(self) -> &'static str {
        match self {
            Self::Table => "grid spreadsheet",
            Self::Columns => "side by side",
            Self::Tabs => "tabs",
            Self::Synced => "shared sync",
            Self::Footnotes => "citation reference",
            Self::Index => "children child pages",
            Self::Backlinks => "incoming links",
            Self::Query => "todos search tasks",
            Self::Action => "automation macro",
            Self::Ai => "ai prompt custom instructions assistant generate",
            Self::Equation => "latex math",
            Self::Calculator => "calculate",
            Self::Diff => "compare text code",
            Self::Drawing => "sketch whiteboard",
            Self::Pdf => "document",
            Self::PdfExcerpt => "crop clipping snippet",
            Self::RecordComparison => "compare records side by side",
            Self::Compare => "compare images before after",
            Self::Qr => "qr qrcode qr-code barcode",
            Self::Timer => "stopwatch pomodoro duration",
            Self::Countdown => "days until since date deadline elapsed",
            Self::QuickLog => "timestamp journal entries activity log",
            Self::Json => "json tree viewer validate format",
            Self::Gallery => "photos album images carousel masonry grid video gif media",
        }
    }
}

impl Widget {
    pub fn panels(&self) -> &[Page] {
        match self {
            Self::Columns(s) | Self::Tabs(s) => &s.panels,
            _ => &[],
        }
    }
    pub fn panels_mut(&mut self) -> &mut [Page] {
        match self {
            Self::Columns(s) | Self::Tabs(s) => &mut s.panels,
            _ => &mut [],
        }
    }
    pub fn remap(&mut self, map: impl Fn(Id) -> Id + Copy) {
        match self {
            Self::Action(s) => s.remap(map),
            Self::PdfExcerpt(s) => s.source = s.source.map(map),
            Self::RecordComparison(s) => {
                s.database = s.database.map(map);
                for record in &mut s.records {
                    *record = map(*record);
                }
            }
            Self::Query(s) => match &mut s.filter {
                connected::Filter::Saved(id) => *id = map(*id),
                connected::Filter::Workspace => {
                    s.search = crate::model::remap_locations(&s.search, map)
                }
                _ => {}
            },
            // Ordinary page copies don't include a new group or new note IDs.
            // A whole-workspace import remaps those references together.
            Self::Synced(s) => s.group = map(s.group),
            Self::Footnotes(s) => {
                s.notes = std::mem::take(&mut s.notes)
                    .into_iter()
                    .map(|(id, note)| (map(id), note))
                    .collect();
            }
            Self::Columns(s) | Self::Tabs(s) => {
                for page in &mut s.panels {
                    page.id = map(page.id);
                    for block in &mut page.blocks {
                        block.remap(map);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Page {
    pub fn containing(&mut self, block: Id) -> Option<&mut Page> {
        if self.blocks.iter().any(|b| b.id == block) {
            return Some(self);
        }
        for b in &mut self.blocks {
            if let Some(child) = b.widget.as_mut().filter(|w| !w.panels().is_empty()) {
                for p in Arc::make_mut(child).panels_mut() {
                    if let Some(page) = p.containing(block) {
                        return Some(page);
                    }
                }
            }
        }
        None
    }

    pub fn visit_blocks<'a>(&'a self, visit: &mut impl FnMut(&'a Block)) {
        for b in &self.blocks {
            visit(b);
            if let Some(w) = &b.widget {
                for p in w.panels() {
                    p.visit_blocks(visit);
                }
            }
        }
    }
    pub fn visit_blocks_mut(&mut self, visit: &mut impl FnMut(&mut Block)) {
        for b in &mut self.blocks {
            visit(b);
            if let Some(child) = b.widget.as_mut().filter(|w| !w.panels().is_empty()) {
                for p in Arc::make_mut(child).panels_mut() {
                    p.visit_blocks_mut(visit);
                }
            }
        }
    }
}

pub fn attach(block: &mut Block, slot: FileSlot, file: Arc<Attachment>) -> Result<()> {
    match (block.kind, slot) {
        (BlockKind::Widget(Kind::Gallery), FileSlot::Gallery) => {
            let Some(Widget::Gallery(state)) = block.widget.as_mut().map(Arc::make_mut) else {
                bail!("The destination gallery has changed")
            };
            state.images.push(gallery::Item::new(file));
        }
        (BlockKind::Widget(Kind::Compare | Kind::Qr), FileSlot::SecondImage) => {
            block.secondary = Some(file)
        }
        (BlockKind::Widget(Kind::Qr), FileSlot::Image) => {
            if let Some(Widget::Qr(state)) = block.widget.as_mut().map(Arc::make_mut) {
                state.use_image();
            }
            block.attachment = Some(file);
        }
        (BlockKind::Widget(Kind::Compare | Kind::Drawing), FileSlot::Image) => {
            block.attachment = Some(file)
        }
        (BlockKind::Widget(kind @ (Kind::Pdf | Kind::PdfExcerpt)), FileSlot::Pdf) => {
            ensure!(
                file.bytes.load()?.starts_with(b"%PDF-"),
                "Choose a PDF document"
            );
            block.attachment = Some(file);
            block.widget = Some(Arc::new(kind.create()));
        }
        _ => bail!("The destination block has changed"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn styled_callouts_and_manual_progress_survive_sqlite() -> Result<()> {
        use crate::{model::CalloutTone, storage::Store};
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("widgets");
        let (mut store, empty, _) = Store::open(&path)?;
        let mut w = empty.clone();
        let owner = w.add_page("Notebook", None);
        let settings = [
            (
                BlockKind::Callout {
                    tone: CalloutTone::Tip,
                },
                "callout_icon",
                json!("book-open#00aaff"),
            ),
            (
                BlockKind::Progress,
                "progress",
                json!({"Manual":{"value":1.5,"target":3.0}}),
            ),
        ];
        let page = w.pages.get_mut(&owner).unwrap();
        for (kind, key, value) in &settings {
            let mut block = serde_json::to_value(Block::of(*kind))?;
            block[key] = value.clone();
            page.blocks.push(serde_json::from_value(block)?);
        }
        store.save(&empty, &w, Some(owner))?;
        drop(store);
        let saved = Store::open(&path)?.1;
        for (block, (_, key, value)) in saved.pages[&owner].blocks[1..].iter().zip(settings) {
            assert_eq!(serde_json::to_value(block)?[key], value);
        }
        Ok(())
    }

    #[test]
    fn linked_widgets_keep_their_settings_and_remap_only_references() -> Result<()> {
        let source = new_id();
        let target = new_id();
        let other = new_id();
        for (setting, expected) in [
            (
                json!({"RecordComparison":{"database":source,"records":[other,source],"differences_only":true}}),
                json!({"RecordComparison":{"database":target,"records":[other,target],"differences_only":true}}),
            ),
            (
                json!({"PdfExcerpt":{"source":source,"page":3,"region":[50,120,9900,2400]}}),
                json!({"PdfExcerpt":{"source":target,"page":3,"region":[50,120,9900,2400]}}),
            ),
            (
                json!({"Query":{"filter":{"Saved":source},"search":"keep"}}),
                json!({"Query":{"filter":{"Saved":target},"search":"keep"}}),
            ),
        ] {
            let mut value: Widget = serde_json::from_value(setting)?;
            value.remap(|id| if id == source { target } else { id });
            assert_eq!(serde_json::to_value(value)?, expected);
        }
        Ok(())
    }

    #[test]
    fn workspace_query_remaps_locations_without_changing_literal_terms() -> Result<()> {
        let source = new_id();
        let target = new_id();
        let mut value: Widget = serde_json::from_value(json!({"Query":{
            "filter":"Workspace","search":format!("in:{source} OR \"in:{source}\"")
        }}))?;
        value.remap(|id| if id == source { target } else { id });
        assert_eq!(
            serde_json::to_value(value)?["Query"]["search"],
            format!("in:{target} OR \"in:{source}\"")
        );
        Ok(())
    }
}
