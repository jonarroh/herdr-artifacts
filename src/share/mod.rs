//! Sharing with people who do not have Proyector: one artifact becomes one
//! HTML file that opens in any browser, with no server and no network. It
//! looks like a cassette, the tape you hand to someone: the title is on its
//! label and the content comes right below.
//!
//! The page is a still copy for someone else, so it leaves out what is only
//! between the user and their agents (project, agent, status, actions and the
//! answer given). Nothing in it can load or run anything from outside: every
//! picture is embedded, text is escaped, and a Content-Security-Policy allows
//! only the page's own small script.

use std::{
    fs,
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD, write::EncoderWriter};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::{
    config::Config,
    diagram::{self, escape, excalidraw, mermaid},
    error::{Error, Result},
    gui::{theme, view::is_line_break},
    highlight,
    protocol::{Artifact, ChartPoint, ChartStyle, Content, Level, artifact::validate_url},
    renderer::{chart::format_value, qr::Matrix},
    storage::{random_hex, redact_secrets},
};

/// Near the start of every exported file, to tell them from other pages.
const MARK: &str = "<!-- proyector-share -->";
/// Above this, mail services and chats start to reject attachments.
const HEAVY_BYTES: u64 = 20 * 1024 * 1024;

const STYLE: &str = include_str!("page.css");
const SCRIPT: &str = include_str!("page.js");
const REELS: &str = include_str!("reels.svg");

/// A file that was just exported.
#[derive(Debug, Clone, PartialEq)]
pub struct Shared {
    pub path: PathBuf,
    pub bytes: u64,
    /// What may go wrong for whoever receives it.
    pub warnings: Vec<String>,
}

/// A piece of the page. Files are encoded while they are written: a video can
/// be far larger than what is sensible to hold in memory.
enum Part {
    Text(String),
    /// A store file, as a `data:` URL.
    File { path: PathBuf, mime: &'static str },
}

/// Whether an artifact of this type can leave the machine at all.
pub fn is_shareable(kind: &str) -> bool {
    kind != "secret"
}

/// The page's file name.
pub fn file_name(artifact: &Artifact) -> String {
    safe_name(&artifact.title, &artifact.id) + ".html"
}

/// `title` as a file name that is readable and valid on every system, or
/// `fallback` when nothing is left of it.
pub fn safe_name(title: &str, fallback: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c })
        .collect();
    let name: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    let name = name.trim_matches(['.', ' ']);
    if name.is_empty() { fallback } else { name }.to_string()
}

/// Whether `path` is a page this module wrote, and so is safe to replace.
pub fn is_export(path: &Path) -> bool {
    let mut start = Vec::new();
    let read = fs::File::open(path).and_then(|file| file.take(64).read_to_end(&mut start));
    read.is_ok() && String::from_utf8_lossy(&start).contains(MARK)
}

/// Write `artifact` to `path` as a self-contained page, replacing the file.
pub fn export(cfg: &Config, artifact: &Artifact, path: &Path) -> Result<Shared> {
    let mut artifact = artifact.clone();
    // Again: a secret may have been stored after this was published.
    redact_secrets(&mut artifact);
    let mut warnings = Vec::new();
    let parts = page(cfg, &artifact, &mut warnings)?;

    // Written aside first, so a failure never leaves half a page behind.
    let mut partial = path.as_os_str().to_owned();
    partial.push(format!(".{}.part", random_hex(4)));
    let partial = PathBuf::from(partial);
    let written = write_parts(&parts, &partial).and_then(|()| fs::rename(&partial, path));
    if let Err(e) = written {
        let _ = fs::remove_file(&partial);
        return Err(Error::Io(format!("cannot write {}: {e}", path.display())));
    }
    let bytes = fs::metadata(path)?.len();
    if bytes > HEAVY_BYTES {
        warnings.push(format!("the file is {}; mail and chats may reject it", size_label(bytes)));
    }
    Ok(Shared { path: path.to_path_buf(), bytes, warnings })
}

/// `640 KB`, `4.2 MB`.
pub fn size_label(bytes: u64) -> String {
    let kb = bytes as f64 / 1024.0;
    if kb < 1000.0 { format!("{} KB", kb.ceil()) } else { format!("{:.1} MB", kb / 1024.0) }
}

fn write_parts(parts: &[Part], path: &Path) -> io::Result<()> {
    let mut out = BufWriter::new(fs::File::create(path)?);
    for part in parts {
        match part {
            Part::Text(text) => out.write_all(text.as_bytes())?,
            Part::File { path, mime } => {
                write!(out, "data:{mime};base64,")?;
                let mut encoder = EncoderWriter::new(&mut out, &STANDARD);
                io::copy(&mut fs::File::open(path)?, &mut encoder)?;
                encoder.finish()?;
            }
        }
    }
    out.flush()
}

