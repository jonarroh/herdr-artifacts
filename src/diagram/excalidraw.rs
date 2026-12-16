//! Excalidraw scenes (the `.excalidraw` JSON format) drawn as SVG.
//!
//! The drawing is clean rather than hand-drawn: shapes keep their geometry,
//! colours, fills (solid, hachure, cross-hatch), stroke styles, rotation,
//! opacity, arrowheads, text and embedded images, but not rough.js's jitter.

use std::{collections::BTreeMap, f64::consts::PI, fmt::Write as _};

use serde::Deserialize;
use serde_json::Value;

use super::escape;

/// More elements than this is not a diagram meant to be read on a screen.
const MAX_ELEMENTS: usize = 20_000;
/// Space around the drawing, in scene units.
const PADDING: f64 = 24.0;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Scene {
    pub elements: Vec<Element>,
    pub app_state: AppState,
    pub files: BTreeMap<String, FileData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppState {
    pub view_background_color: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FileData {
    pub mime_type: String,
    #[serde(rename = "dataURL")]
    pub data_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Roundness {
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Element {
    #[serde(rename = "type")]
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub angle: f64,
    pub stroke_color: String,
    pub background_color: String,
    pub fill_style: String,
    pub stroke_width: f64,
    pub stroke_style: String,
    pub opacity: f64,
    pub roundness: Option<Roundness>,
    pub is_deleted: bool,
    pub points: Vec<[f64; 2]>,
    pub start_arrowhead: Option<String>,
    pub end_arrowhead: Option<String>,
    pub text: String,
    pub font_size: f64,
    pub font_family: Value,
    pub text_align: String,
    pub vertical_align: String,
    pub line_height: Option<f64>,
    pub file_id: Option<String>,
    pub scale: Option<[f64; 2]>,
    pub name: Option<String>,
    pub link: Option<String>,
}

impl Default for Element {
    fn default() -> Self {
        Self {
            kind: String::new(),
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            angle: 0.0,
            stroke_color: "#1e1e1e".into(),
            background_color: "transparent".into(),
            fill_style: "solid".into(),
            stroke_width: 2.0,
            stroke_style: "solid".into(),
            opacity: 100.0,
            roundness: None,
            is_deleted: false,
            points: Vec::new(),
            start_arrowhead: None,
            end_arrowhead: None,
            text: String::new(),
            font_size: 20.0,
            font_family: Value::Null,
            text_align: "left".into(),
            vertical_align: "top".into(),
            line_height: None,
            file_id: None,
            scale: None,
            name: None,
            link: None,
        }
    }
}

/// Parse and check a scene: the `.excalidraw` file, or just `{"elements": […]}`.
pub fn parse(value: &Value) -> Result<Scene, String> {
    // A bare array of elements is accepted too.
    let scene: Scene = match value {
        Value::Array(_) => Scene {
            elements: serde_json::from_value(value.clone()).map_err(|e| format!("excalidraw elements: {e}"))?,
            ..Scene::default()
        },
        _ => serde_json::from_value(value.clone()).map_err(|e| format!("excalidraw scene: {e}"))?,
    };
    if scene.elements.len() > MAX_ELEMENTS {
        return Err(format!("the scene has more than {MAX_ELEMENTS} elements"));
    }
    if !scene.elements.iter().any(|e| !e.is_deleted) {
        return Err("the excalidraw scene has no elements".into());
    }
    Ok(scene)
}

/// The JSON Excalidraw itself puts on the clipboard: pasting it into
/// excalidraw.com recreates the drawing.
pub fn clipboard(value: &Value) -> String {
    let (elements, files) = parts(value);
    serde_json::json!({"type": "excalidraw/clipboard", "elements": elements, "files": files}).to_string()
}

/// The scene as an `.excalidraw` file.
pub fn document(value: &Value) -> String {
    let (elements, files) = parts(value);
    serde_json::json!({"type": "excalidraw", "version": 2, "source": "proyector", "elements": elements, "files": files})
        .to_string()
}

fn parts(value: &Value) -> (Value, Value) {
    let (elements, files) = match value {
        Value::Array(_) => (value.clone(), Value::Object(Default::default())),
        _ => (
            value.get("elements").cloned().unwrap_or(Value::Array(Vec::new())),
            value.get("files").cloned().unwrap_or(Value::Object(Default::default())),
        ),
    };
    (elements, files)
}

/// Number formatting for SVG attributes: short and without `-0`.
fn n(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".into() } else { s.to_string() }
}

/// Only plain colour syntax reaches the SVG.
fn color(value: &str, fallback: &str) -> String {
    let value = value.trim();
    let safe = !value.is_empty()
        && value.len() <= 40
        && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '(' | ')' | ',' | '.' | ' ' | '%'));
    match value {
        _ if !safe => fallback.to_string(),
        "transparent" => "none".to_string(),
        _ => value.to_string(),
    }
}

fn font(family: &Value) -> &'static str {
    match family.as_u64().unwrap_or(1) {
        // Virgil, Excalifont: hand-written.
        1 | 5 => "'Segoe Print', 'Comic Sans MS', cursive",
        // Cascadia, Comic Shanns: code.
        3 | 8 => "'Cascadia Code', Consolas, monospace",
        // Lilita One.
        7 => "'Segoe UI Black', 'Arial Black', sans-serif",
        // Helvetica, Nunito and anything newer.
        _ => "'Segoe UI', Helvetica, Arial, sans-serif",
    }
}

type Point = (f64, f64);

fn rotate(p: Point, center: Point, angle: f64) -> Point {
    let (s, c) = angle.sin_cos();
    let (dx, dy) = (p.0 - center.0, p.1 - center.1);
    (center.0 + dx * c - dy * s, center.1 + dx * s + dy * c)
}

impl Element {
    fn center(&self) -> Point {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    fn is_linear(&self) -> bool {
        matches!(self.kind.as_str(), "line" | "arrow" | "freedraw")
    }

    fn absolute_points(&self) -> Vec<Point> {
        self.points.iter().map(|[px, py]| (self.x + px, self.y + py)).collect()
    }

    /// Points that bound the element, before rotation.
    fn outline(&self) -> Vec<Point> {
        if self.is_linear() && !self.points.is_empty() {
            return self.absolute_points();
        }
        let (x, y, w, h) = (self.x, self.y, self.width, self.height);
        vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
    }

    fn bounds(&self) -> (f64, f64, f64, f64) {
        let center = self.center();
        let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in self.outline() {
            let (px, py) = rotate(p, center, self.angle);
            b = (b.0.min(px), b.1.min(py), b.2.max(px), b.3.max(py));
        }
        // Frames carry their name above them.
        if matches!(self.kind.as_str(), "frame" | "magicframe") {
            b.1 -= 24.0;
        }
        b
    }

    /// `stroke`, width and dash attributes.
    fn stroke(&self) -> String {
        let width = self.stroke_width.max(0.5);
        let mut out = format!(
            r#"stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round""#,
            color(&self.stroke_color, "#1e1e1e"),
            n(width)
        );
        match self.stroke_style.as_str() {
            "dashed" => {
                let _ = write!(out, r#" stroke-dasharray="8 {}""#, n(8.0 + width));
            }
            "dotted" => {
                let _ = write!(out, r#" stroke-dasharray="1.5 {}""#, n(6.0 + width));
            }
            _ => {}
        }
        out
    }
}

struct Writer<'a> {
    scene: &'a Scene,
    defs: String,
    body: String,
    patterns: usize,
    background: String,
}

impl Writer<'_> {
    /// The `fill` attribute value, adding a hatch pattern when needed.
    fn fill(&mut self, e: &Element) -> String {
        let fill = color(&e.background_color, "none");
        if fill == "none" || matches!(e.fill_style.as_str(), "solid" | "") {
            return fill;
        }
        self.patterns += 1;
        let id = format!("hatch{}", self.patterns);
        let gap = (e.stroke_width * 4.0).max(6.0);
        let width = (e.stroke_width / 2.0).max(0.8);
        let cross = if e.fill_style == "cross-hatch" {
            format!(r#"<line x1="0" y1="{0}" x2="{1}" y2="{0}" stroke="{fill}" stroke-width="{2}"/>"#, n(gap / 2.0), n(gap), n(width))
        } else {
            String::new()
        };
        let _ = write!(
            self.defs,
            r#"<pattern id="{id}" patternUnits="userSpaceOnUse" width="{g}" height="{g}" patternTransform="rotate(-41)"><line x1="{h}" y1="0" x2="{h}" y2="{g}" stroke="{fill}" stroke-width="{w}"/>{cross}</pattern>"#,
            g = n(gap),
            h = n(gap / 2.0),
            w = n(width),
        );
        format!("url(#{id})")
    }

    fn element(&mut self, e: &Element) {
        let opacity = (e.opacity / 100.0).clamp(0.0, 1.0);
        let (cx, cy) = e.center();
        let mut group = format!(r#"<g opacity="{}""#, n(opacity));
        if e.angle != 0.0 && !e.is_linear() {
            let _ = write!(group, r#" transform="rotate({} {} {})""#, n(e.angle * 180.0 / PI), n(cx), n(cy));
        }
        group.push('>');
        let shape = match e.kind.as_str() {
            "rectangle" => self.rectangle(e),
            "ellipse" => {
                let fill = self.fill(e);
                format!(
                    r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}" fill="{fill}" {}/>"#,
                    n(cx),
                    n(cy),
                    n(e.width.abs() / 2.0),
                    n(e.height.abs() / 2.0),
                    e.stroke()
                )
            }
            "diamond" => {
                let fill = self.fill(e);
                let (x, y, w, h) = (e.x, e.y, e.width, e.height);
                format!(
                    r#"<polygon points="{},{} {},{} {},{} {},{}" fill="{fill}" {}/>"#,
                    n(x + w / 2.0),
                    n(y),
                    n(x + w),
                    n(y + h / 2.0),
                    n(x + w / 2.0),
                    n(y + h),
                    n(x),
                    n(y + h / 2.0),
                    e.stroke()
                )
            }
            "line" | "arrow" => self.linear(e),
            "freedraw" => freedraw(e),
            "text" => text(e),
            "image" => self.image(e),
            "frame" | "magicframe" => frame(e),
            "embeddable" | "iframe" => {
                let label = e.link.as_deref().unwrap_or("embedded content");
                format!(
                    r##"<rect x="{}" y="{}" width="{}" height="{}" rx="8" fill="#f1f3f5" stroke="#868e96"/><text x="{}" y="{}" font-family="'Segoe UI', sans-serif" font-size="14" fill="#495057" text-anchor="middle">{}</text>"##,
                    n(e.x),
                    n(e.y),
                    n(e.width.abs()),
                    n(e.height.abs()),
                    n(cx),
                    n(cy),
                    escape(label)
                )
            }
            _ => return,
        };
        let _ = write!(self.body, "{group}{shape}</g>");
    }

    fn rectangle(&mut self, e: &Element) -> String {
        let fill = self.fill(e);
        let (w, h) = (e.width.abs(), e.height.abs());
        // Excalidraw's corner radius: proportional, or fixed beyond a size.
        let radius = match &e.roundness {
            None => 0.0,
            Some(r) if r.kind == 3 => {
                let side = w.min(h);
                if side <= 128.0 { side * 0.25 } else { r.value.unwrap_or(32.0) }
            }
            Some(_) => w.min(h) * 0.25,
        };
        format!(
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{r}" ry="{r}" fill="{fill}" {}/>"#,
            n(e.x.min(e.x + e.width)),
            n(e.y.min(e.y + e.height)),
            n(w),
            n(h),
            e.stroke(),
            r = n(radius)
        )
    }

    fn linear(&mut self, e: &Element) -> String {
        let points = rotated_points(e);
        if points.len() < 2 {
            return String::new();
        }
        let closed = points.len() > 2 && distance(points[0], points[points.len() - 1]) < 1.0;
        let fill = if closed && e.kind == "line" { self.fill(e) } else { "none".to_string() };
        let mut out = format!(r#"<path d="{}" fill="{fill}" {}/>"#, path(&points, e.roundness.is_some()), e.stroke());
        let stroke = color(&e.stroke_color, "#1e1e1e");
        let width = e.stroke_width.max(0.5);
        let n_pts = points.len();
        if let Some(head) = &e.end_arrowhead {
            out.push_str(&arrowhead(head, points[n_pts - 2], points[n_pts - 1], &stroke, width, &self.background));
        }
        if let Some(head) = &e.start_arrowhead {
            out.push_str(&arrowhead(head, points[1], points[0], &stroke, width, &self.background));
        }
        out
    }

    fn image(&self, e: &Element) -> String {
        let data = e.file_id.as_ref().and_then(|id| self.scene.files.get(id)).map(|f| f.data_url.as_str());
        let (x, y, w, h) = (e.x, e.y, e.width.abs(), e.height.abs());
        match data.filter(|d| d.starts_with("data:image/")) {
            Some(data) => {
                let [sx, sy] = e.scale.unwrap_or([1.0, 1.0]);
                let (cx, cy) = e.center();
                // A negative scale mirrors the image around its centre.
                let flip = if sx < 0.0 || sy < 0.0 {
                    format!(
                        r#" transform="translate({} {}) scale({} {}) translate({} {})""#,
                        n(cx),
                        n(cy),
                        n(sx.signum()),
                        n(sy.signum()),
                        n(-cx),
                        n(-cy)
                    )
                } else {
                    String::new()
                };
                format!(
                    r#"<image x="{}" y="{}" width="{}" height="{}" preserveAspectRatio="none" href="{}"{flip}/>"#,
                    n(x),
                    n(y),
                    n(w),
                    n(h),
                    escape(data)
                )
            }
            None => format!(
                r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#f1f3f5" stroke="#adb5bd" stroke-dasharray="6 6"/>"##,
                n(x),
                n(y),
                n(w),
                n(h)
            ),
        }
    }
}

fn distance(a: Point, b: Point) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Linear elements rotate their points around the element's centre.
fn rotated_points(e: &Element) -> Vec<Point> {
    let center = e.center();
    e.absolute_points().into_iter().map(|p| rotate(p, center, e.angle)).collect()
}

/// A path through `points`; `smooth` uses a Catmull-Rom curve, which is what
/// Excalidraw's rounded lines look like.
fn path(points: &[Point], smooth: bool) -> String {
    let mut d = format!("M{} {}", n(points[0].0), n(points[0].1));
    if !smooth || points.len() < 3 {
        for p in &points[1..] {
            let _ = write!(d, " L{} {}", n(p.0), n(p.1));
        }
        return d;
    }
    for i in 0..points.len() - 1 {
        let p0 = if i == 0 { points[0] } else { points[i - 1] };
        let (p1, p2) = (points[i], points[i + 1]);
        let p3 = if i + 2 < points.len() { points[i + 2] } else { p2 };
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        let _ = write!(d, " C{} {} {} {} {} {}", n(c1.0), n(c1.1), n(c2.0), n(c2.1), n(p2.0), n(p2.1));
    }
    d
}

/// An arrowhead at `tip`, pointing away from `from`.
fn arrowhead(kind: &str, from: Point, tip: Point, stroke: &str, width: f64, background: &str) -> String {
    let length = distance(from, tip);
    if length < 0.5 {
        return String::new();
    }
    let (size, spread) = match kind {
        "arrow" => (25.0, 20.0),
        "bar" => (15.0, 90.0),
        "diamond" | "diamond_outline" => (12.0, 25.0),
        "dot" | "circle" | "circle_outline" => (15.0, 0.0),
        _ => (15.0, 25.0),
    };
    let ratio = if kind.starts_with("diamond") { 0.25 } else { 0.5 };
    let size: f64 = f64::min(size, length * ratio) + width;
    let dir = ((tip.0 - from.0) / length, (tip.1 - from.1) / length);
    let back = |s: f64, degrees: f64| {
        let a = degrees.to_radians();
        let (sin, cos) = a.sin_cos();
        // Rotate the reversed direction by ±a.
        let (bx, by) = (-dir.0, -dir.1);
        (tip.0 + s * (bx * cos - by * sin), tip.1 + s * (bx * sin + by * cos))
    };
    let attrs = format!(r#"stroke="{stroke}" stroke-width="{}" stroke-linejoin="round" stroke-linecap="round""#, n(width));
    let outline = kind.ends_with("_outline");
    let fill = if outline { background } else { stroke };
    match kind {
        "arrow" => {
            let (l, r) = (back(size, spread), back(size, -spread));
            format!(
                r#"<path d="M{} {} L{} {} L{} {}" fill="none" {attrs}/>"#,
                n(l.0),
                n(l.1),
                n(tip.0),
                n(tip.1),
                n(r.0),
                n(r.1)
            )
        }
        "bar" => {
            let (l, r) = (back(size / 2.0, 90.0), back(size / 2.0, -90.0));
            format!(r#"<path d="M{} {} L{} {}" fill="none" {attrs}/>"#, n(l.0), n(l.1), n(r.0), n(r.1))
        }
        "dot" | "circle" | "circle_outline" => {
            let r = size / 2.0;
            let c = (tip.0 - dir.0 * r, tip.1 - dir.1 * r);
            format!(r#"<circle cx="{}" cy="{}" r="{}" fill="{fill}" {attrs}/>"#, n(c.0), n(c.1), n(r))
        }
        "diamond" | "diamond_outline" => {
            let far = (tip.0 - dir.0 * size * 2.0, tip.1 - dir.1 * size * 2.0);
            let (l, r) = (back(size, spread), back(size, -spread));
            format!(
                r#"<polygon points="{},{} {},{} {},{} {},{}" fill="{fill}" {attrs}/>"#,
                n(tip.0),
                n(tip.1),
                n(l.0),
                n(l.1),
                n(far.0),
                n(far.1),
                n(r.0),
                n(r.1)
            )
        }
        _ => {
            // triangle, triangle_outline and anything unknown.
            let (l, r) = (back(size, spread), back(size, -spread));
            format!(
                r#"<polygon points="{},{} {},{} {},{}" fill="{fill}" {attrs}/>"#,
                n(tip.0),
                n(tip.1),
                n(l.0),
                n(l.1),
                n(r.0),
                n(r.1)
            )
        }
    }
}

fn freedraw(e: &Element) -> String {
    let points = rotated_points(e);
    let stroke = color(&e.stroke_color, "#1e1e1e");
    let width = e.stroke_width.max(0.5) + 1.0;
    match points.as_slice() {
        [] => String::new(),
        [p] => format!(r#"<circle cx="{}" cy="{}" r="{}" fill="{stroke}"/>"#, n(p.0), n(p.1), n(width / 2.0)),
        _ => format!(
            r#"<path d="{}" fill="none" stroke="{stroke}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            path(&points, true),
            n(width)
        ),
    }
}

fn text(e: &Element) -> String {
    let size = if e.font_size > 0.0 { e.font_size } else { 20.0 };
    let line_height = size * e.line_height.filter(|l| *l > 0.0).unwrap_or(1.25);
    let (anchor, x) = match e.text_align.as_str() {
        "center" => ("middle", e.x + e.width / 2.0),
        "right" => ("end", e.x + e.width),
        _ => ("start", e.x),
    };
    let fill = color(&e.stroke_color, "#1e1e1e");
    let mut out = format!(
        r#"<text font-family="{}" font-size="{}" fill="{fill}" text-anchor="{anchor}" xml:space="preserve">"#,
        font(&e.font_family),
        n(size)
    );
    // Baseline of each line: centred in its line box, at ~80% of the em.
    let offset = (line_height - size) / 2.0 + size * 0.8;
    for (i, line) in e.text.lines().enumerate() {
        let y = e.y + i as f64 * line_height + offset;
        let _ = write!(out, r#"<tspan x="{}" y="{}">{}</tspan>"#, n(x), n(y), escape(line));
    }
    out.push_str("</text>");
    out
}

fn frame(e: &Element) -> String {
    let name = e.name.as_deref().filter(|s| !s.is_empty()).unwrap_or("Frame");
    format!(
        r##"<rect x="{}" y="{}" width="{}" height="{}" rx="8" fill="none" stroke="#bbbbbb" stroke-width="1"/><text x="{}" y="{}" font-family="'Segoe UI', sans-serif" font-size="14" fill="#868e96">{}</text>"##,
        n(e.x),
        n(e.y),
        n(e.width.abs()),
        n(e.height.abs()),
        n(e.x),
        n(e.y - 8.0),
        escape(name)
    )
}

/// The scene as a standalone SVG document, on its own background.
pub fn to_svg(scene: &Scene) -> Result<String, String> {
    let visible: Vec<&Element> = scene.elements.iter().filter(|e| !e.is_deleted).collect();
    if visible.is_empty() {
        return Err("the excalidraw scene has no elements".into());
    }
    let mut b = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for e in &visible {
        let (x0, y0, x1, y1) = e.bounds();
        if [x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
            b = (b.0.min(x0), b.1.min(y0), b.2.max(x1), b.3.max(y1));
        }
    }
    if !b.0.is_finite() {
        return Err("the excalidraw scene has no drawable elements".into());
    }
    let stroke = visible.iter().map(|e| e.stroke_width).fold(0.0, f64::max);
    let pad = PADDING + stroke;
    let (x, y) = (b.0 - pad, b.1 - pad);
    let (w, h) = ((b.2 - b.0) + pad * 2.0, (b.3 - b.1) + pad * 2.0);
    let background = scene.app_state.view_background_color.as_deref().map_or("#ffffff".to_string(), |c| {
        let c = color(c, "#ffffff");
        if c == "none" { "#ffffff".into() } else { c }
    });
    let mut writer = Writer { scene, defs: String::new(), body: String::new(), patterns: 0, background: background.clone() };
    for e in visible {
        writer.element(e);
    }
    Ok(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{w}" height="{h}" viewBox="{x} {y} {w} {h}"><defs>{defs}</defs><rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{background}"/>{body}</svg>"#,
        w = n(w),
        h = n(h),
        x = n(x),
        y = n(y),
        defs = writer.defs,
        body = writer.body,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "type": "excalidraw", "version": 2, "source": "https://excalidraw.com",
            "elements": [
                {"id": "r", "type": "rectangle", "x": 0, "y": 0, "width": 200, "height": 100,
                 "strokeColor": "#1971c2", "backgroundColor": "#a5d8ff", "fillStyle": "hachure",
                 "roundness": {"type": 3}, "strokeStyle": "dashed"},
                {"id": "t", "type": "text", "x": 40, "y": 35, "width": 120, "height": 25, "text": "Hola <mundo>",
                 "fontSize": 20, "fontFamily": 1, "textAlign": "center", "containerId": "r"},
                {"id": "a", "type": "arrow", "x": 200, "y": 50, "width": 150, "height": 0,
                 "points": [[0, 0], [150, 0]], "endArrowhead": "arrow", "startArrowhead": "dot"},
                {"id": "e", "type": "ellipse", "x": 350, "y": 0, "width": 120, "height": 100,
                 "backgroundColor": "#ffc9c9", "fillStyle": "solid", "angle": 0.3},
                {"id": "d", "type": "diamond", "x": 0, "y": 150, "width": 100, "height": 80, "fillStyle": "cross-hatch",
                 "backgroundColor": "#b2f2bb"},
                {"id": "f", "type": "freedraw", "x": 200, "y": 150, "width": 50, "height": 30,
                 "points": [[0, 0], [10, 5], [30, 20], [50, 30]]},
                {"id": "gone", "type": "rectangle", "x": 9000, "y": 9000, "width": 10, "height": 10, "isDeleted": true}
            ],
            "appState": {"viewBackgroundColor": "#ffffff"},
            "files": {}
        })
    }

    #[test]
    fn draws_a_scene() {
        let scene = parse(&sample()).unwrap();
        let svg = to_svg(&scene).unwrap();
        assert!(svg.contains("Hola &lt;mundo&gt;"), "text is escaped");
        assert!(svg.contains("<pattern"), "hachure becomes a pattern");
        assert!(svg.contains("stroke-dasharray"), "dashed stroke");
        assert!(svg.contains("rotate("), "rotated ellipse");
        let (w, h) = diagram::svg_size(&svg).unwrap();
        // Deleted elements do not stretch the drawing.
        assert!(w < 600.0 && h < 400.0, "{w}x{h}");
        let image = diagram::rasterize(&svg, 1.0, 2048, None).unwrap();
        assert!(image.width() > 400);
    }

    #[test]
    fn rejects_empty_or_malformed_scenes() {
        assert!(parse(&json!({"elements": []})).is_err());
        assert!(parse(&json!({"elements": [{"type": "rectangle", "isDeleted": true}]})).is_err());
        assert!(parse(&json!({"elements": "nope"})).is_err());
        // A bare array of elements is a scene too.
        parse(&json!([{"type": "rectangle", "x": 0, "y": 0, "width": 10, "height": 10}])).unwrap();
    }

    #[test]
    fn hostile_colours_do_not_reach_the_svg() {
        let value = json!({"elements": [{"type": "rectangle", "width": 10, "height": 10,
            "strokeColor": "red\"/><script>x</script>", "backgroundColor": "url(javascript:x)"}]});
        let svg = to_svg(&parse(&value).unwrap()).unwrap();
        assert!(!svg.contains("script") && !svg.contains("javascript"));
    }

    #[test]
    fn clipboard_format() {
        let text = clipboard(&sample());
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["type"], "excalidraw/clipboard");
        assert_eq!(v["elements"].as_array().unwrap().len(), 7);
    }
}
