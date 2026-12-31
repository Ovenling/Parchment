//! Native controls for the persistent block types shared with the sync engine.
use crate::editor::TextColorUi as _;
use crate::{
    model::{Attachment, Block, BlockKind, Id, Page, TextColor, Workspace, new_id},
    theme::{self, Icon},
};
use eframe::egui::{self, Frame, RichText, Stroke, Ui, vec2};
use std::sync::Arc;

mod actions;
mod ai;
mod calculator;
mod chrome;
use chrome::{block_header, switcher};
mod compare;
mod connected;
mod countdown;
mod diff;
pub(crate) use diff::comparison;
mod drawing;
mod equation;
pub(crate) use equation::inline_equation;
mod gallery;
mod json;
pub(crate) mod pdf;
mod qr;
mod quick_log;
pub(crate) mod records;
mod sections;
mod table;
#[cfg(test)]
mod test_ui;
mod timer;

use actions::ActionUi as _;
pub(crate) use actions::action_failure;
use ai::AiUi as _;
use calculator::CalculatorUi as _;
use compare::CompareUi as _;
use connected::{FootnotesUi as _, PageListUi as _, SyncedUi as _};
use countdown::CountdownUi as _;
use diff::DiffUi as _;
use drawing::DrawingUi as _;
use equation::EquationUi as _;
use gallery::GalleryUi as _;
use json::JsonUi as _;
pub(crate) use parchment_core::widgets::{
    FileSlot, Kind, Widget,
    ai::{ai_instructions, set_ai_result},
    attach, block_text, refresh_synced,
};
use pdf::PdfUi as _;
pub(crate) use qr::QrRender;
use qr::QrUi as _;
use quick_log::QuickLogUi as _;
pub(crate) use sections::SectionUi;
use table::TableUi as _;
use timer::TimerUi as _;

pub(crate) trait WidgetIcon {
    fn icon(self) -> Icon;
}

impl WidgetIcon for Kind {
    fn icon(self) -> Icon {
        Icon::Glyph(self.icon_name())
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Event {
    Pick(FileSlot),
    Open(Arc<Attachment>),
    Save(Arc<Attachment>),
    Page(Id),
    Database(Id),
    Search(Box<crate::app::QuerySelection>),
    OpenPdf {
        source: Id,
        number: usize,
    },
    InsertExcerpt(parchment_core::widgets::pdf::Excerpt),
    Jump(Id, Id),
    PageShortcut {
        page: Id,
        destination: crate::menu::PageOpen,
        block: Option<Id>,
    },
    Check(Id, Id),
    AddNote,
    RemoveNote(Id),
    Run(actions::State, egui::Id),
    Sync(connected::Synced),
}

/// Full-width block surface. Blocks whose own controls identify them get
/// the space back instead of displaying a second title bar.
pub(crate) fn card<R>(
    ui: &mut Ui,
    kind: Kind,
    background: Option<TextColor>,
    content: impl FnOnce(&mut Ui) -> R,
) -> R {
    // QR previews control the visibility of their own card.
    if kind == Kind::Qr {
        return content(ui);
    }
    if matches!(
        kind,
        Kind::QuickLog
            | Kind::Countdown
            | Kind::Gallery
            | Kind::Json
            | Kind::RecordComparison
            | Kind::PdfExcerpt
    ) {
        let pad = if ui.available_width() >= 400. { 15 } else { 11 };
        let frame = surface_frame(ui, background).inner_margin(egui::Margin::symmetric(pad, 10));
        return surface_with_frame(ui, None, frame, content);
    }
    let caption = (!matches!(
        kind,
        Kind::Action
            | Kind::Ai
            | Kind::Pdf
            | Kind::Equation
            | Kind::Tabs
            | Kind::Columns
            | Kind::Table
    ))
    .then(|| (kind.icon(), kind.label()));
    surface(ui, caption, background, content)
}

pub(crate) fn surface<R>(
    ui: &mut Ui,
    caption: Option<(Icon, &str)>,
    background: Option<TextColor>,
    content: impl FnOnce(&mut Ui) -> R,
) -> R {
    let frame = surface_frame(ui, background);
    surface_with_frame(ui, caption, frame, content)
}

fn surface_frame(ui: &Ui, background: Option<TextColor>) -> Frame {
    let pad = if ui.available_width() >= 340. { 11 } else { 8 };
    Frame::new()
        .fill(background.map_or(theme::palette().inspector, TextColor::background))
        .inner_margin(egui::Margin::symmetric(pad, 10))
        .stroke(Stroke::new(1.0, theme::palette().line))
        .corner_radius(10)
}

fn surface_with_frame<R>(
    ui: &mut Ui,
    caption: Option<(Icon, &str)>,
    frame: Frame,
    content: impl FnOnce(&mut Ui) -> R,
) -> R {
    let width = ui.available_width().max(1.0);
    ui.vertical(|ui| {
        ui.set_width(width);
        frame
            .show(ui, |ui| {
                ui.set_width((width - frame.total_margin().sum().x).max(1.0));
                ui.spacing_mut().item_spacing = vec2(6., 8.);
                let visuals = ui.visuals_mut();
                visuals.text_edit_bg_color = Some(theme::palette().sidebar);
                visuals.widgets.inactive.weak_bg_fill = theme::palette().control;
                if let Some((icon, label)) = caption {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.;
                        ui.add(theme::icon(ui, icon, 15.).tint(theme::palette().accent));
                        ui.label(
                            RichText::new(label)
                                .font(theme::bold(13.5))
                                .color(theme::palette().nav_text),
                        );
                    });
                }
                content(ui)
            })
            .inner
    })
    .inner
}

