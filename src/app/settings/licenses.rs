//! Offline third-party notices. Only decompress the Cargo inventory if the
//! reader opens Settings → OSS licenses.
use super::*;
use std::sync::LazyLock;

#[derive(Default)]
pub(in crate::app) struct Browser {
    query: String,
    selected: Option<usize>,
}

#[derive(serde::Deserialize)]
struct Notice {
    name: String,
    version: String,
    license: String,
    repository: String,
    text: String,
    arch: Option<String>,
    #[serde(default = "rust_group")]
    group: String,
}

fn rust_group() -> String {
    "Rust dependencies".into()
}

impl Notice {
    fn new(
        group: &'static str,
        name: &str,
        version: &str,
        license: &str,
        repository: &str,
        text: &str,
    ) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            license: license.into(),
            repository: repository.into(),
            text: text.trim().into(),
            arch: None,
            group: group.into(),
        }
    }

    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let keywords = format!(
            "{} {} {} {} {}",
            self.name, self.version, self.group, self.license, self.repository
        )
        .to_lowercase();
        query.split_whitespace().all(|word| keywords.contains(word))
    }

    fn title(&self) -> String {
        if self.version.is_empty() {
            self.name.clone()
        } else {
            format!("{}  {}", self.name, self.version)
        }
    }
}

fn artwork(name: &str, version: &str, license: &str, source: &str, terms: &str) -> Notice {
    let credits = include_str!("../../../assets/icon-catalog/NOTICE.txt");
    let credit = credits
        .split_once(&format!("\n{name}\n\n"))
        .expect("icon attribution")
        .1
        .split("\n\n")
        .next()
        .unwrap();
    Notice::new(
        "Icons and emoji",
        name,
        version,
        license,
        source,
        &format!("{credit}\n\n{terms}"),
    )
}

#[cfg(any(test, target_os = "android"))]
const ANDROID: &[u8] = include_bytes!("../../../assets/licenses/rust/notices-android.json.gz");

fn unpack(bundle: &[u8]) -> Vec<Notice> {
    let decoder = flate2::read::GzDecoder::new(bundle);
    let mut notices: Vec<Notice> =
        serde_json::from_reader(decoder).expect("embedded Cargo notices");
    notices.retain(|n| {
        n.arch
            .as_deref()
            .is_none_or(|arch| arch == std::env::consts::ARCH)
    });
    notices
}

// The native libraries have separate terms from their Rust bindings.
// Keep the full text with each entry so Copy license text works offline.
#[cfg(target_os = "linux")]
fn linux_libraries() -> [Notice; 4] {
    let library = |name, license, source, credits: &str| {
        Notice::new(
            "Linux shared libraries",
            name,
            "",
            license,
            source,
            &format!(
                "{credits}\n{}",
                include_str!("../../../assets/licenses/linux/LGPL-2.1.txt")
            ),
        )
    };
    [
        library(
            "GLib, GObject and GIO",
            "LGPL-2.1-or-later",
            "https://gitlab.gnome.org/GNOME/glib",
            include_str!("../../../assets/licenses/linux/GLib.txt"),
        ),
        library(
            "Pango and PangoCairo",
            "LGPL-2.1-or-later",
            "https://gitlab.gnome.org/GNOME/pango",
            include_str!("../../../assets/licenses/linux/Pango.txt"),
        ),
        library(
            "Cairo and cairo-gobject",
            "LGPL-2.1-only",
            "https://cairographics.org/",
            include_str!("../../../assets/licenses/linux/Cairo.txt"),
        ),
        library(
            "GNU C Library (glibc)",
            "LGPL-2.1-or-later",
            "https://www.gnu.org/software/libc/",
            concat!(
                include_str!("../../../assets/licenses/linux/glibc.txt"),
                "\n",
                include_str!("../../../assets/licenses/linux/glibc-LICENSES.txt"),
            ),
        ),
    ]
}