fn page(cfg: &Config, artifact: &Artifact, warnings: &mut Vec<String>) -> Result<Vec<Part>> {
    if !is_shareable(&artifact.kind) {
        return Err(Error::invalid("a secret request cannot be shared"));
    }
    let content = Content::parse(&artifact.kind, &artifact.content, &cfg.limits)?;
    let nonce = random_hex(16);
    let title = escape(&artifact.title);
    let description =
        artifact.description.as_ref().map(|d| format!("<p>{}</p>\n", escape(d))).unwrap_or_default();
    // The script turns it into the reader's own language and time zone.
    let when = artifact.updated_at.as_deref().unwrap_or(&artifact.created_at);
    let plain: String = when.chars().take(16).map(|c| if c == 'T' { ' ' } else { c }).collect();
    let head = format!(
        r#"<!DOCTYPE html>
{MARK}
<html>
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; media-src data:; style-src 'unsafe-inline'; script-src 'nonce-{nonce}'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="referrer" content="no-referrer">
<meta name="robots" content="noindex">
<title>{title}</title>
<style>
:root {{ {light} }}
@media (prefers-color-scheme: dark) {{ :root {{ {dark} }} }}
{STYLE}</style>
</head>
<body>
<header class="tape" style="--kind:{kind_color}">
<i></i><i></i><i></i><i></i>
<div class="label">
<h1>{title}</h1>
{description}<div class="band"><b>A</b>{REELS}<time datetime="{when}">{plain} UTC</time></div>
</div>
<div class="foot"><i></i><i></i><i></i><i></i></div>
</header>
<main class="{kind}">
"#,
        light = theme::css_variables(false),
        dark = theme::css_variables(true),
        kind_color = theme::css_color(theme::kind_color(&artifact.kind)),
        when = escape(when),
        plain = escape(&plain),
        kind = escape(&artifact.kind),
    );

    let mut parts = vec![Part::Text(head)];
    body(cfg, &content, &title, &mut parts, warnings)?;
    parts.push(Part::Text(format!("\n</main>\n<script nonce=\"{nonce}\">\n{SCRIPT}</script>\n</body>\n</html>\n")));
    Ok(parts)
}

/// The artifact itself. `title` is already escaped.
fn body(cfg: &Config, content: &Content, title: &str, parts: &mut Vec<Part>, warnings: &mut Vec<String>) -> Result<()> {
    let html = match content {
        Content::Image { source } => {
            parts.push(Part::Text("<img class=\"picture\" src=\"".into()));
            parts.push(picture(cfg, source)?);
            format!("\" alt=\"{title}\">")
        }
        Content::Gallery { images } => {
            for image in images {
                let caption = escape(image.caption.as_deref().unwrap_or_default());
                parts.push(Part::Text(format!(
                    "<figure>\n<figcaption>{caption}</figcaption>\n<img class=\"picture\" src=\""
                )));
                parts.push(picture(cfg, &image.source)?);
                parts.push(Part::Text(format!("\" alt=\"{caption}\">\n</figure>\n")));
            }
            String::new()
        }
        Content::Video { source } | Content::Audio { source } => {
            let video = matches!(content, Content::Video { .. });
            let (mime, common) = media_type(source, video);
            if !common {
                warnings.push(format!(
                    "many browsers cannot play .{} files; convert it to {} and publish it again",
                    extension(source),
                    if video { ".mp4" } else { ".mp3" }
                ));
            }
            let path = cfg.files_dir().join(source);
            fs::metadata(&path).map_err(|e| Error::Io(format!("cannot read {source}: {e}")))?;
            let tag = if video { "video" } else { "audio" };
            parts.push(Part::Text(format!("<{tag} controls playsinline preload=\"metadata\" src=\"")));
            parts.push(Part::File { path, mime });
            format!("\"></{tag}>")
        }
        Content::Qr { data } => qr(data)?,
        Content::Message { body, level } => message(body, *level),
        Content::Markdown { text } => markdown(text),
        Content::Table { columns, rows } => table(columns, rows),
        Content::Chart { style, points, unit } => {
            let unit = unit.as_deref().unwrap_or_default();
            match style {
                ChartStyle::Bar => bars(points, unit),
                ChartStyle::Line => line(points, unit),
            }
        }
        Content::Code { language, text } => code(text, language.as_deref(), true),
        Content::Mermaid { text } => {
            mermaid_picture(text, title).map_err(|e| Error::Invalid(format!("cannot draw the diagram: {e}")))?
        }
        Content::Excalidraw { scene } => excalidraw::parse(scene)
            .and_then(|scene| excalidraw::to_svg(&scene))
            .and_then(|svg| svg_image(&svg, None, title))
            .map_err(|e| Error::Invalid(format!("cannot draw the scene: {e}")))?,
        Content::Secret { .. } => return Err(Error::invalid("a secret request cannot be shared")),
    };
    parts.push(Part::Text(html));
    Ok(())
}

