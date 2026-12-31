//! Native link previews. A previous card retained during a change is inert,
//! shows its original host and never links the old content to the new URL.
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Galley, Rect, Sense, Stroke, TextureHandle, Ui, Vec2,
    pos2, text::LayoutJob, vec2,
};
use url::Url;

use super::{Status, queue};
use crate::{
    model::{BookmarkImage, BookmarkMetadata, Id},
    page_icons,
    theme::{self, Icon},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Preview,
    Editing,
    Locked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Open,
    Edit,
    Done,
    Cancel,
}

#[derive(Clone)]
struct Photo {
    handle: TextureHandle,
    transparent: bool,
}

// Reuse only visible textures. Retaining the source Arc also prevents pointer
// reuse from confusing an edited or refreshed bookmark with an old thumbnail.
type Textures = egui::cache::FramePublisher<Id, (Arc<str>, Option<Photo>)>;

fn decode(data: &str) -> Option<(egui::ColorImage, bool)> {
    // Don't let invalid data in an imported notebook request a large texture.
    if data.len() > 700_000 {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    let decoded = crate::images::decode(&bytes, 768).ok()?;
    let transparent = decoded.color().has_alpha();
    let pixels = decoded.into_rgba8();
    let size = [pixels.width() as usize, pixels.height() as usize];
    Some((
        egui::ColorImage::from_rgba_unmultiplied(size, &pixels),
        transparent,
    ))
}

fn texture(ui: &Ui, id: Id, image: &BookmarkImage) -> Option<Photo> {
    let cached = ui.memory_mut(|m| m.caches.cache::<Textures>().get(&id).cloned());
    let handle = match cached {
        Some((data, texture)) if Arc::ptr_eq(&data, &image.data) => texture,
        _ => decode(&image.data).map(|(pixels, transparent)| Photo {
            transparent,
            handle: ui.ctx().load_texture(
                "bookmark-image",
                pixels,
                egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
            ),
        }),
    };
    ui.memory_mut(|m| {
        m.caches
            .cache::<Textures>()
            .set(id, (image.data.clone(), handle.clone()))
    });
    handle
}

fn crop(source: Vec2, destination: Vec2) -> Rect {
    let scale = (destination.x / source.x).max(destination.y / source.y);
    Rect::from_center_size(pos2(0.5, 0.5), destination / (source * scale))
}

fn lines(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = rows == 1;
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

fn control(ui: &Ui, rect: Rect, icon: Icon, label: &str, enabled: bool) -> bool {
    let id = ui.make_persistent_id(label);
    let response = ui
        .interact(
            rect,
            id,
            if enabled {
                Sense::click()
            } else {
                // Absorb clicks during a refresh instead of opening the URL.
                Sense::CLICK
            },
        )
        .accessible_name(label);
    let active = response.hovered() || response.has_focus();
    if active && enabled {
        ui.painter().rect_filled(rect, 5.0, theme::palette().hover);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            5.0,
            Stroke::new(1.0, theme::palette().accent),
            egui::StrokeKind::Inside,
        );
    }
    if !enabled {
        egui::Spinner::new()
            .size(14.0)
            .paint_at(ui, rect.shrink(5.0));
    } else {
        theme::icon(ui, icon, 15.0)
            .tint(if active {
                theme::palette().accent
            } else {
                theme::palette().nav_text
            })
            .paint_at(ui, rect.shrink(5.0));
    }
    let response = response.on_hover_text(label);
    enabled
        && response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

pub(super) fn show(
    ui: &mut Ui,
    id: Id,
    url: &Url,
    card: &BookmarkMetadata,
    mode: Mode,
    status: Option<&Status>,
    saved: bool,
) -> Option<Action> {
    const PAD: f32 = 15.0;
    const BUTTON: f32 = 25.0;
    let locked = mode == Mode::Locked;
    let editing = mode == Mode::Editing;
    let previous = card.url != url.as_str();
    let origin = if previous {
        super::bookmark_url(&card.url)
    } else {
        None
    };
    let source = origin.as_ref().unwrap_or(url);
    let width = ui.available_width();
    let host = source.host_str().unwrap_or_default();
    let site = card
        .site_name
        .as_deref()
        .filter(|name| !name.trim().is_empty());
    let name = card.title.as_deref().or(site).unwrap_or(host);
    let description = card
        .description
        .as_deref()
        .filter(|text| !text.is_empty() && *text != name);
    let stacked = width < 510.0;
    // The maximum image height plus five lines of copy and the source row.
    let near = ui.is_rect_visible(Rect::from_min_size(
        ui.next_widget_position(),
        vec2(width, 460.0),
    ));
    let photo = card
        .image
        .as_ref()
        .filter(|_| near)
        .and_then(|image| texture(ui, id, image));
    let has_photo = card.image.is_some() && (!near || photo.is_some());
    let photo_width = if has_photo && !stacked {
        (width * 0.34).min(264.0)
    } else {
        0.0
    };
    let photo_height = if has_photo && stacked {
        (width * 0.52).min(240.0)
    } else {
        0.0
    };
    let text_width = width - photo_width - 2.0 * PAD;
    let title = lines(
        ui,
        name,
        theme::bold(16.5),
        theme::palette().ink,
        text_width,
        2,
    );
    let summary = description.map(|text| {
        lines(
            ui,
            text,
            FontId::proportional(14.0),
            theme::palette().muted,
            text_width,
            3,
        )
    });
    let truncated = title.elided || summary.as_ref().is_some_and(|text| text.elided);
    let copy_height = title.size().y + summary.as_ref().map_or(0.0, |g| 6.0 + g.size().y);
    let height = (copy_height + 2.0 * PAD + 10.0 + BUTTON).max((photo_width * 0.52).min(138.0));
    let sense = if previous {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, link) = ui.allocate_exact_size(vec2(width, height + photo_height), sense);
    let link = if previous {
        link.accessible_name(format!("Previous preview of {name} on {host}"))
    } else {
        link.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Link,
                ui.is_enabled(),
                format!("{name} · {host}"),
            )
        });
        link.on_hover_cursor(egui::CursorIcon::PointingHand)
            .accessible_name(format!("Open {name} on {host}"))
    };
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if !previous && link.hovered() {
            theme::palette().surface
        } else {
            theme::palette().inspector
        };
        painter.rect_filled(rect, 10.0, fill);
        if let Some(image) = &photo {
            let (thumb, corners) = if stacked {
                (
                    Rect::from_min_size(rect.min, vec2(width, photo_height)),
                    CornerRadius {
                        nw: 9,
                        ne: 9,
                        ..Default::default()
                    },
                )
            } else {
                (
                    Rect::from_min_size(
                        rect.right_top() - vec2(photo_width, 0.0),
                        vec2(photo_width, height),
                    ),
                    CornerRadius {
                        ne: 9,
                        se: 9,
                        ..Default::default()
                    },
                )
            };
            let size = image.handle.size_vec2();
            let picture = egui::Image::new(&image.handle);
            if image.transparent {
                // Logos and illustrations should keep their full silhouette.
                painter.rect_filled(thumb, corners, theme::palette().control);
                let scale = (thumb.shrink(6.0).size() / size).min_elem();
                picture.paint_at(ui, Rect::from_center_size(thumb.center(), size * scale));
            } else {
                picture
                    .uv(crop(size, thumb.size()))
                    .corner_radius(corners)
                    .paint_at(ui, thumb);
            }
        }
        let border = if link.has_focus() {
            theme::palette().accent
        } else if !previous && link.hovered() {
            theme::palette().control_outline
        } else {
            theme::palette().line
        };
        painter.rect_stroke(
            rect,
            10.0,
            Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        let left = rect.left() + PAD;
        let top = rect.top() + photo_height + PAD;
        let summary_top = top + title.size().y + 6.0;
        painter.galley(pos2(left, top), title, theme::palette().ink);
        if let Some(summary) = summary {
            painter.galley(pos2(left, summary_top), summary, theme::palette().muted);
        }
        let y = rect.bottom() - PAD - BUTTON * 0.5 + 3.0;
        painter.hline(
            left..=left + text_width,
            y - BUTTON * 0.5 - 6.,
            Stroke::new(1., theme::palette().line),
        );
        let label_width = text_width - 23.0 - if locked { 0.0 } else { 2.0 * BUTTON + 6.0 };
        if label_width > 0.0 {
            let icon = page_icons::image(
                ui,
                card.icon.as_deref(),
                Icon::Bookmark,
                16.0,
                theme::palette().accent,
            );
            icon.paint_at(
                ui,
                Rect::from_center_size(pos2(left + 8.0, y), Vec2::splat(16.0)),
            );
            let site = site.filter(|site| !site.eq_ignore_ascii_case(host) && *site != name);
            let label = if previous {
                format!("Previous preview  ·  {host}")
            } else if !saved {
                url.as_str().to_owned()
            } else if let Some(site) = site {
                format!("{site}  ·  {host}")
            } else {
                host.to_owned()
            };
            let line = |text: &str| {
                lines(
                    ui,
                    text,
                    FontId::proportional(13.0),
                    theme::palette().nav_text,
                    label_width,
                    1,
                )
            };
            let mut label = line(&label);
            if label.elided && !previous && saved {
                label = line(host);
            }
            painter.galley(
                pos2(left + 23.0, y - label.size().y * 0.5),
                label,
                theme::palette().nav_text,
            );
        }
    }

    let center = pos2(
        rect.right() - photo_width - PAD - BUTTON * 0.5 + 3.0,
        rect.bottom() - PAD - BUTTON * 0.5 + 3.0,
    );
    let button = Rect::from_center_size(center, Vec2::splat(BUTTON));
    let busy = status.is_some_and(|s| s.error.is_none());
    let edit = !locked
        && control(
            ui,
            button.translate(vec2(-BUTTON - 2.0, 0.0)),
            if editing { Icon::Check } else { Icon::Pencil },
            if editing { "Done editing" } else { "Edit URL" },
            true,
        );
    let (glyph, label) = if editing {
        (Icon::X, "Cancel editing")
    } else if busy {
        (Icon::RefreshCw, "Loading preview…")
    } else if status.is_some() || previous {
        (Icon::RefreshCw, "Retry preview")
    } else if saved {
        (Icon::RefreshCw, "Refresh preview")
    } else {
        (Icon::Download, "Load preview")
    };
    if !locked && control(ui, button, glyph, label, editing || !busy) {
        if editing {
            return Some(Action::Cancel);
        }
        queue(ui, id, url, false);
    } else if edit {
        return Some(if editing { Action::Done } else { Action::Edit });
    } else if !previous && link.clicked() {
        return Some(Action::Open);
    }
    link.on_hover_ui(|ui| {
        ui.set_max_width(360.0);
        if truncated {
            ui.strong(name);
            if let Some(description) = description {
                ui.label(description);
            }
        }
        if let Some(alt) = card.image.as_ref().and_then(|image| image.alt.as_deref()) {
            ui.weak(alt);
        }
        ui.label(source.as_str());
    });
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput};

    #[test]
    fn card_stacks_on_narrow_screens_and_controls_do_not_follow_the_link() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let id = crate::model::new_id();
        let url = Url::parse("https://example.org/post").unwrap();
        let card = BookmarkMetadata {
            url: url.to_string(),
            title: Some("A notebook".into()),
            site_name: Some("The Journal".into()),
            description: Some("An offline bookmark".into()),
            image: Some(BookmarkImage {
                data: STANDARD
                    .encode(include_bytes!(
                        "../../assets/icons/256x256/ing.ovenl.parchment.png"
                    ))
                    .into(),
                alt: Some("An illustration".into()),
            }),
            ..Default::default()
        };
        let frame = |width: f32, events: Vec<Event>| {
            let mut action = None;
            let mut rect = Rect::NOTHING;
            let mut edit = Pos2::ZERO;
            let mut refresh = Pos2::ZERO;
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    action = show(ui, id, &url, &card, Mode::Preview, None, true);
                    rect = ui.min_rect();
                    let center = |label| {
                        ctx.read_response(ui.make_persistent_id(label))
                            .unwrap()
                            .rect
                            .center()
                    };
                    edit = center("Edit URL");
                    refresh = center("Refresh preview");
                },
            )
            .drop_without_applying_deltas();
            assert!(rect.width() <= width + 1.0);
            (action, rect, edit, refresh)
        };
        let (_, narrow, _, _) = frame(320.0, vec![]);
        let (_, wide, edit, refresh) = frame(740.0, vec![]);
        assert!(narrow.height() > wide.height() + 90.0);
        let click = |pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(740.0, vec![Event::PointerMoved(pos), button(true)]);
            let (action, rect, _, _) = frame(740.0, vec![button(false)]);
            assert_eq!(rect, wide);
            action
        };
        assert!(matches!(click(wide.center()), Some(Action::Open)));
        assert!(matches!(
            click(wide.right_center() - vec2(12.0, 0.0)),
            Some(Action::Open)
        ));
        assert!(matches!(click(edit), Some(Action::Edit)));
        assert!(click(refresh).is_none());
        assert_eq!(
            ctx.data(|data| data.get_temp::<super::super::Requests>(super::super::request_id()))
                .and_then(|mut requests| requests.blocks.remove(&id))
                .map(|request| request.target),
            Some(url)
        );
    }

    #[test]
    fn locked_card_opens_without_offering_to_edit_or_refresh() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let id = crate::model::new_id();
        let url = Url::parse("https://example.org/post").unwrap();
        let card = BookmarkMetadata {
            url: url.to_string(),
            ..Default::default()
        };
        let frame = |events| {
            let mut action = None;
            let mut center = Pos2::ZERO;
            ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(420.0);
                    action = show(ui, id, &url, &card, Mode::Locked, None, true);
                    center = ui.min_rect().center();
                    for label in ["Edit URL", "Refresh preview"] {
                        assert!(ctx.read_response(ui.make_persistent_id(label)).is_none());
                    }
                },
            )
            .drop_without_applying_deltas();
            (action, center)
        };
        let (_, pos) = frame(vec![]);
        let button = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), button(true)]);
        assert_eq!(frame(vec![button(false)]).0, Some(Action::Open));
    }

    #[test]
    fn old_card_stays_inert_and_edit_controls_never_start_a_refresh() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let id = crate::model::new_id();
        let target = Url::parse("https://new.example/").unwrap();
        let old = BookmarkMetadata {
            url: "https://old.example/".into(),
            title: Some("Original title".to_owned()),
            ..Default::default()
        };
        let pending = Status {
            target: target.clone(),
            error: None,
        };
        let frame = |events| {
            let mut buttons = None;
            let mut action = None;
            let output = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(480.0);
                    action = show(ui, id, &target, &old, Mode::Editing, Some(&pending), false);
                    let center = |label| {
                        ctx.read_response(ui.make_persistent_id(label))
                            .unwrap()
                            .rect
                            .center()
                    };
                    buttons = Some((center("Done editing"), center("Cancel editing")));
                },
            );
            let content = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            output.drop_without_applying_deltas();
            assert!(content.contains("Original title") && content.contains("old.example"));
            assert!(!content.contains("new.example"));
            (action, buttons.unwrap())
        };
        let (_, (done, cancel)) = frame(vec![]);
        let click = |pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), button(true)]);
            frame(vec![button(false)]).0
        };
        assert_eq!(click(pos2(90.0, 20.0)), None);
        assert_eq!(click(done), Some(Action::Done));
        assert_eq!(click(cancel), Some(Action::Cancel));
        assert!(
            ctx.data(|data| data.get_temp::<super::super::Requests>(super::super::request_id()))
                .is_none()
        );
    }

    #[test]
    fn aspect_fill_crop_preserves_ratio_and_invalid_images_are_ignored() {
        let source = vec2(400.0, 900.0);
        let dest = vec2(200.0, 100.0);
        let uv = crop(source, dest);
        let visible = source * uv.size();
        assert!((visible.x / visible.y - 2.0).abs() < 0.001);
        assert_eq!(uv.center(), pos2(0.5, 0.5));
        assert!(decode("not-base64").is_none());
        assert!(decode(&"a".repeat(701_000)).is_none());
    }
}
