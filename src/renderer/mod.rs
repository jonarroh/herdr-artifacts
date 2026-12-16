//! Rendering: one module per artifact type, dispatched from [`render`].

pub mod chart;
pub mod code;
pub mod image;
pub mod markdown;
pub mod message;
pub mod qr;
pub mod table;

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::Line,
    widgets::{Paragraph, Widget, Wrap},
};

use crate::{config::Config, interaction::SCROLL_STEP, protocol::Content};

pub use self::image::ImageCache;

/// Single-cell glyph identifying an artifact type in titles and history.
pub fn type_icon(kind: &str) -> &'static str {
    match kind {
        "image" => "◩",
        "gallery" => "❏",
        "qr" => "▦",
        "message" => "●",
        "markdown" => "¶",
        "table" => "▤",
        "chart" => "▟",
        "code" => "#",
        "mermaid" => "◇",
        "excalidraw" => "✎",
        "video" => "▶",
        "audio" => "♪",
        "secret" => "⚿",
        _ => "?",
    }
}

/// Draw `content` into `area`. `scroll` is the vertical offset for types
/// that can be longer than the area.
pub fn render(content: &Content, area: Rect, buf: &mut Buffer, scroll: u16, images: &mut ImageCache, cfg: &Config) {
    if area.is_empty() {
        return;
    }
    match content {
        Content::Image { source } => images.render(cfg, source, area, buf),
        Content::Gallery { images: pictures } => {
            let index = gallery_index(scroll, pictures.len());
            let Some(picture) = pictures.get(index) else { return };
            let caption = picture.caption.as_deref().unwrap_or_default();
            let [line, picture_area] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
            let label = format!("{}/{}  {caption}  (PgUp / PgDn)", index + 1, pictures.len());
            Paragraph::new(label).style(Style::new().fg(Color::Gray)).render(line, buf);
            if !picture_area.is_empty() {
                images.render(cfg, &picture.source, picture_area, buf);
            }
        }
        Content::Qr { data } => qr::render(data, area, buf),
        Content::Message { body, level } => text(message::lines(body, *level), area, buf, scroll, true),
        Content::Markdown { text: md } => text(markdown::lines(md, area.width), area, buf, scroll, true),
        Content::Code { language, text: src } => text(code::lines(src, language.as_deref()), area, buf, scroll, false),
        Content::Table { columns, rows } => table::render(columns, rows, area, buf, scroll),
        Content::Chart { style, points, unit } => {
            text(chart::lines(*style, points, unit.as_deref(), area.width, area.height), area, buf, 0, false)
        }
        Content::Mermaid { text: source } => {
            let key = format!("mermaid:{}", hash(source));
            images.render_image(&key, area, buf, || {
                let svg = crate::diagram::mermaid::to_svg(source, false)?;
                raster(&svg, Some(crate::diagram::mermaid::background(false)))
            });
        }
        Content::Excalidraw { scene } => {
            let key = format!("excalidraw:{}", hash(&scene.to_string()));
            images.render_image(&key, area, buf, || {
                let scene = crate::diagram::excalidraw::parse(scene)?;
                raster(&crate::diagram::excalidraw::to_svg(&scene)?, None)
            });
        }
        Content::Video { source } | Content::Audio { source } => text(
            vec![
                Line::from(format!("Media file: {source}")),
                Line::from(""),
                Line::from("Playback needs the native window: run `proyector open` (or publish with --show)."),
            ],
            area,
            buf,
            0,
            true,
        ),
        Content::Secret { name, prompt } => {
            let mut lines = vec![Line::from(format!("The agent asks for the secret '{name}'."))];
            if let Some(prompt) = prompt {
                lines.push(Line::from(""));
                lines.extend(prompt.lines().map(|l| Line::from(l.to_string())));
            }
            lines.push(Line::from(""));
            lines.push(Line::from("Type it in the native window (`proyector open`): it goes to the Windows Credential Manager."));
            text(lines, area, buf, 0, true)
        }
    }
}

/// Which picture of a gallery is on screen: each scroll step is one picture.
fn gallery_index(scroll: u16, count: usize) -> usize {
    usize::from(scroll / SCROLL_STEP).min(count.saturating_sub(1))
}

/// The furthest `content` can usefully be scrolled, when that is known. Without
/// it, scrolling past the last picture would need as many steps back.
pub fn max_scroll(content: &Content) -> Option<u16> {
    match content {
        Content::Gallery { images } => Some(images.len().saturating_sub(1) as u16 * SCROLL_STEP),
        _ => None,
    }
}

fn hash(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// A diagram's SVG as an image for the terminal's image protocol.
fn raster(svg: &str, background: Option<[u8; 4]>) -> Result<::image::DynamicImage, String> {
    let image = crate::diagram::rasterize(svg, 2.0, 2048, background.or(Some([255, 255, 255, 255])))?;
    Ok(::image::DynamicImage::ImageRgba8(image))
}

fn text(lines: Vec<Line<'static>>, area: Rect, buf: &mut Buffer, scroll: u16, wrap: bool) {
    // Never scroll past the last line.
    let scroll = scroll.min(lines.len().saturating_sub(1) as u16);
    let mut paragraph = Paragraph::new(lines).scroll((scroll, 0));
    if wrap {
        paragraph = paragraph.wrap(Wrap { trim: false });
    }
    paragraph.render(area, buf);
}

/// Flatten a buffer region to plain text (test helper shared by renderers).
#[cfg(test)]
pub(crate) fn buffer_text(buf: &Buffer) -> String {
    let area = buf.area;
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}
