//! Syntax sets for Scribe's highlighting and Satchel's text previews: bat's grammars and
//! themes through `two-face` (TOML, Nix, YAML, INI, shell, Rust, Markdown, diff and the rest
//! that syntect's own set lacks), loaded once, plus a haiiro theme in the design system's
//! palette. Regexes are fancy-regex (pure Rust), so no oniguruma is built.

use std::path::Path;
use std::sync::OnceLock;

pub use syntect;
use syntect::highlighting::{
    Color, FontStyle, ScopeSelectors, StyleModifier, Theme, ThemeItem, ThemeSettings,
};
use syntect::parsing::{SyntaxReference, SyntaxSet};

/// The haiiro palette (`haiiro_iced::tokens::palette`), kept here so this module needs no iced.
pub mod palette {
    pub const BASE: u32 = 0x191724;
    pub const SURFACE: u32 = 0x1f1d2e;
    pub const OVERLAY: u32 = 0x26233a;
    pub const MUTED: u32 = 0x6e6a86;
    pub const SUBTLE: u32 = 0x908caa;
    pub const TEXT: u32 = 0xe0def4;
    pub const LOVE: u32 = 0xeb6f92;
    pub const GOLD: u32 = 0xf6c177;
    pub const ROSE: u32 = 0xebbcba;
    pub const PINE: u32 = 0x31748f;
    pub const FOAM: u32 = 0x9ccfd8;
    pub const IRIS: u32 = 0xc4a7e7;
    pub const HIGHLIGHT_LOW: u32 = 0x21202e;
    pub const HIGHLIGHT_MED: u32 = 0x403d52;
    pub const HIGHLIGHT_HIGH: u32 = 0x524f67;
}

/// Every grammar (with newlines in the matched text, as `HighlightLines` wants).
pub fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// bat's themes, by name (`two_face::theme::EmbeddedThemeName`).
pub fn themes() -> &'static two_face::theme::EmbeddedLazyThemeSet {
    static SET: OnceLock<two_face::theme::EmbeddedLazyThemeSet> = OnceLock::new();
    SET.get_or_init(two_face::theme::extra)
}

/// The grammar for a file: by name and extension, then by its first line (`#!/usr/bin/env
/// nu`, `<?xml`), else plain text.
pub fn find(path: &Path, first_line: &str) -> &'static SyntaxReference {
    let set = syntaxes();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    set.find_syntax_by_extension(name)
        .or_else(|| {
            path.extension()
                .and_then(|e| e.to_str())
                .and_then(|e| set.find_syntax_by_extension(e))
        })
        .or_else(|| set.find_syntax_by_first_line(first_line))
        .unwrap_or_else(|| set.find_syntax_plain_text())
}

/// The grammar for a mime type's usual extension or name (`text/x-nix` → Nix), if any.
pub fn find_by_token(token: &str) -> Option<&'static SyntaxReference> {
    syntaxes().find_syntax_by_token(token)
}

const fn rgb(v: u32) -> Color {
    Color {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
        a: 0xff,
    }
}

