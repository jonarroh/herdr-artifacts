//! Mermaid diagrams, laid out and drawn by `mermaid-rs-renderer` (a pure
//! Rust port of Mermaid's layout: flowcharts, sequence, class, state, ER,
//! gantt, pie, timeline, mindmap, git graphs and more).

use mermaid_rs_renderer::{RenderOptions, Theme, parse_mermaid_strict, render_strict};

/// Check the syntax without laying the diagram out.
pub fn validate(source: &str) -> Result<(), String> {
    let source = prepare(source);
    if source.trim().is_empty() {
        return Err("the mermaid diagram is empty".into());
    }
    parse_mermaid_strict(&source).map(drop).map_err(|e| format!("mermaid syntax error: {e}"))
}

/// The diagram as an SVG document, in the light or the dark theme.
pub fn to_svg(source: &str, dark: bool) -> Result<String, String> {
    let theme = if dark { dark_theme() } else { Theme::modern() };
    let options = RenderOptions { theme, ..RenderOptions::default() };
    // The layout code is not ours: a bug in it must not take the window down.
    let source = prepare(source);
    std::panic::catch_unwind(move || render_strict(&source, options))
        .map_err(|_| "the mermaid renderer failed on this diagram".to_string())?
        .map_err(|e| format!("mermaid syntax error: {e}"))
}

/// The library's dark theme in the window's own warm greys, so a diagram does
/// not look pasted on.
fn dark_theme() -> Theme {
    Theme {
        background: "#110f0e".into(),
        edge_label_background: "#110f0e".into(),
        primary_color: "#292524".into(),
        primary_text_color: "#f3e7dc".into(),
        primary_border_color: "#9c928c".into(),
        line_color: "#b9aea7".into(),
        cluster_background: "#1a1716".into(),
        ..Theme::dark()
    }
}

/// Background the diagram is drawn on, so transparent areas read well.
pub fn background(dark: bool) -> [u8; 4] {
    if dark { [0x11, 0x0f, 0x0e, 0xff] } else { [0xff, 0xff, 0xff, 0xff] }
}

/// The source as the renderer needs it. In a flowchart it misreads a chain
/// of links when any of them has a label (`A --> B -->|yes| C` becomes two
/// nodes, with no error), so those are written as one link per line.
fn prepare(source: &str) -> String {
    let source = strip_fence(source);
    if !is_flowchart(source) {
        return source.to_string();
    }
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        if line.trim_start().starts_with("%%") {
            out.push_str(line);
        } else {
            let split = statements(line).into_iter().map(|s| split_chain(s).unwrap_or_else(|| s.to_string()));
            out.push_str(&split.collect::<Vec<_>>().join(";"));
        }
        out.push('\n');
    }
    out
}

fn is_flowchart(source: &str) -> bool {
    let mut lines = source.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("%%")).peekable();
    if lines.next_if_eq(&"---").is_some() {
        // Front matter: the diagram starts after its closing line.
        lines.find(|l| *l == "---");
    }
    let keyword = lines.next().and_then(|l| l.split([' ', ';']).next());
    matches!(keyword, Some("flowchart" | "flowchart-elk" | "graph"))
}

/// Walks a line, telling apart what is inside a node's brackets or quotes.
#[derive(Default)]
struct Nesting {
    depth: usize,
    quoted: bool,
}

impl Nesting {
    /// Take the next byte; whether it is outside every bracket and quote.
    fn outside(&mut self, byte: u8) -> bool {
        match byte {
            b'"' => self.quoted = !self.quoted,
            _ if self.quoted => {}
            b'[' | b'(' | b'{' => self.depth += 1,
            b']' | b')' | b'}' => self.depth = self.depth.saturating_sub(1),
            _ => return self.depth == 0,
        }
        false
    }
}

fn statements(line: &str) -> Vec<&str> {
    let mut nesting = Nesting::default();
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, byte) in line.bytes().enumerate() {
        if nesting.outside(byte) && byte == b';' {
            parts.push(&line[start..i]);
            start = i + 1;
        }
    }
    parts.push(&line[start..]);
    parts
}

