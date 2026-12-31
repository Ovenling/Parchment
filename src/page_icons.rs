use std::sync::Arc;

use eframe::egui::{self, Button, Color32, Image, Response, Ui, Vec2};

use crate::{
    dialog,
    icon_catalog::{self, Artwork, CatalogIcon, INDEX},
    images::{self, Target},
    menu,
    model::Page,
    theme::{self, Icon},
};

// Keep only recently displayed textures. Scrolling past thousands of emoji
// must not leave thousands of textures in graphics memory.
type Textures = egui::cache::FramePublisher<egui::Id, egui::TextureHandle>;

fn texture(ui: &Ui, key: &str, size: f32) -> Option<egui::TextureHandle> {
    let artwork = INDEX.get(key).map(|icon| icon.artwork);
    // Only SVG textures depend on the requested physical pixel size.
    let side = if matches!(artwork, Some(Artwork::Twemoji)) {
        ((size * ui.ctx().pixels_per_point()).ceil() as u32).clamp(1, 256)
    } else {
        0
    };
    let id = egui::Id::unique(("page-icon", key, side));
    let cached = ui.memory_mut(|m| m.caches.cache::<Textures>().get(&id).cloned());
    let texture = match cached {
        Some(texture) => texture,
        None => {
            let pixels = match artwork {
                Some(Artwork::Twemoji) => crate::twemoji::image(ui, key, side)?,
                Some(Artwork::Lucide(png)) => {
                    let image = eframe::icon_data::from_png_bytes(png).ok()?;
                    egui::ColorImage::from_rgba_unmultiplied(
                        [image.width as usize, image.height as usize],
                        &image.rgba,
                    )
                }
                None => images::custom_icon(key)?,
            };
            ui.ctx().load_texture(
                "page-icon",
                pixels,
                egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)),
            )
        }
    };
    ui.memory_mut(|m| m.caches.cache::<Textures>().set(id, texture.clone()));
    Some(texture)
}

// A page/database icon is a single persisted string. A colored Lucide icon
// uses "slug#rrggbb". UTF-8 emoji, custom data URLs and normal slugs retain
// their original keys. Color is applied at paint time so all tints reuse one
// texture.
fn split_color(key: &str) -> (&str, Option<Color32>) {
    if !key.starts_with("data:")
        && key.is_ascii()
        && let Some((slug, rgb)) = key.split_once('#')
        && rgb.len() == 6
        && INDEX.contains_key(slug)
        && let Ok(color) = Color32::from_hex(&key[slug.len()..])
    {
        return (slug, Some(color));
    }
    (key, None)
}

fn colored_key(key: &str, color: Color32) -> Arc<str> {
    format!("{key}#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b()).into()
}

// The picker stores bright RGB swatches. Adapt their value only while painting,
// so opening a page on a differently themed device cannot change its icon key.
fn visible_swatch(color: Color32) -> Color32 {
    if theme::light() && color.intensity() > 0.55 {
        color.lerp_to_gamma(Color32::BLACK, 0.38)
    } else {
        color
    }
}

pub fn image(
    ui: &Ui,
    key: Option<&str>,
    fallback: Icon,
    size: f32,
    tint: Color32,
) -> Image<'static> {
    let Some(key) = key else {
        return theme::icon(ui, fallback, size).tint(tint);
    };
    let (key, color) = split_color(key);
    let Some(texture) = texture(ui, key, size) else {
        return theme::icon(ui, fallback, size).tint(tint);
    };
    let image = Image::from_texture(egui::load::SizedTexture::new(
        texture.id(),
        Vec2::splat(size),
    ));
    if key.is_ascii() && !key.starts_with("data:") {
        image.tint(color.map_or(tint, visible_swatch))
    } else {
        image
    }
}

pub fn button(ui: &mut Ui, page: &mut Page, size: f32, tint: Color32) -> Response {
    let icon = image(ui, page.icon.as_deref(), Icon::FileText, size, tint);
    if page.locked {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::splat(size + 6.0), egui::Sense::hover());
        icon.paint_at(ui, rect.shrink(3.0));
        return response.on_hover_text("Page is locked");
    }
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = Vec2::splat(3.0);
            ui.add(
                Button::image(icon)
                    .min_size(Vec2::splat(size + 6.0))
                    .frame_when_inactive(false),
            )
        })
        .inner
        .accessible_name(format!("Change icon for {}", page.display_title()))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let popup = egui::Popup::menu(&response)
        .style(menu::style)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .gap(4.0)
        .show(|ui| picker(ui, &mut page.icon, Target::PageIcon(page.id)));
    if popup.is_none() {
        response.on_hover_text("Change icon")
    } else {
        response
    }
}

