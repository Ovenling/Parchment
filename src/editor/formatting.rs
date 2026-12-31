use super::*;
use crate::model::TextColor;
use TextColor::*;

// Persist semantic names. The two swatches for each hue are tuned separately
// so text remains legible even when a highlight is applied at the same time.
pub(crate) trait TextColorUi: Sized {
    fn pair(self) -> ([u8; 3], [u8; 3]);
    fn foreground(self) -> Color32;
    fn background(self) -> Color32;
}

const COLORS: [TextColor; 9] = [Gray, Brown, Red, Orange, Yellow, Green, Blue, Purple, Pink];

impl TextColorUi for TextColor {
    fn pair(self) -> ([u8; 3], [u8; 3]) {
        if theme::light() {
            return match self {
                Gray => ([69, 77, 93], [231, 235, 240]),
                Brown => ([116, 66, 35], [243, 228, 214]),
                Red => ([158, 30, 47], [254, 225, 228]),
                Orange => ([151, 61, 6], [255, 231, 207]),
                Yellow => ([119, 81, 0], [255, 243, 189]),
                Green => ([5, 102, 71], [213, 244, 229]),
                Blue => ([21, 75, 155], [221, 236, 255]),
                Purple => ([98, 47, 160], [236, 226, 255]),
                Pink => ([148, 35, 105], [253, 224, 242]),
            };
        }
        match self {
            Gray => ([199, 205, 215], [60, 66, 77]),
            Brown => ([225, 183, 151], [78, 55, 43]),
            Red => ([255, 146, 150], [87, 42, 49]),
            Orange => ([255, 181, 116], [88, 54, 29]),
            Yellow => ([245, 213, 103], [78, 66, 26]),
            Green => ([115, 220, 173], [25, 71, 58]),
            Blue => ([135, 189, 255], [32, 62, 99]),
            Purple => ([194, 164, 255], [65, 46, 94]),
            Pink => ([248, 160, 211], [85, 41, 72]),
        }
    }

    fn foreground(self) -> Color32 {
        let [r, g, b] = self.pair().0;
        Color32::from_rgb(r, g, b)
    }

    fn background(self) -> Color32 {
        let [r, g, b] = self.pair().1;
        Color32::from_rgb(r, g, b)
    }
}

#[test]
fn highlights_accept_any_text_swatch_on_light_and_dark_paper() {
    for style in theme::Theme::ALL {
        theme::with_palette(style.palette(), || {
            for color in COLORS {
                for highlight in COLORS {
                    let fg = color.foreground().intensity();
                    let bg = highlight.background().intensity();
                    assert_eq!(
                        fg < bg,
                        style.light(),
                        "{style:?}: {color:?} on {highlight:?}"
                    );
                }
            }
        });
    }
}

impl Editor {
    pub(super) fn color_menu(
        &mut self,
        page: &mut Page,
        button: &egui::Response,
        editor_id: egui::Id,
    ) {
        let popup = egui::Popup::menu(button).style(menu::style).show(|ui| {
            menu::bounded(ui, |ui| {
                let touch = theme::touch(ui.ctx());
                let swatch = if touch {
                    vec2(42., 42.)
                } else {
                    vec2(24., 26.)
                };
                ui.set_width(if touch { 218. } else { 258. });
                ui.spacing_mut().item_spacing = vec2(2.0, 5.0);
                let marks = self.selected_marks(page);
                for (title, highlight, current) in [
                    ("Text color", false, marks.color),
                    ("Highlight", true, marks.highlight),
                ] {
                    ui.weak(title);
                    ui.horizontal_wrapped(|ui| {
                        for color in std::iter::once(None).chain(COLORS.map(Some)) {
                            let name =
                                color.map_or_else(|| "Default".to_owned(), |c| format!("{c:?}"));
                            let (rect, response) = ui.allocate_exact_size(swatch, Sense::click());
                            let response = response
                                .accessible_name(format!("{title} · {name}"))
                                .on_hover_text(name)
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            let fg = if highlight {
                                theme::palette().ink
                            } else {
                                color.map_or(theme::palette().ink, TextColor::foreground)
                            };
                            let bg = if highlight {
                                color.map_or(theme::palette().paper, TextColor::background)
                            } else {
                                theme::palette().paper
                            };
                            let border = if response.hovered() || color == current {
                                theme::palette().accent
                            } else {
                                theme::palette().line
                            };
                            ui.painter().rect(
                                rect,
                                5.0,
                                bg,
                                Stroke::new(1.0, border),
                                egui::StrokeKind::Inside,
                            );
                            if highlight && color == current {
                                theme::icon(ui, Icon::Check, 14.0)
                                    .tint(fg)
                                    .paint_at(ui, rect.shrink(5.0));
                            } else if !highlight || color.is_none() {
                                ui.painter().text(
                                    rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    if highlight { "–" } else { "A" },
                                    theme::bold(14.0),
                                    fg,
                                );
                            }
                            if response.clicked() {
                                self.apply_marks(page, |m| {
                                    if highlight {
                                        m.highlight = color
                                    } else {
                                        m.color = color
                                    }
                                });
                                ui.memory_mut(|m| m.request_focus(editor_id));
                                ui.close();
                            }
                        }
                    });
                }
                ui.separator();
                if menu::action(ui, Icon::Glyph("remove-formatting"), "Clear formatting").clicked()
                {
                    self.apply_marks(page, |m| {
                        *m = Marks {
                            link: m.link.take(),
                            footnote: m.footnote,
                            ..Default::default()
                        };
                    });
                    ui.memory_mut(|m| m.request_focus(editor_id));
                    ui.close();
                }
            });
        });
        self.palette = popup
            .is_some()
            .then(|| egui::Popup::default_response_id(button));
    }
}

/// Block color is independent of inline marks, including on non-text blocks.
pub(super) fn background_menu(ui: &mut Ui, block: &mut Block) {
    menu::submenu(ui, Icon::Glyph("paint-bucket"), "Background", |ui| {
        menu::bounded(ui, |ui| {
            for value in std::iter::once(None).chain(COLORS.map(Some)) {
                let name = value.map_or_else(|| "Default".to_owned(), |v| format!("{v:?}"));
                let sample = egui::Atom::paint(vec2(16., 16.), move |ui, args| {
                    let color = value.map_or(theme::palette().paper, TextColor::background);
                    ui.painter().rect(
                        args.rect,
                        4.,
                        color,
                        Stroke::new(
                            1.,
                            value.map_or(theme::palette().muted, TextColor::foreground),
                        ),
                        egui::StrokeKind::Inside,
                    );
                });
                if menu::option(
                    ui,
                    block.background == value,
                    (sample, name.as_str()),
                    &name,
                )
                .clicked()
                {
                    block.background = value;
                    ui.close();
                }
            }
        })
    });
}
