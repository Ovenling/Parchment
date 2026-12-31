//! Present the data the action actually uses. The decision only sends a bool
//! back to the worker, so display formatting can never rewrite the request.
use super::*;
use url::{Position, Url};

pub(super) enum Details {
    Page(Url),
    Query(String),
    Command(String),
    Chats(Vec<String>),
}

// Keep shell line breaks, quotes and backslashes legible. Make invisible
// controls explicit so they cannot disguise parts of a request or log entry.
pub(super) fn visible(input: &str) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\n' => text.push('\n'),
            '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200b}'..='\u{200f}'
            | '\u{061c}'
            | '\u{feff}'
            | '\u{00ad}' => {
                let _ = write!(text, "\\u{{{:x}}}", ch as u32);
            }
            c if c.is_control() => text.extend(c.escape_default()),
            c => text.push(c),
        }
    }
    text
}

impl Details {
    pub(super) fn from_request(request: &jobs::Permission) -> Result<Self> {
        let name = request.name.as_str();
        let args = &request.args;
        match name {
            "read_chat" | "search_chats" => {
                let titles = args["chats"].as_array().context("Missing chat titles")?;
                ensure!(!titles.is_empty(), "No chats selected");
                let titles = titles
                    .iter()
                    .map(|t| t.as_str().map(visible).context("Missing chat title"))
                    .collect::<Result<_>>()?;
                Ok(Self::Chats(titles))
            }
            "browse" => {
                let mut url = crate::bookmarks::bookmark_url(external::input(name, args)?)
                    .context("This web address is invalid or includes credentials.")?;
                url.set_fragment(None);
                Ok(Self::Page(url))
            }
            "web_search" => Ok(Self::Query(visible(external::input(name, args)?))),
            "bash" => Ok(Self::Command(visible(external::input(name, args)?))),
            _ => bail!("Unsupported request"),
        }
    }

    pub(super) fn show(&self, ui: &mut Ui) {
        match self {
            Self::Page(url) => web_page(ui, url),
            Self::Command(cmd) => {
                ui.add(
                    Label::new(RichText::new(cmd).monospace())
                        .wrap()
                        .selectable(true),
                );
            }
            Self::Query(query) => {
                ui.add(Label::new(query).wrap().selectable(true));
            }
            Self::Chats(titles) => {
                for title in titles {
                    ui.horizontal_top(|ui| {
                        ui.add(
                            theme::icon(ui, Icon::MessageSquare, 16.).tint(theme::palette().muted),
                        );
                        ui.add(Label::new(title).wrap().selectable(true));
                    });
                }
            }
        }
    }

    pub(super) fn summary(&self) -> String {
        match self {
            Self::Page(url) => format!("Web page · {}", url.as_str()),
            Self::Query(query) => format!("Web search · {query}"),
            Self::Command(cmd) => format!("Bash command\n{cmd}"),
            Self::Chats(titles) => format!("Earlier chats · {}", titles.join(", ")),
        }
    }
}

fn parameter_name(name: &str) -> String {
    if name.is_empty() {
        return "Unnamed".to_owned();
    }
    if name
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        let mut label = name.replace('_', " ");
        label[..1].make_ascii_uppercase();
        label
    } else {
        visible(name)
    }
}

fn parameter_value(value: &str) -> String {
    if value.is_empty() {
        return "(empty)".to_owned();
    }
    // Humanize comma-separated field names only. Preserve opaque values,
    // coordinates, paths, and identifiers exactly as received.
    if value.contains(',')
        && value.contains('_')
        && value.split(',').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        })
    {
        value.replace('_', " ").replace(',', ", ")
    } else {
        visible(value)
    }
}

fn web_page(ui: &mut Ui, url: &Url) {
    ui.spacing_mut().item_spacing.y = 8.;
    let destination = &url[..Position::AfterPath];
    ui.add(
        Label::new(RichText::new(destination).font(bold(15.)))
            .wrap()
            .selectable(true),
    );
    if url.query().is_none() {
        return;
    }
    ui.separator();
    let wide = ui.available_width() >= 330.;
    let label_width = (ui.available_width() * 0.31).min(135.);
    for (key, value) in url.query_pairs() {
        let label = RichText::new(parameter_name(&key))
            .color(theme::palette().muted)
            .size(13.5);
        let text = Label::new(parameter_value(&value)).selectable(true).wrap();
        if wide {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(label_width, 0.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(label_width);
                        ui.add(Label::new(label).wrap())
                            .on_hover_text(visible(&key));
                    },
                );
                ui.add(text);
            });
        } else {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add(Label::new(label).wrap());
                ui.add(text);
            });
        }
    }
    // Preserve access to the exact query, including duplicate fields, order
    // and original encoding, without asking the user to decipher it first.
    ui.collapsing("Full URL", |ui| {
        ui.add(Label::new(url.as_str()).wrap().selectable(true));
    });
}