pub fn submenu(ui: &mut Ui, selected: &mut Option<Arc<str>>, target: Target) {
    menu::form_submenu(ui, Icon::Shapes, "Icon", |ui| picker(ui, selected, target));
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Library {
    #[default]
    Emoji,
    Lucide,
}

impl Library {
    fn entries(self) -> &'static [CatalogIcon] {
        match self {
            Self::Emoji => icon_catalog::emoji(),
            Self::Lucide => icon_catalog::lucide(),
        }
    }
}

fn matches(entry: &CatalogIcon, query: &str) -> bool {
    query.split_whitespace().all(|word| {
        entry.key.contains(word)
            || entry.key.trim_end_matches('\u{fe0f}') == word.trim_end_matches('\u{fe0f}')
            || entry.keywords.contains(word)
            || entry.name.to_ascii_lowercase().contains(word)
    })
}

#[derive(Clone, Default)]
struct Search {
    tab: Library,
    query: String,
    color: Option<ColorPicker>,
}

#[derive(Clone)]
struct ColorPicker {
    icon: CatalogIcon,
    current: Option<Color32>,
}

enum ColorAction {
    Back,
    Choose(Arc<str>),
}

impl ColorPicker {
    fn show(&self, ui: &mut Ui) -> Option<ColorAction> {
        const COLORS: [(&str, Color32); 12] = [
            ("Red", Color32::from_rgb(255, 116, 123)),
            ("Orange", Color32::from_rgb(255, 161, 98)),
            ("Yellow", Color32::from_rgb(255, 211, 99)),
            ("Lime", Color32::from_rgb(193, 222, 101)),
            ("Green", Color32::from_rgb(102, 216, 142)),
            ("Mint", Color32::from_rgb(94, 223, 198)),
            ("Sky", Color32::from_rgb(104, 209, 250)),
            ("Blue", Color32::from_rgb(137, 175, 255)),
            ("Lavender", Color32::from_rgb(166, 152, 255)),
            ("Purple", Color32::from_rgb(201, 138, 252)),
            ("Pink", Color32::from_rgb(255, 139, 198)),
            ("Gray", Color32::from_rgb(170, 181, 198)),
        ];
        let mut action = None;
        let key = self.icon.key;
        ui.horizontal(|ui| {
            if dialog::icon_button(ui, Icon::ChevronLeft, "Back to icons", true).clicked() {
                action = Some(ColorAction::Back);
            }
            ui.add(
                egui::Label::new(egui::RichText::new(self.icon.name).font(theme::bold(14.0)))
                    .truncate(),
            )
            .on_hover_text(self.icon.name);
        });
        ui.add_space(3.0);
        for row in COLORS.chunks(6) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for &(name, color) in row {
                    let preview = image(ui, Some(key), Icon::FileText, 22.0, visible_swatch(color));
                    if ui
                        .add(
                            Button::image(preview)
                                .min_size(Vec2::new(43.0, 38.0))
                                .selected(self.current == Some(color))
                                .frame_when_inactive(self.current == Some(color)),
                        )
                        .accessible_name(name)
                        .on_hover_text(name)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        action = Some(ColorAction::Choose(colored_key(key, color)));
                    }
                }
            });
        }
        ui.add_space(3.0);
        ui.separator();
        if ui
            .add(
                Button::new((
                    image(ui, Some(key), Icon::FileText, 18.0, theme::palette().ink),
                    "Default color",
                ))
                .gap(8.0)
                .min_size(Vec2::new(ui.available_width(), 30.0)),
            )
            .clicked()
        {
            action = Some(ColorAction::Choose(Arc::from(key)));
        }
        action
    }
}

