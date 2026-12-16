//! Tables: content-sized columns, bold header, row scrolling.

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    widgets::{Row, Table, Widget},
};

const MAX_COLUMN_WIDTH: usize = 40;

/// Share `available` between columns that would like `natural` widths. Every
/// column gets at least its `minimum`; what is left goes first to the columns
/// that need little, so a short "#" column never takes half the table.
pub fn fit_columns(natural: &[f32], minimum: &[f32], available: f32) -> Vec<f32> {
    if natural.iter().sum::<f32>() <= available {
        return natural.to_vec();
    }
    let mut widths: Vec<f32> = natural.iter().zip(minimum).map(|(n, m)| m.min(*n)).collect();
    let mut left = (available - widths.iter().sum::<f32>()).max(0.0);
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by(|&a, &b| (natural[a] - widths[a]).total_cmp(&(natural[b] - widths[b])));
    for (done, &i) in order.iter().enumerate() {
        let extra = (natural[i] - widths[i]).min(left / (order.len() - done) as f32);
        widths[i] += extra;
        left -= extra;
    }
    widths
}

/// Width of each column: its widest cell, capped.
pub fn column_widths(columns: &[String], rows: &[Vec<String>]) -> Vec<u16> {
    columns
        .iter()
        .enumerate()
        .map(|(i, header)| {
            let widest = rows.iter().filter_map(|r| r.get(i)).map(|c| c.chars().count()).max().unwrap_or(0);
            widest.max(header.chars().count()).clamp(1, MAX_COLUMN_WIDTH) as u16
        })
        .collect()
}

pub fn render(columns: &[String], rows: &[Vec<String>], area: Rect, buf: &mut Buffer, scroll: u16) {
    let widths = column_widths(columns, rows);
    // Only the rows that can be visible are turned into widgets.
    let visible = usize::from(area.height.saturating_sub(1));
    let first = usize::from(scroll).min(rows.len().saturating_sub(visible.max(1)));
    let body = rows.iter().skip(first).take(visible).enumerate().map(|(i, row)| {
        let style = if (first + i) % 2 == 1 { Style::new().fg(Color::Gray) } else { Style::new() };
        Row::new(row.iter().map(String::as_str)).style(style)
    });
    Table::new(body, widths.iter().map(|w| Constraint::Length(*w)))
        .header(
            Row::new(columns.iter().map(String::as_str))
                .style(Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD | Modifier::UNDERLINED)),
        )
        .column_spacing(2)
        .render(area, buf);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::buffer_text;

    fn data() -> (Vec<String>, Vec<Vec<String>>) {
        let columns = vec!["File".to_string(), "Size".to_string()];
        let rows = (1..=6).map(|i| vec![format!("file-{i}.rs"), format!("{i}00")]).collect();
        (columns, rows)
    }

    #[test]
    fn narrow_columns_keep_their_width_and_wide_ones_share_the_rest() {
        assert_eq!(fit_columns(&[50.0, 100.0], &[50.0, 40.0], 400.0), [50.0, 100.0], "everything fits");
        assert_eq!(fit_columns(&[50.0, 900.0], &[50.0, 80.0], 400.0), [50.0, 350.0]);
        assert_eq!(fit_columns(&[50.0, 900.0, 900.0], &[50.0, 80.0, 80.0], 450.0), [50.0, 200.0, 200.0]);
        assert_eq!(fit_columns(&[300.0, 900.0], &[200.0, 250.0], 400.0), [200.0, 250.0], "never below the minimum");
    }

    #[test]
    fn widths_follow_content() {
        let (columns, rows) = data();
        assert_eq!(column_widths(&columns, &rows), [9, 4]);
        let long = vec![vec!["x".repeat(100), String::new()]];
        assert_eq!(column_widths(&columns, &long), [40, 4]);
    }

    #[test]
    fn renders_header_and_scrolls_rows() {
        let (columns, rows) = data();
        let area = Rect::new(0, 0, 30, 4);
        let mut buf = Buffer::empty(area);
        render(&columns, &rows, area, &mut buf, 0);
        let text = buffer_text(&buf);
        assert!(text.lines().next().unwrap().starts_with("File       Size"), "{text}");
        assert!(text.contains("file-1.rs  100") && text.contains("file-3.rs") && !text.contains("file-4.rs"));

        let mut buf = Buffer::empty(area);
        render(&columns, &rows, area, &mut buf, 99);
        let text = buffer_text(&buf);
        assert!(text.contains("file-6.rs") && text.contains("file-4.rs") && !text.contains("file-3.rs"), "{text}");
    }
}
