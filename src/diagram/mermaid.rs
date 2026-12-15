//! Mermaid diagrams, laid out and drawn by `mermaid-rs-renderer` (a pure
//! Rust port of Mermaid's layout: flowcharts, sequence, class, state, ER,
//! gantt, pie, timeline, mindmap, git graphs and more).

use mermaid_rs_renderer::{RenderOptions, Theme, parse_mermaid_strict, render_strict};

/// Check the syntax without laying the diagram out.
pub fn validate(source: &str) -> Result<(), String> {
    let source = strip_fence(source);
    if source.trim().is_empty() {
        return Err("the mermaid diagram is empty".into());
    }
    parse_mermaid_strict(source).map(drop).map_err(|e| format!("mermaid syntax error: {e}"))
}

/// The diagram as an SVG document, in the light or the dark theme.
pub fn to_svg(source: &str, dark: bool) -> Result<String, String> {
    let theme = if dark { Theme::dark() } else { Theme::modern() };
    let options = RenderOptions { theme, ..RenderOptions::default() };
    // The layout code is not ours: a bug in it must not take the window down.
    let source = strip_fence(source).to_string();
    std::panic::catch_unwind(move || render_strict(&source, options))
        .map_err(|_| "the mermaid renderer failed on this diagram".to_string())?
        .map_err(|e| format!("mermaid syntax error: {e}"))
}

/// Background the diagram is drawn on, so transparent areas read well.
pub fn background(dark: bool) -> [u8; 4] {
    if dark { [0x33, 0x33, 0x33, 0xff] } else { [0xff, 0xff, 0xff, 0xff] }
}

/// Accept a diagram pasted with its Markdown fence (```mermaid … ```).
fn strip_fence(source: &str) -> &str {
    let trimmed = source.trim();
    let Some(rest) = trimmed.strip_prefix("```") else { return source };
    let rest = rest.trim_start_matches(|c: char| c.is_alphanumeric());
    rest.strip_suffix("```").unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram;

    #[test]
    fn renders_common_diagram_types() {
        let cases = [
            "flowchart LR\n  A[Start] --> B{Decision}\n  B -->|Yes| C[OK]\n  B -->|No| D[Cancel]",
            "sequenceDiagram\n  Alice->>Bob: Hello\n  Bob-->>Alice: Hi",
            "classDiagram\n  Animal <|-- Duck\n  Animal : +int age",
            "stateDiagram-v2\n  [*] --> Still\n  Still --> Moving\n  Moving --> [*]",
            "erDiagram\n  CUSTOMER ||--o{ ORDER : places",
            "pie title Pets\n  \"Dogs\" : 386\n  \"Cats\" : 85",
            "gantt\n  title Plan\n  dateFormat YYYY-MM-DD\n  section A\n  Task :a1, 2026-01-01, 3d",
        ];
        for source in cases {
            validate(source).unwrap_or_else(|e| panic!("{source}: {e}"));
            for dark in [false, true] {
                let svg = to_svg(source, dark).unwrap_or_else(|e| panic!("{source}: {e}"));
                let image = diagram::rasterize(&svg, 1.0, 1024, Some(background(dark))).unwrap();
                assert!(image.width() > 20 && image.height() > 20, "{source}");
            }
        }
    }

    #[test]
    fn reports_syntax_errors_and_accepts_fences() {
        assert!(validate("").is_err());
        assert!(validate("this is not mermaid").is_err());
        validate("```mermaid\nflowchart TD\n  A --> B\n```").unwrap();
        assert!(to_svg("```mermaid\nflowchart TD\n  A --> B\n```", false).unwrap().contains("<svg"));
    }
}
