//! Syntax highlighting for code, shared by the window and the terminal
//! viewer. Grammars and themes are `bat`'s (through `two-face`), so the usual
//! languages are covered: Rust, TypeScript, Python, C#, Go, SQL, TOML, YAML,
//! Dockerfile, PowerShell, shell and many more.

use std::sync::OnceLock;

use syntect::{
    easy::HighlightLines,
    highlighting::FontStyle,
    parsing::{SyntaxDefinition, SyntaxReference, SyntaxSet},
    util::LinesWithEndings,
};
use two_face::theme::{EmbeddedLazyThemeSet, EmbeddedThemeName};

/// Beyond this many lines the rest is shown plain: highlighting is linear
/// in the text and the window must stay responsive.
const MAX_LINES: usize = 20_000;
/// Minified one-line files make regex grammars crawl.
const MAX_LINE_CHARS: usize = 4_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    pub color: [u8; 3],
    pub bold: bool,
    pub italic: bool,
}

pub type Line = Vec<Span>;

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(|| {
        let set = two_face::syntax::extra_newlines();
        // bat's grammars have no PowerShell; ours is compiled in.
        match SyntaxDefinition::load_from_str(POWERSHELL, true, Some("PowerShell")) {
            Ok(powershell) => {
                let mut builder = set.into_builder();
                builder.add(powershell);
                builder.build()
            }
            Err(_) => set,
        }
    })
}

const POWERSHELL: &str = include_str!("../assets/PowerShell.sublime-syntax");

fn themes() -> &'static EmbeddedLazyThemeSet {
    static SET: OnceLock<EmbeddedLazyThemeSet> = OnceLock::new();
    SET.get_or_init(two_face::theme::extra)
}

/// Names people use for a language that are neither its name nor an
/// extension grammars know.
fn alias(language: &str) -> &str {
    match language {
        "c#" | "csharp" => "cs",
        "c++" => "cpp",
        "shell" | "zsh" | "console" => "sh",
        "powershell" | "pwsh" | "ps" => "ps1",
        "golang" => "go",
        "typescript" => "ts",
        "javascript" | "node" => "js",
        "python3" | "py3" => "py",
        "yml" => "yaml",
        "text" | "plain" | "plaintext" | "txt" => "txt",
        "docker" => "dockerfile",
        "jsonc" | "json5" => "json",
        "kt" => "kotlin",
        "proto" => "protobuf",
        other => other,
    }
}

/// The grammar for a language name, alias or file extension, or one guessed
/// from the first line (a shebang, `<?xml`, …).
pub fn syntax_for(language: Option<&str>, text: &str) -> Option<&'static SyntaxReference> {
    let set = syntaxes();
    let by_name = language.map(|l| alias(&l.trim().to_ascii_lowercase()).to_string()).and_then(|l| {
        set.find_syntax_by_token(&l).or_else(|| set.find_syntax_by_extension(&l)).or_else(|| {
            set.syntaxes().iter().find(|s| s.name.eq_ignore_ascii_case(&l))
        })
    });
    by_name
        .or_else(|| text.lines().next().and_then(|first| set.find_syntax_by_first_line(first)))
        .filter(|s| s.name != "Plain Text")
}

/// Highlight `text`, one entry per line (without line endings). `None` when
/// the language is unknown: the caller shows the text plain.
pub fn highlight(text: &str, language: Option<&str>, dark: bool) -> Option<Vec<Line>> {
    let syntax = syntax_for(language, text)?;
    let theme = themes().get(if dark { EmbeddedThemeName::OneHalfDark } else { EmbeddedThemeName::OneHalfLight });
    let plain = theme.settings.foreground.map_or(if dark { [220, 223, 228] } else { [56, 58, 66] }, |c| [c.r, c.g, c.b]);
    let mut state = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    for (i, line) in LinesWithEndings::from(text).enumerate() {
        let content = line.trim_end_matches(['\n', '\r']);
        let spans = if i >= MAX_LINES || content.chars().count() > MAX_LINE_CHARS {
            None
        } else {
            state.highlight_line(line, syntaxes()).ok()
        };
        let spans = match spans {
            Some(regions) => regions
                .into_iter()
                .filter_map(|(style, piece)| {
                    let piece = piece.trim_end_matches(['\n', '\r']);
                    (!piece.is_empty()).then(|| Span {
                        text: piece.to_string(),
                        color: [style.foreground.r, style.foreground.g, style.foreground.b],
                        bold: style.font_style.contains(FontStyle::BOLD),
                        italic: style.font_style.contains(FontStyle::ITALIC),
                    })
                })
                .collect(),
            None => vec![Span { text: content.to_string(), color: plain, bold: false, italic: false }],
        };
        out.push(spans);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_languages_by_name_alias_extension_and_first_line() {
        for (language, expected) in [
            ("rust", "Rust"),
            ("rs", "Rust"),
            ("ts", "TypeScript"),
            ("typescript", "TypeScript"),
            ("C#", "C#"),
            ("py", "Python"),
            ("toml", "TOML"),
            ("powershell", "PowerShell"),
            ("Dockerfile", "Dockerfile"),
        ] {
            assert_eq!(syntax_for(Some(language), "").map(|s| s.name.as_str()), Some(expected), "{language}");
        }
        assert_eq!(syntax_for(None, "#!/bin/bash\necho hi").map(|s| s.name.as_str()), Some("Bourne Again Shell (bash)"));
        assert!(syntax_for(Some("no-such-language"), "hello").is_none());
        assert!(syntax_for(Some("txt"), "hello").is_none());
    }

    #[test]
    fn colours_tokens_and_keeps_the_text() {
        let source = "fn main() {\n    let x = \"hola\";\n}\n";
        let lines = highlight(source, Some("rust"), true).unwrap();
        assert_eq!(lines.len(), 3);
        let text: Vec<String> = lines.iter().map(|l| l.iter().map(|s| s.text.as_str()).collect()).collect();
        assert_eq!(text, ["fn main() {", "    let x = \"hola\";", "}"]);
        let keyword = lines[0].iter().find(|s| s.text == "fn").unwrap().color;
        let string = lines[1].iter().find(|s| s.text.contains("hola")).unwrap().color;
        assert_ne!(keyword, string, "keywords and strings differ");
        assert!(highlight("x", Some("nope"), true).is_none());
    }

    #[test]
    fn powershell_is_highlighted() {
        let source = "# hi\n$name = \"Proyector $env:USERNAME\"\nGet-ChildItem -Path . | Where-Object { $_.Length -gt 1KB }\n";
        let lines = highlight(source, Some("powershell"), false).unwrap();
        let color = |line: usize, text: &str| lines[line].iter().find(|s| s.text.contains(text)).unwrap().color;
        assert_ne!(color(2, "Get-ChildItem"), color(2, "|"));
        assert_ne!(color(1, "$name"), color(1, "Proyector"));
        assert_ne!(color(0, "hi"), color(1, "="));
    }
}