fn picture(cfg: &Config, source: &str) -> Result<Part> {
    let path = cfg.files_dir().join(source);
    let format = image::ImageReader::open(&path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| Error::Io(format!("cannot read {source}: {e}")))?
        .format()
        .ok_or_else(|| Error::Invalid(format!("{source} is not an image")))?;
    Ok(Part::File { path, mime: format.to_mime_type() })
}

fn extension(source: &str) -> String {
    Path::new(source).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase()
}

/// The MIME type of a media file, and whether current browsers play it.
fn media_type(source: &str, video: bool) -> (&'static str, bool) {
    match (video, extension(source).as_str()) {
        (true, "mp4" | "m4v") => ("video/mp4", true),
        (true, "webm") => ("video/webm", true),
        (true, "mov") => ("video/quicktime", false),
        (true, "mkv") => ("video/x-matroska", false),
        (false, "mp3") => ("audio/mpeg", true),
        (false, "m4a" | "mp4" | "aac") => ("audio/mp4", true),
        (false, "wav") => ("audio/wav", true),
        (false, "flac") => ("audio/flac", true),
        (false, "ogg" | "oga" | "opus") => ("audio/ogg", true),
        (false, "webm") => ("audio/webm", true),
        _ => ("application/octet-stream", false),
    }
}

fn message(body: &str, level: Level) -> String {
    let (name, label) = match level {
        Level::Info => ("info", "● INFO"),
        Level::Success => ("success", "✔ SUCCESS"),
        Level::Warning => ("warning", "⚠ WARNING"),
        Level::Error => ("error", "✖ ERROR"),
    };
    format!("<span class=\"chip {name}\">{label}</span>\n<p class=\"text\">{}</p>", escape(body.trim()))
}

fn qr(data: &str) -> Result<String> {
    let matrix = Matrix::encode(data).map_err(|e| Error::Invalid(format!("cannot encode the QR: {e}")))?;
    let side = matrix.side;
    let mut path = String::new();
    for y in 0..side {
        for x in (0..side).filter(|&x| matrix.dark(x, y)) {
            path.push_str(&format!("M{x} {y}h1v1h-1z"));
        }
    }
    // Always dark on light, whatever the theme: cameras need it.
    Ok(format!(
        "<svg class=\"code\" viewBox=\"0 0 {side} {side}\" shape-rendering=\"crispEdges\">\
         <rect width=\"{side}\" height=\"{side}\" fill=\"#fff\"/><path d=\"{path}\" fill=\"#000\"/></svg>\n\
         <p class=\"data\">{}</p>",
        escape(data)
    ))
}

fn table(columns: &[String], rows: &[Vec<String>]) -> String {
    let mut out = String::from("<div class=\"scroll\"><table>\n<thead><tr>");
    columns.iter().for_each(|c| out.push_str(&format!("<th>{}</th>", escape(c))));
    out.push_str("</tr></thead>\n<tbody>\n");
    for row in rows {
        out.push_str("<tr>");
        row.iter().for_each(|c| out.push_str(&format!("<td>{}</td>", escape(c))));
        out.push_str("</tr>\n");
    }
    out + "</tbody>\n</table></div>"
}

fn bars(points: &[ChartPoint], unit: &str) -> String {
    let max = points.iter().map(|p| p.value.abs()).fold(0.0, f64::max);
    let mut out = String::from("<div class=\"bars\">\n");
    for point in points {
        let width = if max > 0.0 { point.value.abs() / max * 100.0 } else { 0.0 };
        // Negative values keep their length but are drawn in red.
        let class = if point.value < 0.0 { " class=\"negative\"" } else { "" };
        out.push_str(&format!(
            "<span>{}</span><div class=\"rail\"><div{class} style=\"width:{width:.2}%\"></div></div><span>{}{}</span>\n",
            escape(&point.label),
            format_value(point.value),
            escape(unit)
        ));
    }
    out + "</div>"
}