fn picker(ui: &mut Ui, selected: &mut Option<Arc<str>>, target: Target) {
    const COLUMNS: usize = 8;
    const SIDE: f32 = 34.0;
    let id = ui.make_persistent_id("page-icon-picker");
    let search_id = id.with("query");
    let (current_key, current_color) = split_color(selected.as_deref().unwrap_or_default());
    let fresh = ui.ctx().read_response(search_id).is_none();
    let mut state = if fresh {
        Search {
            tab: if current_key.is_ascii() && INDEX.contains_key(current_key) {
                Library::Lucide
            } else {
                Library::Emoji
            },
            ..Default::default()
        }
    } else {
        ui.data(|d| d.get_temp::<Search>(id)).unwrap_or_default()
    };
    ui.set_width(303.0);
    ui.spacing_mut().item_spacing.y = 5.0;
    ui.visuals_mut().text_edit_bg_color = Some(theme::palette().paper);
    let previous = state.tab;
    dialog::segmented(
        ui,
        &mut state.tab,
        &[
            (Library::Emoji, "Emoji", None),
            (Library::Lucide, "Lucide", None),
        ],
    );
    let search = ui
        .add(theme::search_field(&mut state.query, "Search icons").id(search_id))
        .accessible_name("Search icons");
    if fresh || previous != state.tab {
        search.request_focus();
    }
    if previous != state.tab || search.changed() {
        state.color = None;
    }
    if search.has_focus() {
        ui.data_mut(|d| d.insert_temp(search.id.with("icon-search-focus"), true));
    }
    let query = state.query.trim().to_lowercase();
    let library = state.tab.entries();
    let mut filtered = Vec::new();
    let items = if query.is_empty() {
        library
    } else {
        filtered.extend(
            library
                .iter()
                .copied()
                .filter(|entry| matches(entry, &query)),
        );
        filtered.sort_by_key(|entry| {
            if entry.key == query || entry.name.eq_ignore_ascii_case(&query) {
                0
            } else if entry.name.to_ascii_lowercase().starts_with(&query) {
                1
            } else {
                2
            }
        });
        filtered.as_slice()
    };
    let select = |key: &str| {
        if key == current_key
            && let Some(icon) = selected.as_ref()
        {
            icon.clone()
        } else {
            Arc::from(key)
        }
    };
    let mut choice = None;
    if state.color.is_none() && search.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    {
        choice = items.first().map(|item| select(item.key));
    }
    let height = (ui.ctx().content_rect().height() - 180.0).clamp(76.0, 220.0);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(id.with("grid"))
        .max_height(height)
        .auto_shrink([false, false]);
    if fresh || search.changed() || previous != state.tab {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    if let Some(palette) = &state.color {
        let action = egui::ScrollArea::vertical()
            .id_salt(id.with("palette"))
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| palette.show(ui))
            .inner;
        match action {
            Some(ColorAction::Back) => {
                state.color = None;
                search.request_focus();
            }
            Some(ColorAction::Choose(icon)) => choice = Some(icon),
            None => {}
        }
    } else {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(2.0);
            ui.spacing_mut().button_padding = Vec2::splat(3.0);
            ui.spacing_mut().interact_size = Vec2::splat(SIDE);
            scroll.show_rows(
                ui,
                SIDE,
                items.len().div_ceil(COLUMNS).max(1),
                |ui, rows| {
                    if items.is_empty() {
                        ui.weak("No matching icons");
                        return;
                    }
                    for row in rows {
                        ui.horizontal(|ui| {
                            let start = row * COLUMNS;
                            for entry in &items[start..(start + COLUMNS).min(items.len())] {
                                let size = if state.tab == Library::Emoji {
                                    23.0
                                } else {
                                    19.0
                                };
                                let current = entry.key == current_key;
                                let color = current.then_some(current_color).flatten();
                                let icon = image(
                                    ui,
                                    Some(entry.key),
                                    Icon::FileText,
                                    size,
                                    color.map_or(theme::palette().ink, visible_swatch),
                                );
                                let response = ui
                                    .add(
                                        Button::image(icon)
                                            .min_size(Vec2::splat(SIDE))
                                            .selected(current)
                                            .frame_when_inactive(current),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .accessible_name(entry.name);
                                if response.clicked() {
                                    choice = Some(select(entry.key));
                                } else if state.tab == Library::Lucide
                                    && response.secondary_clicked()
                                {
                                    state.color = Some(ColorPicker {
                                        icon: *entry,
                                        current: color,
                                    });
                                    search.surrender_focus();
                                }
                                if state.tab == Library::Lucide {
                                    response.on_hover_ui(|ui| {
                                        ui.label(entry.name);
                                        ui.weak("Right-click to choose a color");
                                    });
                                } else {
                                    response.on_hover_text(entry.name);
                                }
                            }
                        });
                    }
                },
            );
        });
    }
    ui.data_mut(|data| data.insert_temp(id, state));
    ui.separator();
    ui.horizontal(|ui| {
        if ui
            .add(Button::new((
                theme::icon(ui, Icon::Image, 16.0).tint(theme::palette().muted),
                "Choose image…",
            )))
            .clicked()
        {
            target.choose(ui);
            ui.close();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    selected.is_some(),
                    Button::new((
                        theme::icon(ui, Icon::Undo, 15.0).tint(theme::palette().muted),
                        "Default icon",
                    )),
                )
                .clicked()
            {
                *selected = None;
                ui.close();
            }
        });
    });
    if let Some(key) = choice {
        *selected = Some(key);
        ui.close();
    }
}