pub(super) fn tools<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(theme::palette().surface)
        .corner_radius(7)
        .inner_margin(5)
        .show(ui, |ui| {
            ui.set_width(ui.available_width().max(1.));
            ui.spacing_mut().item_spacing = vec2(4., 4.);
            ui.spacing_mut().interact_size.y = 28.;
            ui.horizontal_wrapped(content).inner
        })
        .inner
}

pub(super) fn tool(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let image = theme::icon(ui, icon, 16.).tint(if selected {
        theme::palette().accent
    } else {
        theme::palette().nav_text
    });
    // A nested scope inherits the remaining line width and can prevent a toolbar from wrapping.
    let padding = ui.spacing().button_padding;
    ui.spacing_mut().button_padding = vec2(4., 4.);
    let response = ui.add_enabled(
        enabled,
        egui::Button::image(image)
            .min_size(vec2(28., 28.))
            .frame_when_inactive(selected)
            .selected(selected),
    );
    ui.spacing_mut().button_padding = padding;
    response
        .accessible_name(label)
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

// Resolve before creating nested frames or scroll areas so the input
// can receive keyboard focus on the same frame as the slash command.
fn primary_input(ui: &Ui) -> egui::Id {
    ui.make_persistent_id("widget-primary-input")
}

pub(crate) struct Render<'a> {
    pub active: bool,
    pub focus: bool,
    pub search: Option<crate::app::InlineSearch<'a>>,
}

pub(crate) fn show(
    ui: &mut Ui,
    block: &mut Block,
    w: &Workspace,
    owner: Id,
    anchors: &[(Id, Id)],
    Render {
        active,
        focus,
        search,
    }: Render,
) -> Option<Event> {
    let widget = Arc::make_mut(block.widget.as_mut()?);
    let locked = w.pages.get(&owner).is_some_and(|p| p.locked);
    card(ui, widget.kind(), block.background, |ui| {
        if focus && !locked && !matches!(widget, Widget::Ai(_)) {
            let field = primary_input(ui);
            ui.memory_mut(|m| m.request_focus(field));
        }
        match widget {
            Widget::Table(s) => s.show(ui),
            Widget::Columns(_) | Widget::Tabs(_) => unreachable!("layout blocks handled in Editor"),
            Widget::Synced(s) => return s.show(ui, w),
            Widget::Footnotes(s) => return s.show(ui, owner, anchors),
            Widget::Index(s) => return s.show(ui, w, owner),
            Widget::Backlinks(s) => return s.show(ui, w, owner),
            Widget::Query(s) => return connected::query(ui, s, w, block.id, locked, search),
            Widget::Action(s) => return s.show(ui, w, owner),
            Widget::Ai(s) => s.show(ui, block.id, locked, focus),
            Widget::Equation(s) => s.show(ui),
            Widget::Calculator(s) => s.show(ui),
            Widget::Diff(s) => s.show(ui),
            Widget::Drawing(s) => return s.show(ui, block.attachment.as_deref()),
            Widget::Pdf(s) => {
                return s.show(
                    ui,
                    &mut block.attachment,
                    locked,
                    active.then_some(block.id),
                );
            }
            Widget::RecordComparison(s) => return records::show(ui, s, w, locked),
            Widget::PdfExcerpt(s) => {
                return pdf::excerpt::show(ui, s, w, block.id, &mut block.attachment, locked);
            }
            Widget::Compare(s) => {
                return s.show(ui, block.attachment.as_deref(), block.secondary.as_deref());
            }
            Widget::Qr(s) => {
                return s.show(
                    ui,
                    &mut block.attachment,
                    &mut block.secondary,
                    locked,
                    block.background,
                );
            }
            Widget::Timer(s) => s.show(ui),
            Widget::Countdown(s) => s.show(ui, locked),
            Widget::QuickLog(s) => s.show(ui, locked),
            Widget::Json(s) => s.show(ui, locked),
            Widget::Gallery(s) => return s.show(ui, locked),
        }
        None
    })
}

/// Text-only document output keeps source descriptions and current readings.
/// Search deliberately does not index referenced data a second time.
pub(crate) fn linked_text(w: &Workspace, block: &Block) -> Option<String> {
    if let Some(source) = block.progress.as_deref() {
        let amount = source.read(w).map_or_else(
            || "Progress unavailable".into(),
            |(value, target)| format!("{value} of {target}"),
        );
        let label = block.text.plain();
        return Some(if label.trim().is_empty() {
            amount
        } else {
            format!("{label} · {amount}")
        });
    }
    match block.widget.as_deref()? {
        Widget::PdfExcerpt(clip) => Some(pdf::excerpt::label(w, block, clip)),
        Widget::Query(q) => {
            let title = connected::source_label(w, q.filter);
            let text = q
                .expression(w)
                .unwrap_or(Ok(&q.search))
                .unwrap_or_default()
                .trim();
            Some(if text.is_empty() {
                format!("Query · {title}")
            } else {
                format!("Query · {title} · {text}")
            })
        }
        Widget::RecordComparison(s) => Some(records::matrix(w, s).map_or_else(
            || "Record comparison unavailable".into(),
            |table| {
                table
                    .cells(w)
                    .map(|cells| cells.join("  |  "))
                    .collect::<Vec<_>>()
                    .join("\n")
            },
        )),
        _ => None,
    }
}