fn line(points: &[ChartPoint], unit: &str) -> String {
    const WIDTH: f64 = 800.0;
    const HEIGHT: f64 = 320.0;
    const EDGE: f64 = 8.0;
    let min = points.iter().map(|p| p.value).fold(f64::INFINITY, f64::min);
    let max = points.iter().map(|p| p.value).fold(f64::NEG_INFINITY, f64::max);
    let span = if max > min { max - min } else { 1.0 };
    let unit = escape(unit);
    let (mut path, mut dots) = (String::new(), String::new());
    for (i, point) in points.iter().enumerate() {
        let across = if points.len() > 1 { i as f64 / (points.len() - 1) as f64 } else { 0.5 };
        let x = EDGE + across * (WIDTH - 2.0 * EDGE);
        let y = HEIGHT - EDGE - (point.value - min) / span * (HEIGHT - 2.0 * EDGE);
        path.push_str(&format!("{x:.1},{y:.1} "));
        dots.push_str(&format!(
            "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"4\"><title>{}: {}{unit}</title></circle>",
            escape(&point.label),
            format_value(point.value)
        ));
    }
    let label = |p: Option<&ChartPoint>| p.map(|p| escape(&p.label)).unwrap_or_default();
    format!(
        "<div class=\"ends\"><span>max {}{unit}</span><span>min {}{unit}</span></div>\n\
         <svg class=\"line\" viewBox=\"0 0 {WIDTH} {HEIGHT}\"><polyline points=\"{}\"/>{dots}</svg>\n\
         <div class=\"ends\"><span>{}</span><span>{}</span></div>",
        format_value(max),
        format_value(min),
        path.trim_end(),
        label(points.first()),
        label(points.last())
    )
}

/// Code, highlighted once per theme; the page shows the one that applies.
fn code(text: &str, language: Option<&str>, numbered: bool) -> String {
    let numbers = if numbered { " numbered" } else { "" };
    let block = |theme: &str, lines: Vec<String>| {
        let lines: String = lines.into_iter().map(|l| format!("<span class=\"l\">{l}</span>\n")).collect();
        format!("<pre class=\"source{theme}{numbers}\"><code>{lines}</code></pre>")
    };
    let painted = |dark: bool| {
        let lines = highlight::highlight(text, language, dark)?;
        Some(lines.iter().map(|l| painted_line(l)).collect::<Vec<_>>())
    };
    match (painted(false), painted(true)) {
        (Some(light), Some(dark)) => block(" light", light) + &block(" dark", dark),
        _ => block("", text.lines().map(escape).collect()),
    }
}

fn painted_line(spans: &[highlight::Span]) -> String {
    let mut out = String::new();
    for span in spans {
        if span.text.trim().is_empty() {
            out.push_str(&escape(&span.text));
            continue;
        }
        let [r, g, b] = span.color;
        let weight = if span.bold { ";font-weight:600" } else { "" };
        let slant = if span.italic { ";font-style:italic" } else { "" };
        let text = escape(&span.text);
        out.push_str(&format!("<span style=\"color:#{r:02x}{g:02x}{b:02x}{weight}{slant}\">{text}</span>"));
    }
    out
}

fn mermaid_picture(source: &str, alt: &str) -> std::result::Result<String, String> {
    let (light, dark) = (mermaid::to_svg(source, false)?, mermaid::to_svg(source, true)?);
    Ok(format!("<div class=\"diagram\">{}</div>", svg_image(&light, Some(&dark), alt)?))
}

/// An SVG as an image, not inline: there it cannot run anything, and two
/// diagrams on a page cannot mix up their internal names.
fn svg_image(light: &str, dark: Option<&str>, alt: &str) -> std::result::Result<String, String> {
    let url = |svg: &str| format!("data:image/svg+xml;base64,{}", STANDARD.encode(svg));
    let (width, _) = diagram::svg_size(light)?;
    let image = format!("<img class=\"picture\" width=\"{}\" src=\"{}\" alt=\"{alt}\">", width.ceil(), url(light));
    Ok(match dark {
        Some(dark) => {
            let dark = url(dark);
            format!("<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"{dark}\">{image}</picture>")
        }
        None => image,
    })
}

