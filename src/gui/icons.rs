//! The window's icons: thin outlines drawn from SVG, so they look the same on
//! every machine whatever fonts it has.

use std::collections::HashMap;

use eframe::egui::{self, Color32, ColorImage, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2, vec2};

use crate::diagram;

/// The shapes of an icon, on a 24 by 24 grid. `#` fills one instead of
/// drawing its outline.
fn shapes(name: &str) -> &'static str {
    match name {
        "image" => r#"<rect x="3" y="4" width="18" height="16" rx="2.6"/><circle cx="8" cy="9" r="1.5" #/><circle cx="16.4" cy="8.2" r="1" #/><path d="M3.4 17.6 8.6 12.6l2.6 2.5 4.6-4.7 4.9 5"/>"#,
        "gallery" => r#"<rect x="2.8" y="7" width="14.6" height="13.4" rx="2.4"/><path d="M6.6 3.6h11.6a2.8 2.8 0 0 1 2.8 2.8v10.2M3.2 18l4-4 2.5 2.4 3-3 4.3 4.2"/><circle cx="7" cy="11" r="1.2" #/>"#,
        "chart" => r#"<rect x="3" y="4" width="18" height="16" rx="2.6"/><path d="M7 16v-2.2M10.3 16v-5M13.7 16v-3M17 16V8.4"/>"#,
        "audio" => r#"<circle cx="6.6" cy="17.6" r="2.8"/><circle cx="17.2" cy="15.4" r="2.8"/><path d="M9.4 17.6V6.2L20 4v11.4M9.4 10 20 7.8"/>"#,
        "video" => r#"<rect x="3" y="5" width="18" height="14" rx="2.6"/><path d="M10 9v6l5-3z" #/>"#,
        "markdown" => r#"<path d="M7 3.5h8l4.5 4.5v9.5a3 3 0 0 1-3 3H7a2.5 2.5 0 0 1-2.5-2.5V6A2.5 2.5 0 0 1 7 3.5zM8.2 9h3.5M8.2 12.7h7.6M8.2 16.3h5"/>"#,
        "message" => r#"<path d="M5.4 4h13.2A2.4 2.4 0 0 1 21 6.4v8.2a2.4 2.4 0 0 1-2.4 2.4H12l-4.8 3.8V17H5.4A2.4 2.4 0 0 1 3 14.6V6.4A2.4 2.4 0 0 1 5.4 4zM7.6 8.8h8.8M7.6 12.4h5.4"/>"#,
        "qr" => r#"<rect x="3.5" y="3.5" width="6.5" height="6.5" rx="1.2"/><rect x="14" y="3.5" width="6.5" height="6.5" rx="1.2"/><rect x="3.5" y="14" width="6.5" height="6.5" rx="1.2"/><path d="M14 14h2.8v2.8M20.5 14v.1M20.5 17.5v3h-3M14 20.5v-.1"/>"#,
        "code" => r#"<rect x="3" y="4" width="18" height="16" rx="2.6"/><path d="M8.8 9.2 6.2 12l2.6 2.8M15.2 9.2l2.6 2.8-2.6 2.8M13 8.2l-2 7.6"/>"#,
        "table" => r#"<rect x="3" y="4" width="18" height="16" rx="2.6"/><path d="M3 9.4h18M3 14.7h18M9.4 9.4V20"/>"#,
        "mermaid" => r#"<rect x="8.5" y="3" width="7" height="5.2" rx="1.4"/><rect x="2.8" y="15.8" width="7" height="5.2" rx="1.4"/><rect x="14.2" y="15.8" width="7" height="5.2" rx="1.4"/><path d="M12 8.2V12M6.3 15.8V14a2 2 0 0 1 2-2h7.4a2 2 0 0 1 2 2v1.8"/>"#,
        "excalidraw" => r#"<path d="M4 20l1.2-4.7L16 4.5a2 2 0 0 1 2.8 0l.7.7a2 2 0 0 1 0 2.8L8.7 18.8zM13.9 6.6l3.5 3.5"/>"#,
        "secret" => r#"<circle cx="8" cy="15.6" r="4.2"/><path d="M11 12.6 20 3.6M16 7.6l3 3"/>"#,
        "download" => r#"<path d="M12 3.5v11.5M7.6 10.8 12 15.2l4.4-4.4M4 15.5v3.7a1.3 1.3 0 0 0 1.3 1.3h13.4a1.3 1.3 0 0 0 1.3-1.3v-3.7"/>"#,
        "open" => r#"<path d="M15 4h5v5M20 4l-6 6M9 20H4v-5M4 20l6-6M4 8.5V5.2A1.2 1.2 0 0 1 5.2 4h3.3M20 15.5v3.3a1.2 1.2 0 0 1-1.2 1.2h-3.3"/>"#,
        "share" => r#"<path d="M12 15V3.6M7.8 7.6 12 3.4l4.2 4.2M8 10.5H5.3A1.3 1.3 0 0 0 4 11.8v7.4a1.3 1.3 0 0 0 1.3 1.3h13.4a1.3 1.3 0 0 0 1.3-1.3v-7.4a1.3 1.3 0 0 0-1.3-1.3H16"/>"#,
        "copy" => r#"<rect x="8.5" y="8.5" width="12" height="12" rx="2.4"/><path d="M15.5 8.5V6a2.4 2.4 0 0 0-2.4-2.4H6A2.4 2.4 0 0 0 3.6 6v7.1A2.4 2.4 0 0 0 6 15.5h2.5"/>"#,
        "trash" => r#"<path d="M4 7h16M9 7V4.4h6V7M6 7l.9 12.2A1.4 1.4 0 0 0 8.3 20.5h7.4a1.4 1.4 0 0 0 1.4-1.3L18 7M10 11v5.5M14 11v5.5"/>"#,
        "search" => r#"<circle cx="10.8" cy="10.8" r="6.3"/><path d="M15.5 15.5 20.5 20.5"/>"#,
        "plus" => r#"<path d="M12 4.5v15M4.5 12h15"/>"#,
        "minus" => r#"<path d="M4.5 12h15"/>"#,
        "fit" => r#"<path d="M4 9V5.2A1.2 1.2 0 0 1 5.2 4H9M15 4h3.8A1.2 1.2 0 0 1 20 5.2V9M20 15v3.8a1.2 1.2 0 0 1-1.2 1.2H15M9 20H5.2A1.2 1.2 0 0 1 4 18.8V15"/>"#,
        "left" => r#"<path d="M14.8 5 8 12l6.8 7"/>"#,
        "right" => r#"<path d="M9.2 5 16 12l-6.8 7"/>"#,
        "close" => r#"<path d="M5.5 5.5l13 13M18.5 5.5l-13 13"/>"#,
        "spark" => r#"<path d="M10.5 5c.9 5.4 2.6 7.1 8 8-5.4.9-7.1 2.6-8 8-.9-5.4-2.6-7.1-8-8 5.4-.9 7.1-2.6 8-8zM18.5 2.5v5M16 5h5"/>"#,
        // A type this version does not know.
        _ => r#"<rect x="3" y="4" width="18" height="16" rx="2.6"/><path d="M8 12h.1M12 12h.1M16 12h.1"/>"#,
    }
}