static NOTICES: LazyLock<Vec<Notice>> = LazyLock::new(|| {
    let mut entries = Vec::new();
    #[cfg(target_os = "linux")]
    entries.extend(linux_libraries());
    entries.extend([
        Notice::new(
            "Fonts",
            "Inter",
            "",
            "SIL OFL 1.1",
            "https://github.com/rsms/inter",
            include_str!("../../../assets/fonts/Inter-OFL.txt"),
        ),
        Notice::new(
            "Fonts",
            "Ubuntu Light",
            "0.83",
            "Ubuntu Font Licence 1.0",
            "https://design.ubuntu.com/font",
            include_str!("../../../assets/fonts/Ubuntu-Light.txt"),
        ),
        Notice::new(
            "Fonts",
            "Hack",
            "3.003",
            "MIT and Bitstream Vera",
            "https://github.com/source-foundry/Hack",
            include_str!("../../../assets/fonts/Hack-Regular.txt"),
        ),
        artwork(
            "Lucide",
            "1.91.0",
            "ISC and MIT (Feather)",
            "https://lucide.dev/license",
            include_str!("../../../assets/icon-catalog/LICENSE-Lucide.txt"),
        ),
        artwork(
            "Twemoji",
            "17.0.3",
            "CC BY 4.0",
            "https://github.com/jdecked/twemoji/releases/tag/v17.0.3",
            include_str!("../../../assets/icon-catalog/LICENSE-Twemoji.txt"),
        ),
        artwork(
            "Unicode data",
            "",
            "Unicode License v3",
            "https://www.unicode.org/license.txt",
            include_str!("../../../assets/icon-catalog/LICENSE-Unicode.txt"),
        ),
        Notice::new(
            "Syntax highlighting",
            "Language definitions",
            "",
            "Various licenses",
            "https://github.com/sharkdp/bat",
            include_str!("../../../assets/syntax/ACKNOWLEDGEMENTS.txt"),
        ),
        #[cfg(target_os = "linux")]
        Notice::new(
            "Native integration",
            "libfido2",
            if cfg!(feature = "native-package") {
                ""
            } else {
                "1.17.0"
            },
            "BSD-2-Clause",
            "https://github.com/Yubico/libfido2",
            include_str!("../../../assets/licenses/libfido2.txt"),
        ),
        #[cfg(all(target_os = "linux", feature = "native-package"))]
        serde_json::from_str(include_str!("../../../assets/licenses/rust/sqlcipher.json"))
            .expect("embedded SQLCipher notice"),
        #[cfg(all(target_os = "linux", not(feature = "native-package")))]
        Notice::new(
            "Native integration",
            "SQLCipher",
            "4.17.0",
            "BSD-3-Clause",
            "https://github.com/sqlcipher/sqlcipher/tree/v4.17.0",
            include_str!("../../../assets/licenses/SQLCipher.txt"),
        ),
    ]);
    #[cfg(target_os = "linux")]
    let bundle = include_bytes!("../../../assets/licenses/rust/notices.json.gz");
    #[cfg(target_os = "android")]
    let bundle = ANDROID;
    #[cfg(windows)]
    let bundle = include_bytes!("../../../assets/licenses/rust/notices-windows.json.gz");
    entries.extend(unpack(bundle));
    entries
});

fn matching(query: &str) -> impl Iterator<Item = (usize, &'static Notice)> {
    let query = query.trim().to_lowercase();
    NOTICES
        .iter()
        .enumerate()
        .filter(move |(_, item)| item.matches(&query))
}

