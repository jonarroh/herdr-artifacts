//! Code view: line numbers and syntax-highlighted text (true colour; plain
//! when the language is unknown).

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

pub fn lines(text: &str, language: Option<&str>) -> Vec<Line<'static>> {
    let total = text.lines().count().max(1);
    let gutter = total.to_string().len();
    let dim = Style::new().fg(Color::DarkGray);
    let mut out = Vec::with_capacity(total + 1);
    if let Some(language) = language {
        out.push(Line::from(Span::styled(format!("{:gutter$} │ {language}", ""), dim.add_modifier(Modifier::ITALIC))));
    }
    let highlighted = highlighted(text, language);
    for (i, line) in text.lines().enumerate() {
        let mut spans = vec![Span::styled(format!("{:>gutter$} │ ", i + 1), dim)];
        match highlighted.as_ref().and_then(|h| h.get(i)) {
            Some(pieces) => spans.extend(pieces.iter().map(|p| {
                let [r, g, b] = p.color;
                let mut style = Style::new().fg(Color::Rgb(r, g, b));
                if p.bold {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if p.italic {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                Span::styled(p.text.clone(), style)
            })),
            None => spans.push(Span::raw(line.to_string())),
        }
        out.push(Line::from(spans));
    }
    out
}

/// The terminal redraws often; the last file's highlighting is kept.
fn highlighted(text: &str, language: Option<&str>) -> Option<std::rc::Rc<Vec<crate::highlight::Line>>> {
    use std::{cell::RefCell, hash::{DefaultHasher, Hash, Hasher}, rc::Rc};
    type Memo = Option<(u64, Option<Rc<Vec<crate::highlight::Line>>>)>;
    thread_local!(static LAST: RefCell<Memo> = const { RefCell::new(None) });
    let mut hasher = DefaultHasher::new();
    (text, language).hash(&mut hasher);
    let key = hasher.finish();
    LAST.with_borrow_mut(|last| {
        if let Some((k, lines)) = last.as_ref()
            && *k == key
        {
            return lines.clone();
        }
        let lines = crate::highlight::highlight(text, language, true).map(Rc::new);
        *last = Some((key, lines.clone()));
        lines
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_lines_with_aligned_gutter() {
        let src = (1..=10).map(|i| format!("let x{i} = {i};")).collect::<Vec<_>>().join("\n");
        let lines = lines(&src, Some("rust"));
        assert_eq!(lines.len(), 11);
        assert_eq!(lines[0].to_string(), "   │ rust");
        assert_eq!(lines[1].to_string(), " 1 │ let x1 = 1;");
        assert_eq!(lines[10].to_string(), "10 │ let x10 = 10;");
        // Keywords are coloured.
        assert!(lines[1].spans.iter().any(|s| s.content == "let" && matches!(s.style.fg, Some(Color::Rgb(..)))));
    }
}
