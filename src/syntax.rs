//! Syntax coloring for editable code blocks. The editor caches laid-out rows,
//! so parsing runs only when the code or layout changes.

use std::sync::LazyLock;

use eframe::egui::{
    Color32, FontId,
    text::{LayoutJob, TextFormat},
};
use syntect::{
    easy::HighlightLines,
    highlighting::ThemeSet,
    parsing::{SyntaxReference, SyntaxSet},
};

use crate::theme;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

pub use parchment_core::syntax::Language;

/// Grammar lookup and detection belong to the desktop highlighter.
trait Grammar {
    fn syntax(self) -> Option<&'static SyntaxReference>;
    fn aliases(self) -> &'static [&'static str];
    fn detect(text: &str) -> Self;
}

pub trait LanguageExt {
    fn exact_match(self, query: &str) -> bool;
    fn matches(self, query: &str) -> bool;
}

impl Grammar for Language {
    fn syntax(self) -> Option<&'static SyntaxReference> {
        // The enum and ALL are generated in the same order. Resolve exact
        // grammar names just once, including formats without file extensions.
        static GRAMMARS: LazyLock<[Option<&SyntaxReference>; Language::ALL.len()]> =
            LazyLock::new(|| {
                Language::ALL.map(|lang| SYNTAXES.find_syntax_by_name(lang.grammar()))
            });
        GRAMMARS[self as usize]
    }

    fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::Plain => &["text", "plaintext", "none"],
            Self::CSharp => &["csharp", "c sharp"],
            Self::Cpp => &["cplusplus"],
            Self::FSharp => &["fsharp", "f sharp"],
            Self::Go => &["golang"],
            Self::GDScript => &["godot"],
            Self::JavaScript => &["node", "nodejs", "node.js", "mjs", "cjs"],
            Self::Nix => &["nixos"],
            Self::ObjectiveC => &["objc"],
            Self::ObjectiveCpp => &["objcpp"],
            Self::ProtocolBuffers => &["protobuf"],
            Self::RegularExpression => &["regex", "regexp"],
            Self::Shell => &["bash", "shell script", "shellscript", "unix"],
            Self::Sql => &["sqlite", "postgres", "postgresql", "mysql"],
            Self::Tsx => &["jsx", "react"],
            _ => &[],
        }
    }

    // Prefer specific markers over shared keywords such as "import", "let"
    // and "func". Never feed an entire paste to the detector during typing.
    fn detect(text: &str) -> Self {
        let snippet = text[..text.floor_char_boundary(2048)].trim_start();
        if snippet.starts_with(['{', '['])
            && (snippet[1..].trim_start().starts_with('"')
                || serde_json::from_str::<serde::de::IgnoredAny>(snippet).is_ok())
        {
            return Self::Json;
        }
        let first = snippet.lines().next().unwrap_or_default().trim_end();
        if first.starts_with("#!") {
            for (interpreter, language) in [
                ("python", Self::Python),
                ("node", Self::JavaScript),
                ("ruby", Self::Ruby),
                ("perl", Self::Perl),
                ("lua", Self::Lua),
                ("fish", Self::Fish),
                ("sh", Self::Shell),
            ] {
                if first.contains(interpreter) {
                    return language;
                }
            }
        }
        if first.starts_with('[') && first.ends_with(']') && snippet.contains('=') {
            return Self::Toml;
        }
        if snippet.contains("nixpkgs")
            || snippet.contains("pkgs.")
            || snippet.starts_with('{')
                && (snippet.contains("}:") || snippet.contains(" = ") && snippet.contains(';'))
        {
            return Self::Nix;
        }
        if snippet.contains("@import(\"std\")") || snippet.contains("pub fn main() !void") {
            return Self::Zig;
        }
        if snippet.contains("extends Node") || snippet.contains("func _ready(") {
            return Self::GDScript;
        }
        for line in snippet.lines().take(12).map(str::trim_start) {
            let starts = |prefixes: &[&str]| prefixes.iter().any(|p| line.starts_with(p));
            if starts(&[
                "fn ",
                "pub fn ",
                "use ",
                "impl ",
                "#[",
                "let mut ",
                "println!",
                "async fn ",
            ]) {
                return Self::Rust;
            }
            if line.starts_with("<?php") {
                return Self::Php;
            }
            if line.starts_with("<?xml") {
                return Self::Xml;
            }
            if line.starts_with("<template>") {
                return Self::Vue;
            }
            if line.starts_with('<') && line.contains('>') {
                return Self::Html;
            }
            let word = line.split_whitespace().next().unwrap_or_default();
            match word {
                "FROM" | "COPY" | "WORKDIR" | "ENTRYPOINT" | "RUN" => return Self::Dockerfile,
                "resource" | "provider" | "terraform" if line.contains('{') => {
                    return Self::Terraform;
                }
                "query" | "mutation" | "subscription" if line.contains('{') => {
                    return Self::GraphQL;
                }
                "defmodule" | "defp" => return Self::Elixir,
                "fun" | "suspend" | "@Composable" => return Self::Kotlin,
                "func" if line.contains("->") || line.contains("_ ") => return Self::Swift,
                "func" => return Self::Go,
                "interface" | "type" | "enum" => return Self::TypeScript,
                "const" | "let" | "var" | "function" | "export" => {
                    if starts(&["export interface ", "export type "])
                        || line
                            .split('=')
                            .next()
                            .is_some_and(|left| left.contains(':'))
                    {
                        return Self::TypeScript;
                    }
                    if line.contains("=>") && line.contains("</") {
                        return Self::Tsx;
                    }
                    return Self::JavaScript;
                }
                "import" if line.contains(" from ") => return Self::JavaScript,
                "import" if line.contains("SwiftUI") || line.contains("Foundation") => {
                    return Self::Swift;
                }
                "import" if starts(&["import java.", "import javax."]) => return Self::Java,
                "import" if starts(&["import 'package:", "import 'dart:"]) => return Self::Dart,
                "def" | "from" | "import" => return Self::Python,
                "echo" | "cd" | "sudo" | "curl" | "git" | "cargo" | "$" => return Self::Shell,
                "puts" | "require" | "require_relative" => return Self::Ruby,
                "local" => return Self::Lua,
                _ => {}
            }
            if starts(&["console.", "document."]) || line.contains("=>") {
                return Self::JavaScript;
            }
            if starts(&["async def ", "print(", "if __name__"]) {
                return Self::Python;
            }
            if line.starts_with("set -") {
                return Self::Shell;
            }
            if starts(&["#include", "int main("]) {
                return if snippet.contains("std::") || snippet.contains("<iostream>") {
                    Self::Cpp
                } else {
                    Self::C
                };
            }
            if line.starts_with("package main") {
                return Self::Go;
            }
            if starts(&["using System", "Console."]) {
                return Self::CSharp;
            }
            if starts(&["public class ", "public static ", "System.out."]) {
                return Self::Java;
            }
            if starts(&["diff --git ", "@@ ", "--- a/"]) {
                return Self::Diff;
            }
            if line.contains('{') && snippet.contains(':') {
                return Self::Css;
            }
            if matches!(
                word.to_ascii_lowercase().as_str(),
                "select" | "insert" | "update" | "delete" | "create" | "alter" | "drop" | "with"
            ) {
                return Self::Sql;
            }
        }
        if first == "---" || first.ends_with(':') && snippet.contains("\n  ") {
            return Self::Yaml;
        }
        if first.starts_with("# ") || first.starts_with("## ") {
            return Self::Markdown;
        }
        Self::Plain
    }
}

