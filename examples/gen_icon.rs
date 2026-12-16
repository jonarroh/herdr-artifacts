//! Regenerates `assets/icon.ico` (the icon of the Windows executable) from
//! `assets/icon.svg`: `cargo run --release --example gen_icon`.

use std::io::Cursor;

fn main() {
    let svg = include_str!("../assets/icon.svg");
    let frames: Vec<(u32, Vec<u8>)> = [16u32, 20, 24, 32, 40, 48, 64, 128, 256]
        .into_iter()
        .map(|side| {
            let image = proyector::diagram::rasterize(svg, side as f32 / 64.0, side, None).expect("the icon is valid SVG");
            let mut png = Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).expect("PNG in memory");
            (side, png.into_inner())
        })
        .collect();

    // ICONDIR, one ICONDIRENTRY per size, then the PNGs.
    let mut ico = vec![0, 0, 1, 0, frames.len() as u8, 0];
    let mut offset = 6 + 16 * frames.len() as u32;
    for (side, png) in &frames {
        let side = if *side == 256 { 0 } else { *side as u8 };
        ico.extend([side, side, 0, 0, 1, 0, 32, 0]);
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += png.len() as u32;
    }
    ico.extend(frames.into_iter().flat_map(|(_, png)| png));
    std::fs::write("assets/icon.ico", ico).expect("write assets/icon.ico");
}