fn svg(name: &str) -> String {
    let shapes = shapes(name).replace('#', r#"fill="white" stroke="none""#);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="white" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">{shapes}</svg>"#
    )
}

type Textures = HashMap<(&'static str, u32), TextureHandle>;

/// Paint an icon centred on `at`, `size` points wide.
pub fn paint(painter: &Painter, name: &'static str, at: Pos2, size: f32, color: Color32) {
    let ctx = painter.ctx();
    let pixels = (size * ctx.pixels_per_point()).round().max(1.0) as u32;
    let memo = Id::unique("icons");
    let known = ctx.data(|d| d.get_temp::<std::sync::Arc<Textures>>(memo)).unwrap_or_default();
    let texture = match known.get(&(name, pixels)) {
        Some(texture) => texture.clone(),
        None => {
            let Ok(image) = diagram::rasterize(&svg(name), pixels as f32 / 24.0, pixels, None) else { return };
            let side = [image.width() as usize, image.height() as usize];
            let image = ColorImage::from_rgba_unmultiplied(side, image.as_raw());
            let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
            let mut all = (*known).clone();
            all.insert((name, pixels), texture.clone());
            ctx.data_mut(|d| d.insert_temp(memo, std::sync::Arc::new(all)));
            texture
        }
    };
    // On whole pixels, so the thin lines stay sharp.
    let ppp = ctx.pixels_per_point();
    let corner = ((at - vec2(size, size) / 2.0) * ppp).round() / ppp;
    let rect = Rect::from_min_size(corner, vec2(pixels as f32, pixels as f32) / ppp);
    painter.image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
}

/// The cassette, for the taskbar and the window switcher.
pub fn app() -> egui::IconData {
    const SIDE: u32 = 256;
    match diagram::rasterize(include_str!("../../assets/icon.svg"), SIDE as f32 / 64.0, SIDE, None) {
        Ok(image) => egui::IconData { width: image.width(), height: image.height(), rgba: image.into_raw() },
        Err(_) => egui::IconData::default(),
    }
}

/// The icon of an artifact type.
pub fn of_kind(kind: &str) -> &'static str {
    crate::protocol::artifact::ARTIFACT_TYPES.into_iter().find(|k| *k == kind).unwrap_or("other")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_icon_is_drawn_on_a_clear_background() {
        let icon = app();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba[3], 0, "the corner is transparent");
        assert_eq!(icon.rgba[(128 * 256 + 12) * 4 + 3], 255, "the casing is solid");
    }

    #[test]
    fn every_icon_draws_something_of_its_own() {
        let controls =
            ["download", "open", "share", "copy", "trash", "search", "plus", "minus", "fit", "left", "right", "close", "spark"];
        for name in crate::protocol::artifact::ARTIFACT_TYPES.into_iter().chain(controls) {
            assert_ne!(shapes(name), shapes("other"), "{name} has no icon");
            let image = diagram::rasterize(&svg(name), 2.0, 48, None).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(image.pixels().filter(|p| p.0[3] > 200).count() > 20, "{name} is empty");
        }
    }
}
