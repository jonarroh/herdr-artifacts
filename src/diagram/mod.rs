//! Diagrams: Mermaid and Excalidraw scenes, turned into SVG and rasterized
//! with resvg. No browser, Node.js or network is involved: both run in
//! process, in pure Rust.
//!
//! The SVG is produced on demand (when a diagram is on screen), so the stored
//! artifact keeps only the source and the diagram follows the window's theme.

pub mod excalidraw;
pub mod mermaid;

use std::sync::OnceLock;

use image::RgbaImage;
use resvg::{tiny_skia, usvg};

/// Largest side of a rasterized diagram, in pixels; GPUs cap texture sizes.
pub const MAX_SIDE: u32 = 4096;

/// System fonts, scanned once per process and only when text first needs
/// one (scanning takes ~100 ms).
fn fonts() -> &'static usvg::FontdbResolver {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            if cfg!(windows) {
                db.set_sans_serif_family("Segoe UI");
                db.set_serif_family("Times New Roman");
                db.set_monospace_family("Consolas");
                db.set_cursive_family("Segoe Print");
            }
            db
        })
    })
}

/// Natural size of an SVG document, in CSS pixels.
pub fn svg_size(svg: &str) -> Result<(f32, f32), String> {
    let tree = parse(svg)?;
    Ok((tree.size().width(), tree.size().height()))
}

fn parse(svg: &str) -> Result<usvg::Tree, String> {
    let options = usvg::Options {
        font_family: if cfg!(windows) { "Segoe UI".into() } else { "sans-serif".into() },
        ..Default::default()
    };
    let resolvers = usvg::Resolvers { font: fonts(), ..Default::default() };
    usvg::Tree::from_str(svg, &options, &resolvers).map_err(|e| format!("invalid SVG: {e}"))
}

/// Rasterize `svg` at `scale` (1.0 = its natural size), shrunk if needed so
/// neither side exceeds `max_side`. `background` fills transparent areas.
pub fn rasterize(svg: &str, scale: f32, max_side: u32, background: Option<[u8; 4]>) -> Result<RgbaImage, String> {
    let tree = parse(svg)?;
    let size = tree.size();
    let longest = size.width().max(size.height()).max(1.0);
    let scale = scale.clamp(0.05, 8.0).min(max_side as f32 / longest);
    let width = (size.width() * scale).ceil().max(1.0) as u32;
    let height = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("the diagram is too large to draw")?;
    if let Some([r, g, b, a]) = background {
        pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, a));
    }
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    // tiny-skia stores premultiplied alpha; images expect straight alpha.
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for pixel in pixmap.pixels() {
        let c = pixel.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    RgbaImage::from_raw(width, height, rgba).ok_or_else(|| "could not build the image".to_string())
}

/// Escape text for SVG content and attribute values.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_a_simple_svg() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#ff0000"/></svg>"##;
        assert_eq!(svg_size(svg).unwrap(), (40.0, 20.0));
        let image = rasterize(svg, 2.0, MAX_SIDE, None).unwrap();
        assert_eq!(image.dimensions(), (80, 40));
        assert_eq!(image.get_pixel(10, 10).0, [255, 0, 0, 255]);
        let capped = rasterize(svg, 8.0, 100, None).unwrap();
        assert_eq!(capped.width(), 100);
    }

    #[test]
    fn escapes_markup() {
        assert_eq!(escape("a<b & \"c\""), "a&lt;b &amp; &quot;c&quot;");
    }
}