/// Markdown as HTML. As in the window, HTML written inside it is shown as
/// text and remote images are not loaded; web links do work here.
fn markdown(source: &str) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let html = |text: &str| Event::InlineHtml(text.to_string().into());
    let mut events: Vec<Event> = Vec::new();
    let mut fence: Option<(Option<String>, String)> = None;
    let mut links: Vec<bool> = Vec::new();
    let mut in_table = false;
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().map(str::to_string),
                    CodeBlockKind::Indented => None,
                };
                fence = Some((language, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                let (language, text) = fence.take().unwrap_or_default();
                let diagram = language.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("mermaid"));
                let drawn = diagram.then(|| mermaid_picture(&text, "").ok()).flatten();
                events.push(Event::Html(drawn.unwrap_or_else(|| code(&text, language.as_deref(), false)).into()));
            }
            Event::Text(text) if fence.is_some() => {
                if let Some((_, code)) = &mut fence {
                    code.push_str(&text);
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let ok = validate_url(&dest_url).is_ok() || dest_url.to_ascii_lowercase().starts_with("mailto:");
                links.push(ok);
                if ok {
                    let url = escape(&dest_url);
                    events.push(html(&format!("<a href=\"{url}\" target=\"_blank\" rel=\"noopener noreferrer\">")));
                }
            }
            Event::End(TagEnd::Link) => {
                if links.pop() == Some(true) {
                    events.push(html("</a>"));
                }
            }
            Event::Start(Tag::Image { .. }) => events.push(html("<span class=\"weak\">[image: ")),
            Event::End(TagEnd::Image) => events.push(html("]</span>")),
            Event::Start(Tag::HtmlBlock) => events.push(html("<p class=\"weak text\">")),
            Event::End(TagEnd::HtmlBlock) => events.push(html("</p>")),
            Event::Start(Tag::Table(align)) => {
                in_table = true;
                events.extend([html("<div class=\"scroll\">"), Event::Start(Tag::Table(align))]);
            }
            Event::End(TagEnd::Table) => {
                in_table = false;
                events.extend([Event::End(TagEnd::Table), html("</div>")]);
            }
            Event::InlineHtml(tag) if in_table && is_line_break(&tag) => events.push(Event::HardBreak),
            Event::Html(text) | Event::InlineHtml(text) => events.push(Event::Text(text)),
            other => events.push(other),
        }
    }
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, events.into_iter());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_cannot_smuggle_markup_or_links() {
        let html = markdown(
            "# T\n\n<script>alert(1)</script>\n\nhi <img src=x onerror=a()> \
             [bad](javascript:alert(1)) [file](file:///C:/x) [ok](https://example.com/?a=1&b=2) ![pic](https://evil.test/p.png)",
        );
        assert!(html.contains("<h1>T</h1>"), "{html}");
        assert!(!html.contains("<script") && !html.contains("<img") && !html.contains("javascript:"), "{html}");
        assert!(!html.contains("file:///") && !html.contains("evil.test"), "{html}");
        assert!(html.contains("&lt;script&gt;alert(1)"), "{html}");
        assert!(html.contains("<a href=\"https://example.com/?a=1&amp;b=2\" target=\"_blank\""), "{html}");
        assert!(html.contains("[image: pic]"), "{html}");
    }

    #[test]
    fn markdown_keeps_tables_code_and_diagrams() {
        let html = markdown(
            "| a | b |\n|---|--:|\n| x<br>y | `<z>` |\n\n```rust\nfn main() {}\n```\n\n```mermaid\nflowchart LR; A-->B\n```\n",
        );
        assert!(html.contains("x<br />\ny"), "{html}");
        assert!(html.contains("<code>&lt;z&gt;</code>"), "{html}");
        assert!(html.contains("source light") && html.contains("source dark"), "{html}");
        assert_eq!(html.matches("data:image/svg+xml;base64,").count(), 2);
        // A diagram that cannot be drawn is still shown, as text.
        assert!(markdown("```mermaid\n<nope>\n```").contains("&lt;nope&gt;"));
    }

    #[test]
    fn code_is_escaped_with_and_without_highlighting() {
        for language in [Some("rust"), None, Some("no-such-language")] {
            let html = code("let a = \"</code><script>\";\n\nb", language, true);
            assert!(!html.contains("<script>"), "{html}");
            assert_eq!(html.matches("class=\"l\"").count() % 3, 0, "{html}");
        }
    }

    #[test]
    fn charts_survive_flat_negative_and_single_values() {
        let p = |label: &str, value| ChartPoint { label: label.into(), value };
        let html = bars(&[p("a<b", -2.0), p("c", 4.0)], "ms");
        assert!(html.contains("a&lt;b") && html.contains("class=\"negative\" style=\"width:50.00%\""), "{html}");
        for points in [vec![p("one", 3.0)], vec![p("a", 1.0), p("b", 1.0)]] {
            assert!(!line(&points, "s").contains("NaN"));
        }
        assert!(!bars(&[p("zero", 0.0)], "").contains("NaN"));
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(size_label(1), "1 KB");
        assert_eq!(size_label(5 * 1024 * 1024), "5.0 MB");
    }
}