impl LanguageExt for Language {
    /// Rank complete extensions and aliases above partial name matches, e.g.
    /// searching for "js" should show JavaScript before JSON.
    fn exact_match(self, query: &str) -> bool {
        let query = query.trim().trim_start_matches('.');
        self.label().eq_ignore_ascii_case(query)
            || self
                .aliases()
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(query))
            || self.syntax().is_some_and(|syntax| {
                syntax
                    .file_extensions
                    .iter()
                    .any(|ext| ext.trim_start_matches('.').eq_ignore_ascii_case(query))
            })
    }

    fn matches(self, query: &str) -> bool {
        let query = query.trim().trim_start_matches('.').to_ascii_lowercase();
        query.is_empty()
            || self.label().to_ascii_lowercase().contains(&query)
            || self.aliases().iter().any(|alias| alias.contains(&query))
            || self.exact_match(&query)
    }
}

// Avoid expensive matches on very large pastes and minified files.
// The full text remains editable when syntax coloring is skipped.
pub(crate) fn can_highlight(language: Language, text: &str) -> bool {
    !text.is_empty()
        && language != Language::Plain
        && text.len() <= 32 * 1024
        && !text.lines().any(|line| line.len() > 2048)
}

pub fn highlight(language: Language, text: &str, font: FontId) -> LayoutJob {
    let format = |color| TextFormat {
        font_id: font.clone(),
        line_height: Some(font.size * 1.44),
        color,
        ..Default::default()
    };
    let plain = || LayoutJob::simple_format(text.to_owned(), format(theme::palette().ink));

    if !can_highlight(language, text) {
        return plain();
    }
    let language = if language == Language::Auto {
        Language::detect(text)
    } else {
        language
    };
    if language == Language::Plain {
        return plain();
    }
    let Some(syntax) = language.syntax() else {
        return plain();
    };
    // Keep comment and literal colors readable on the surrounding code surface.
    let (scheme, ink, weight) = if theme::light() {
        ("InspiredGitHub", Color32::BLACK, 0.33)
    } else {
        ("base16-ocean.dark", Color32::WHITE, 0.18)
    };
    let mut highlighter = HighlightLines::new(syntax, &THEMES.themes[scheme]);
    let mut job = LayoutJob::default();
    for line in text.split_inclusive('\n') {
        let Ok(spans) = highlighter.highlight_line(line, &SYNTAXES) else {
            return plain();
        };
        for (style, token) in spans {
            let fg = style.foreground;
            let color = Color32::from_rgb(fg.r, fg.g, fg.b).lerp_to_gamma(ink, weight);
            job.append(token, 0.0, format(color));
        }
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::epaint::text::ByteRangeExt;

    #[test]
    fn picker_covers_all_visible_grammars_with_stable_names() {
        let visible = SYNTAXES.syntaxes().iter().filter(|s| !s.hidden).count();
        assert_eq!(Language::ALL.len(), visible + 1); // Auto has no grammar.
        let mut names = std::collections::HashSet::new();
        for language in Language::ALL {
            assert!(names.insert(language.label()));
            if language != Language::Auto {
                let syntax = language
                    .syntax()
                    .unwrap_or_else(|| panic!("{}", language.label()));
                assert!(!syntax.hidden && syntax.name == language.grammar());
            }
            let serialized = serde_json::to_string(&language).unwrap();
            assert_eq!(
                serde_json::from_str::<Language>(&serialized).unwrap(),
                language
            );
        }
        assert_eq!(Language::TypeScript.syntax().unwrap().name, "TypeScript");
    }

    #[test]
    fn searches_extensions_aliases_and_display_names() {
        for (query, language) in [
            (".TF", Language::Terraform),
            ("kt", Language::Kotlin),
            ("Rs", Language::Rust),
            ("csharp", Language::CSharp),
            ("c++", Language::Cpp),
            ("GODOT", Language::GDScript),
            ("bash", Language::Shell),
            ("tsx", Language::Tsx),
            ("JavaS", Language::JavaScript),
            ("yml", Language::Yaml),
            ("nixos", Language::Nix),
        ] {
            assert!(language.matches(query), "{query}");
        }
        assert!(!Language::JavaScript.matches("ts"));
        assert!(Language::JavaScript.exact_match(".JS"));
        assert!(!Language::Json.exact_match("js"));
        assert!(Language::TypeScript.exact_match("ts"));
        assert!(!Language::Tsx.exact_match("ts"));
    }

    #[test]
    fn auto_recognizes_common_snippets() {
        for (text, language) in [
            ("#!/usr/bin/env bash\necho ok", Language::Shell),
            ("// Example\nfn main() {}", Language::Rust),
            ("def greet():\n    print('👋')", Language::Python),
            ("const sum = (x, y) => x + y", Language::JavaScript),
            (r#"{"ключ": "значение"}"#, Language::Json),
            ("SELECT * FROM notes", Language::Sql),
            ("<div>Hello</div>", Language::Html),
            (".title { color: red; }", Language::Css),
            (
                "import SwiftUI\nstruct ContentView: View {}",
                Language::Swift,
            ),
            ("fun main() { println(42) }", Language::Kotlin),
            (
                "export interface Book { title: string }",
                Language::TypeScript,
            ),
            ("const n: number = 42", Language::TypeScript),
            ("[package]\nname = \"parchment\"", Language::Toml),
            ("{ pkgs, ... }: { packages = [ pkgs.git ]; }", Language::Nix),
            ("FROM scratch\nCOPY . /app", Language::Dockerfile),
            ("extends Node\nfunc _ready():", Language::GDScript),
            ("pub fn main() !void {}", Language::Zig),
            ("Just a note", Language::Plain),
        ] {
            assert_eq!(Language::detect(text), language);
        }
    }

    #[test]
    fn day_and_night_highlighting_keep_tokens_readable() {
        let source = "let name = \"Ada\"; // code";
        for style in [theme::Theme::Graphite, theme::Theme::Porcelain] {
            theme::with_palette(style.palette(), || {
                let job = highlight(Language::Rust, source, FontId::monospace(14.0));
                assert_eq!(job.text, source);
                assert!(job.sections.len() > 1);
                for section in job.sections {
                    assert_eq!(
                        section.format.color.intensity() < theme::palette().sidebar.intensity(),
                        style.light()
                    );
                }
            });
        }
    }

    #[test]
    fn added_grammars_color_code_without_changing_the_text() {
        for (language, text) in [
            (Language::TypeScript, "const name: string = 'Ada';"),
            (Language::Kotlin, "fun main() { println(\"Hello\") }"),
            (Language::Swift, "let answer: Int = 42"),
            (Language::Nix, "{ pkgs, ... }: { enabled = true; }"),
            (Language::Toml, "[package]\nname = \"parchment\""),
        ] {
            let job = highlight(language, text, FontId::monospace(14.0));
            assert_eq!(job.text, text);
            assert!(job.sections.len() > 1, "{language:?}");
        }
    }

    #[test]
    fn multiline_highlighting_preserves_unicode_and_line_endings() {
        let text = "/* first line\r\nfn still_a_comment() */\nlet greeting = \"👋 Здраво\";\n";
        let job = highlight(Language::Rust, text, FontId::monospace(14.0));
        assert_eq!(job.text, text);
        assert!(job.sections.len() > 2);
        let color_of = |word: &str| {
            job.sections
                .iter()
                .find(|s| s.byte_range.slice(text).contains(word))
                .unwrap()
                .format
                .color
        };
        assert_eq!(color_of("first"), color_of("still_a_comment"));
        assert_ne!(color_of("first"), color_of("let"));
    }

    #[test]
    fn empty_and_oversized_blocks_keep_the_editor_font_and_text() {
        for text in ["", &"日".repeat(2048), &"x\n".repeat(18_000)] {
            let job = highlight(Language::Python, text, FontId::monospace(15.0));
            assert_eq!(job.text, text);
            assert_eq!(job.sections.len(), 1);
            assert_eq!(job.sections[0].format.font_id, FontId::monospace(15.0));
        }
    }
}