/// `A --> B -->|yes| C` as `A --> B;B -->|yes| C`. `None` when there is
/// nothing to change: the renderer reads chains without labels well.
fn split_chain(statement: &str) -> Option<String> {
    let bytes = statement.as_bytes();
    let mut nesting = Nesting::default();
    let (mut nodes, mut links) = (Vec::new(), Vec::new());
    let (mut i, mut start, mut any_label) = (0, 0, false);
    while i < bytes.len() {
        if nesting.outside(bytes[i])
            && let Some((from, to, label)) = link_at(bytes, i)
        {
            nodes.push(statement[start..from.max(start)].trim());
            links.push(statement[from..to].trim());
            any_label |= label;
            (i, start) = (to, to);
            continue;
        }
        i += 1;
    }
    nodes.push(statement[start..].trim());
    if links.len() < 2 || !any_label || nodes.iter().any(|n| n.is_empty()) {
        return None;
    }
    let single = links.iter().enumerate().map(|(i, link)| format!("{} {link} {}", nodes[i], nodes[i + 1]));
    Some(single.collect::<Vec<_>>().join(";"))
}

/// The link whose line starts at `at`: where it begins (a `<` may come first)
/// and ends, including its label, and whether it has one.
fn link_at(bytes: &[u8], at: usize) -> Option<(usize, usize, bool)> {
    let pair = bytes.get(at..at + 2)?;
    let closing: &[u8] = match pair {
        b"--" => b"--",
        b"==" => b"==",
        b"-." => b".-",
        _ => return None,
    };
    // The end of the stroke that starts at `i`, with its head if it has one.
    let stroke = |i: usize| {
        let end = i + bytes[i..].iter().take_while(|b| b"-=.".contains(b)).count();
        let after = bytes.get(end + 1).is_none_or(|b| b" |".contains(b));
        match bytes.get(end) {
            Some(b'>') => (end + 1, true),
            Some(b'x' | b'o') if after => (end + 1, true),
            _ => (end, false),
        }
    };
    let from = if at > 0 && bytes[at - 1] == b'<' { at - 1 } else { at };
    let (mut end, head) = stroke(at);
    if !head && end - at == 2 {
        // Only the first half: `-- label -->`.
        let mut quoted = false;
        let second = (end..bytes.len()).find(|&i| {
            quoted ^= bytes[i] == b'"';
            !quoted && bytes[i..].starts_with(closing)
        })?;
        return Some((from, stroke(second).0, true));
    }
    let next = end + bytes[end..].iter().take_while(|b| **b == b' ').count();
    let mut label = false;
    if bytes.get(next) == Some(&b'|')
        && let Some(close) = bytes[next + 1..].iter().position(|b| *b == b'|')
    {
        end = next + 1 + close + 1;
        label = true;
    }
    Some((from, end, label))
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
    fn chains_with_labels_keep_every_node() {
        let links = ["-->|ok|", "--> |ok|", "-- ok -->", "-- \"ok\" -->", "-.->|ok|", "-. ok .->", "==>|ok|", "== ok ==>", "---|ok|", "<-->|ok|", "--x|ok|"];
        for link in links {
            for chain in [format!("A[One] --> B{{Two}} {link} C[Three]"), format!("A[One] {link} B{{Two}} --> C[Three]"),
                format!("A[One] {link} B{{Two}} {link} C[Three]")]
            {
                for source in [format!("flowchart LR; {chain}"), format!("graph TD\n  {chain};\n  C --> D[Four]")] {
                    let svg = to_svg(&source, false).unwrap_or_else(|e| panic!("{source}: {e}"));
                    for name in ["One", "Two", "Three", "ok"] {
                        assert!(svg.contains(&format!(">{name}<")), "{source}: {name}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_chains_with_labels_are_rewritten() {
        assert_eq!(split_chain("A --> B -->|no; go| C").as_deref(), Some("A --> B;B -->|no; go| C"));
        assert_eq!(split_chain("A & B -->|x| C[a --> b] --> D").as_deref(), Some("A & B -->|x| C[a --> b];C[a --> b] --> D"));
        for same in ["A --> B --> C", "A -->|x| B", "A[\"x --> y -->|z| w\"] --> B", "subgraph one", "wi-fi --> B", "-->|x| B --> C"] {
            assert_eq!(split_chain(same), None, "{same}");
        }
        // Other diagrams use dashes for other things.
        let sequence = "sequenceDiagram\n  A-->>B: x -->|y| z --> w";
        assert_eq!(prepare(sequence), sequence);
        assert!(is_flowchart("---\ntitle: T\n---\n%% note\nflowchart LR"));
    }

    #[test]
    fn reports_syntax_errors_and_accepts_fences() {
        assert!(validate("").is_err());
        assert!(validate("this is not mermaid").is_err());
        validate("```mermaid\nflowchart TD\n  A --> B\n```").unwrap();
        assert!(to_svg("```mermaid\nflowchart TD\n  A --> B\n```", false).unwrap().contains("<svg"));
    }
}