pub fn searching(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused()).is_some_and(|id| {
        ctx.data(|d| d.get_temp::<bool>(id.with("icon-search-focus")))
            .unwrap_or_default()
    })
}

#[test]
fn emoji_textures_follow_display_size_and_leave_other_icons_unchanged() {
    egui::Context::default()
        .run_ui(Default::default(), |ui| {
            let small = texture(ui, "👩🏽‍💻", 18.0).unwrap();
            assert_eq!(small.size(), [18; 2]);
            assert_eq!(small.id(), texture(ui, "👩🏽‍💻", 18.0).unwrap().id());
            assert_eq!(texture(ui, "👩🏽‍💻", 72.0).unwrap().size(), [72; 2]);
            assert_eq!(
                texture(ui, "book-open", 18.0).unwrap().id(),
                texture(ui, "book-open", 72.0).unwrap().id()
            );
            assert!(texture(ui, "👩🏽‍💻👩🏽‍💻", 18.0).is_none());
        })
        .drop_without_applying_deltas();
}

#[test]
fn search_accepts_emoji_sequences_lucide_names_and_alternate_spellings() {
    assert!(matches(INDEX["👩🏽‍💻"], "👩🏽‍💻"));
    assert!(matches(INDEX["❤️"], "❤"));
    assert!(matches(INDEX["book-open"], "book open"));
    assert!(matches(INDEX["house"], "home"));
    assert!(matches(INDEX["square-code"], "code-square"));
}

#[test]
fn colored_icons_roundtrip_without_affecting_other_icon_kinds() -> anyhow::Result<()> {
    use crate::{database::Collection, model::Workspace, storage::Store};

    let directory = tempfile::tempdir()?;
    let path = directory.path().join("colors.sqlite3");
    let (mut store, empty, _) = Store::open(&path)?;
    let mut workspace = Workspace::default();
    let page = workspace.add_page("Books", None);
    let mut db = Collection::new("Library");
    let id = db.id;
    let tint = Color32::from_rgb(51, 213, 181);
    db.icon = Some(colored_key("book-open", tint));
    workspace.pages.get_mut(&page).unwrap().icon = db.icon.clone();
    workspace.collections.insert(id, db);
    store.save(&empty, &workspace, Some(page))?;
    drop(store);
    let (_, reopened, _) = Store::open(&path)?;
    let icon = &reopened.pages[&page].icon;
    assert_eq!(*icon, reopened.collections[&id].icon);
    let (slug, color) = split_color(icon.as_deref().unwrap());
    assert_eq!((slug, color), ("book-open", Some(tint)));
    assert_eq!(split_color(slug), ("book-open", None));
    for other in ["#️⃣", "🧡", "data:image/png;base64,abcd", "house#abcdefg"] {
        assert_eq!(split_color(other), (other, None));
    }
    Ok(())
}

#[test]
fn icon_search_placeholder_and_typed_text_share_a_baseline() {
    let ctx = egui::Context::default();
    theme::configure(&ctx);
    let hint = "Search icons";
    let draw = |value: &str| {
        let mut text = value.to_owned();
        let mut caret = egui::Pos2::ZERO;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            menu::style(ui.style_mut());
            ui.set_width(303.0);
            let field = theme::search_field(&mut text, hint).show(ui);
            caret = field.galley_pos;
        });
        let painted = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == hint => {
                    let row = &t.galley.rows[0];
                    let baseline = t.pos.y + row.pos.y + row.glyphs[0].pos.y;
                    Some((t.pos.x, baseline.round(), row.glyphs[0].line_height))
                }
                _ => None,
            })
            .unwrap();
        output.drop_without_applying_deltas();
        (painted, caret)
    };
    let (placeholder, empty_caret) = draw("");
    let (typed, filled_caret) = draw(hint);
    assert_eq!(placeholder, typed);
    assert_eq!(empty_caret, filled_caret);
}