/// The haiiro theme: Rosé Pine's roles in the design system's tokens.
pub fn haiiro() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        use palette::*;
        let item = |scopes: &str, fg: u32, style: Option<FontStyle>| ThemeItem {
            scope: scopes.parse::<ScopeSelectors>().expect("valid scope selector"),
            style: StyleModifier {
                foreground: Some(rgb(fg)),
                background: None,
                font_style: style,
            },
        };
        Theme {
            name: Some("haiiro".into()),
            author: Some("hecate".into()),
            settings: ThemeSettings {
                foreground: Some(rgb(TEXT)),
                background: Some(rgb(BASE)),
                caret: Some(rgb(TEXT)),
                line_highlight: Some(rgb(HIGHLIGHT_LOW)),
                selection: Some(rgb(HIGHLIGHT_MED)),
                selection_foreground: Some(rgb(TEXT)),
                gutter: Some(rgb(BASE)),
                gutter_foreground: Some(rgb(MUTED)),
                find_highlight: Some(rgb(GOLD)),
                find_highlight_foreground: Some(rgb(BASE)),
                guide: Some(rgb(OVERLAY)),
                active_guide: Some(rgb(HIGHLIGHT_HIGH)),
                misspelling: Some(rgb(LOVE)),
                ..Default::default()
            },
            scopes: vec![
                item(
                    "comment, punctuation.definition.comment",
                    MUTED,
                    Some(FontStyle::ITALIC),
                ),
                item("string, punctuation.definition.string", GOLD, None),
                item(
                    "constant.character.escape, constant.other.placeholder",
                    PINE,
                    None,
                ),
                item("constant, constant.numeric, constant.language", ROSE, None),
                item("keyword, storage, keyword.control", PINE, None),
                item(
                    "keyword.operator, punctuation.separator, punctuation.accessor",
                    SUBTLE,
                    None,
                ),
                item(
                    "entity.name.function, support.function, meta.function-call",
                    ROSE,
                    None,
                ),
                item(
                    "entity.name.type, entity.name.class, support.type, storage.type",
                    FOAM,
                    None,
                ),
                item("entity.name.tag, meta.tag", FOAM, None),
                item("entity.other.attribute-name", IRIS, None),
                item(
                    "variable.parameter, variable.other.member",
                    IRIS,
                    Some(FontStyle::ITALIC),
                ),
                item("variable, meta.definition.variable", TEXT, None),
                item("entity.name.section, markup.heading", IRIS, Some(FontStyle::BOLD)),
                item("markup.bold", GOLD, Some(FontStyle::BOLD)),
                item("markup.italic", ROSE, Some(FontStyle::ITALIC)),
                item(
                    "markup.underline.link, string.other.link",
                    FOAM,
                    Some(FontStyle::UNDERLINE),
                ),
                item("markup.inserted", FOAM, None),
                item("markup.deleted", LOVE, None),
                item("markup.changed", GOLD, None),
                item("invalid", LOVE, Some(FontStyle::UNDERLINE)),
                item("punctuation", SUBTLE, None),
                item(
                    "meta.mapping.key, entity.name.tag.yaml, support.type.property-name",
                    FOAM,
                    None,
                ),
            ],
        }
    })
}

/// A line split into styled byte ranges.
pub type Spans = Vec<(syntect::highlighting::Style, std::ops::Range<usize>)>;

/// Highlight `text` (whole, from its first line) with `theme`, one [`Spans`] per line. Lines
/// keep their newline; ranges index into each line. For large files a caller highlights
/// lazily with `syntect::easy::HighlightLines` instead.
pub fn highlight(text: &str, syntax: &SyntaxReference, theme: &Theme) -> Vec<Spans> {
    let mut h = syntect::easy::HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    for line in syntect::util::LinesWithEndings::from(text) {
        let mut spans = Vec::new();
        let mut at = 0;
        match h.highlight_line(line, syntaxes()) {
            Ok(regions) => {
                for (style, piece) in regions {
                    spans.push((style, at..at + piece.len()));
                    at += piece.len();
                }
            }
            Err(_) => spans.push((syntect::highlighting::Style::default(), 0..line.len())),
        }
        out.push(spans);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_languages_are_there() {
        for (file, want) in [
            ("flake.nix", "Nix"),
            ("Cargo.toml", "TOML"),
            ("a.yaml", "YAML"),
            ("a.json", "JSON"),
            ("a.ini", "INI"),
            ("a.rs", "Rust"),
            ("README.md", "Markdown"),
            ("a.diff", "Diff"),
            ("a.sh", "Bourne Again Shell (bash)"),
        ] {
            assert_eq!(find(Path::new(file), "").name, want, "{file}");
        }
        assert_eq!(
            find(Path::new("script"), "#!/bin/bash").name,
            "Bourne Again Shell (bash)"
        );
        assert_eq!(find(Path::new("noext"), "hello").name, "Plain Text");
    }

    #[test]
    fn haiiro_colours_tokens() {
        let nix = "{ pkgs, ... }: # a comment\n{ x = \"str\"; }\n";
        let lines = highlight(nix, find(Path::new("a.nix"), ""), haiiro());
        assert_eq!(lines.len(), 2);
        let colour_of = |line: usize, needle: &str| {
            let text = nix.lines().nth(line).unwrap();
            let at = text.find(needle).unwrap();
            lines[line]
                .iter()
                .find(|(_, r)| r.contains(&at))
                .unwrap()
                .0
                .foreground
        };
        assert_eq!(colour_of(0, "comment"), rgb(palette::MUTED));
        assert_eq!(colour_of(1, "str"), rgb(palette::GOLD));
        // Every byte is covered once.
        for (spans, line) in lines.iter().zip(syntect::util::LinesWithEndings::from(nix)) {
            assert_eq!(spans.last().unwrap().1.end, line.len());
        }
    }
}