fn header<R>(ui: &mut Ui, draw: impl FnOnce(&mut Ui) -> R) -> R {
    #[cfg(any(target_os = "linux", windows))]
    {
        egui::Frame::NONE
            .inner_margin(ui.spacing().scroll.content_margin)
            .show(ui, draw)
            .inner
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    draw(ui)
}

impl Browser {
    pub(super) fn show(&mut self, ui: &mut Ui) {
        if let Some(index) = self.selected {
            self.detail(ui, &NOTICES[index]);
            return;
        }
        let response = header(ui, |ui| {
            ui.add(theme::search_field(
                &mut self.query,
                "Search components and licenses…",
            ))
            .accessible_name("Search components and licenses")
        });
        let mut group = None;
        let mut rows = Vec::new();
        for (index, item) in matching(&self.query) {
            if group != Some(&item.group) {
                group = Some(&item.group);
                rows.push((index, true));
            }
            rows.push((index, false));
        }
        if rows.is_empty() {
            ui.add_space(8.);
            #[cfg(any(target_os = "linux", windows))]
            let clear = ovenling_ui::empty(
                ui,
                "No matching components",
                "Try another package or license.",
                Some("Clear search"),
            );
            #[cfg(not(any(target_os = "linux", windows)))]
            let clear = {
                hint(ui, "No matching components.");
                ui.button("Clear search").clicked()
            };
            if clear {
                self.query.clear();
                response.request_focus();
            }
            return;
        }
        let mut list = egui::ScrollArea::vertical()
            .id_salt("licenses-list")
            .auto_shrink([false, false]);
        if response.changed() {
            list = list.vertical_scroll_offset(0.);
        }
        ui.spacing_mut().item_spacing.y = 2.;
        let row_height = ui.spacing().interact_size.y.max(36.);
        list.show_rows(ui, row_height, rows.len(), |ui, visible| {
            for &(index, heading) in &rows[visible] {
                let item = &NOTICES[index];
                if heading {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), row_height),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            #[cfg(any(target_os = "linux", windows))]
                            ui.label(ovenling_ui::section_title(ui, &item.group));
                            #[cfg(not(any(target_os = "linux", windows)))]
                            {
                                ui.label(
                                    RichText::new(&item.group)
                                        .font(bold(14.))
                                        .color(theme::palette().accent),
                                );
                                ui.painter().hline(
                                    ui.available_rect_before_wrap().x_range(),
                                    ui.available_rect_before_wrap().center().y,
                                    (1., theme::palette().line),
                                );
                            }
                        },
                    );
                } else {
                    let full_width = ui.available_width();
                    let button = Button::new((
                        RichText::new(&item.name).color(theme::palette().ink),
                        egui::Atom::grow(),
                        RichText::new(&item.license)
                            .size(13.)
                            .color(theme::palette().muted),
                        theme::icon(ui, Icon::ChevronRight, 14.).tint(theme::palette().muted),
                    ))
                    .min_size(vec2(full_width, row_height))
                    .frame_when_inactive(false)
                    .truncate();
                    if ui
                        .add(button)
                        .accessible_name(&item.name)
                        .on_hover_text(item.title())
                        .clicked()
                    {
                        self.selected = Some(index);
                        ui.ctx().request_repaint();
                    }
                }
            }
        });
    }

    fn detail(&mut self, ui: &mut Ui, item: &Notice) {
        let back = header(ui, |ui| {
            ui.horizontal(|ui| {
                let back = ui
                    .add(
                        Button::new((
                            theme::icon(ui, Icon::ChevronLeft, 16.).tint(theme::palette().accent),
                            RichText::new("All licenses").color(theme::palette().accent),
                        ))
                        .frame_when_inactive(false),
                    )
                    .clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog::touch_icon_button(ui, Icon::Copy, "Copy license text", true)
                        .clicked()
                    {
                        ui.ctx().copy_text(item.text.clone());
                    }
                    if !item.repository.is_empty() {
                        ui.hyperlink_to("Source", &item.repository);
                    }
                });
                back
            })
            .inner
        });
        if back || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.selected = None;
            ui.ctx().request_repaint();
            return;
        }
        header(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(item.title()).font(bold(16.))).truncate())
                .on_hover_text(item.title());
            hint(ui, &item.license);
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("license-text", self.selected))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().extra_text_line_spacing += 2.;
                ui.add(
                    egui::Label::new(
                        RichText::new(&item.text)
                            .size(13.5)
                            .color(theme::palette().nav_text),
                    )
                    .selectable(true)
                    .wrap(),
                );
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_libraries_have_separate_searchable_notices() {
        let terms = include_str!("../../../assets/licenses/linux/LGPL-2.1.txt").trim();
        assert!(terms.contains("GNU LESSER GENERAL PUBLIC LICENSE"));
        assert!(terms.contains("6. As an exception"));
        for (name, credit) in [
            ("glib", "Peter Mattis"),
            ("gobject", "Tim Janik"),
            ("gio", "Red Hat"),
            ("pango", "Red Hat Software"),
            ("pangocairo", "1999, 2004 Red Hat"),
            ("cairo-gobject", "University of Southern California"),
            ("glibc", "Regents of the University of California"),
        ] {
            assert!(
                matching(&format!("linux {name} lgpl")).any(|(_, entry)| {
                    entry.text.contains(credit) && entry.text.ends_with(terms)
                }),
                "{name}"
            );
        }
        assert!(matching("rust glib mit").any(|(_, item)| item.name == "glib"));
    }

    #[test]
    fn android_inventory_uses_bundled_libraries_and_native_activity() {
        let notices = unpack(ANDROID);
        assert_eq!(
            notices.iter().any(|n| n.name == "core_detect"),
            cfg!(target_arch = "x86_64")
        );
        for (name, license, text) in [
            ("android-activity", "MIT", "Permission is hereby granted"),
            ("jni", "MIT", "jni-rs contributors"),
            ("ndk", "MIT", "Rust Mobile contributors"),
            ("SQLCipher", "BSD-3-Clause", "ZETETIC LLC"),
            ("OpenSSL", "Apache-2.0", "Apache License"),
        ] {
            let notice = notices.iter().find(|n| n.name == name).unwrap();
            assert_eq!(notice.license, license);
            assert!(notice.text.contains(text));
        }
        assert!(notices.iter().all(|n| !matches!(
            n.name.as_str(),
            "libfido2" | "ashpd" | "smithay-clipboard" | "ovenling-ui"
        )));
    }

    #[test]
    fn embedded_notices_cover_art_fonts_and_the_active_build() {
        assert!(NOTICES.iter().all(|entry| !entry.name.is_empty()
            && !entry.license.is_empty()
            && !entry.text.trim().is_empty()));
        for (query, text) in [
            ("ubuntu", "Copyright 2011 Canonical"),
            ("hack bitstream", "Bitstream Vera"),
            ("Inter SIL", "Inter Project Authors"),
            ("twemoji cc by", "jdecked"),
            ("lucide feather", "Cole Bemis"),
            ("rust egui", "Permission is hereby granted"),
            #[cfg(target_os = "linux")]
            ("smithay-clipboard", "Permission"),
        ] {
            assert!(
                matching(query).any(|(_, item)| item.text.contains(text)),
                "{query}"
            );
        }
        assert!(
            NOTICES
                .iter()
                .all(|item| item.name != "epaint_default_fonts")
        );
        #[cfg(any(target_os = "linux", windows))]
        assert!(NOTICES.iter().any(|item| {
            item.name == "ovenling-ui"
                && item.text.contains(include_str!("../../../LICENSE").trim())
        }));
        #[cfg(not(target_os = "android"))]
        for name in ["ovenling-hotkeys", "ovenling-shortcut-editor"] {
            let notice = NOTICES.iter().find(|n| n.name == name).unwrap();
            assert!(
                notice
                    .text
                    .contains(include_str!("../../../LICENSE").trim())
            );
        }
        #[cfg(target_os = "linux")]
        assert!(
            NOTICES
                .iter()
                .any(|n| n.name == "xx-hotkey-v1" && n.text.contains("Aurelien Brabant"))
        );
        let egui = NOTICES.iter().find(|item| item.name == "egui").unwrap();
        assert_eq!(egui.license, "MIT");
        assert!(!egui.text.contains("Apache License"));
        for name in [
            "aho-corasick",
            "byteorder-lite",
            "csv",
            "csv-core",
            "memchr",
            "same-file",
            "walkdir",
            "if-addrs",
        ] {
            let item = NOTICES.iter().find(|item| item.name == name).unwrap();
            assert_eq!(item.license, "MIT", "{name}");
            assert!(
                item.text
                    .to_lowercase()
                    .contains("permission is hereby granted"),
                "{name}"
            );
            assert!(
                !item.text.to_lowercase().contains("unlicense")
                    && !item.text.contains("LICENSE-BSD"),
                "{name}"
            );
        }
        let encoding = NOTICES
            .iter()
            .find(|item| item.name == "encoding_rs")
            .unwrap();
        assert_eq!(encoding.license, "MIT AND BSD-3-Clause");
        for name in ["moxcms", "pxfm", "ryu", "self_cell"] {
            let item = NOTICES.iter().find(|item| item.name == name).unwrap();
            assert_eq!(item.license, "Apache-2.0");
            assert!(item.text.contains("Apache License") && item.text.contains("Version 2.0"));
            assert!(
                !item.text.contains("LICENSE-BOOST")
                    && !item.text.contains("LICENSE-GPLv2")
                    && !item
                        .text
                        .contains("Neither the name of the copyright holder")
            );
        }
        let dpi = NOTICES.iter().find(|item| item.name == "dpi").unwrap();
        assert_eq!(dpi.license, "Apache-2.0 AND MIT");
    }
}
