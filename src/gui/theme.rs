//! Colours and widget styling for the native window, which is always dark like
//! the player it imitates. The light scales are for the pages it shares.
//!
//! Every colour comes from a 12-step scale built from one base colour, in the
//! manner of Radix Colors: steps 1–2 are backgrounds, 3–5 component fills,
//! 6–8 borders, 9–10 solid fills and 11–12 text. The steps are spaced in
//! OKLCH, so a hue reads the same in both themes and text on a tint keeps its
//! contrast whatever the hue. Changing [`ACCENT`] re-tints the whole window.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Theme, Visuals, vec2,
};

use super::shell;
use crate::protocol::{Level, Risk};

pub const RADIUS: u8 = 8;
/// The font family of what is printed on the case and on its buttons.
pub const LABEL: &str = "label";

/// The one colour the window is built from.
pub const ACCENT: Color32 = rgb(0xc8491a);
/// Chroma of the neutral greys: a faint tint of the accent's hue.
const NEUTRAL_CHROMA: f32 = 0.02;

pub const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// A step of a scale, numbered 1 to 12 as in Radix.
#[derive(Clone, Copy)]
pub enum Step {
    /// 1: app background.
    App = 0,
    /// 2: subtle background, cards.
    Subtle = 1,
    /// 3: component background.
    Component = 2,
    /// 4: hovered component.
    Hovered = 3,
    /// 6: subtle borders.
    Border = 5,
    /// 9: solid fill, the colour itself.
    Solid = 8,
    /// 11: low-contrast text.
    Text = 10,
    /// 12: high-contrast text.
    Strong = 11,
}

/// One step of the scale built from `base`, for the dark or the light theme.
pub fn step(base: Color32, dark: bool, step: Step) -> Color32 {
    let (l, c, h) = to_oklch(base);
    let i = step as usize;
    let (lightness, chroma) = if dark { (&DARK_L, &DARK_C) } else { (&LIGHT_L, &LIGHT_C) };
    // Steps 9 and 10 keep the colour as it is (10 is its hovered shade).
    let l = match i {
        8 => l,
        9 => l + if dark { 0.04 } else { -0.04 },
        _ => lightness[i],
    };
    from_oklch(l, c * chroma[i], h)
}

const DARK_L: [f32; 12] = [0.17, 0.2, 0.24, 0.27, 0.3, 0.33, 0.38, 0.46, 0.0, 0.0, 0.86, 0.96];
const DARK_C: [f32; 12] = [0.1, 0.12, 0.25, 0.32, 0.38, 0.42, 0.5, 0.62, 1.0, 1.0, 0.75, 0.25];
const LIGHT_L: [f32; 12] = [0.995, 0.982, 0.955, 0.93, 0.905, 0.875, 0.83, 0.76, 0.0, 0.0, 0.44, 0.25];
const LIGHT_C: [f32; 12] = [0.04, 0.08, 0.18, 0.26, 0.32, 0.38, 0.48, 0.62, 1.0, 1.0, 0.9, 0.45];

/// The greys: the accent's hue with almost no chroma.
fn neutral() -> Color32 {
    let (l, _, h) = to_oklch(ACCENT);
    from_oklch(l, NEUTRAL_CHROMA, h)
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        style.visuals = visuals();
        style.spacing.item_spacing = vec2(10.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 7.0);
        style.spacing.interact_size.y = 28.0;
        style.spacing.menu_margin = Margin::same(8);
        for (name, size, family) in [
            (TextStyle::Heading, 21.0, FontFamily::Proportional),
            (TextStyle::Body, 15.0, FontFamily::Proportional),
            (TextStyle::Button, 14.5, FontFamily::Name(LABEL.into())),
            (TextStyle::Small, 12.5, FontFamily::Name(LABEL.into())),
            (TextStyle::Monospace, 13.5, FontFamily::Monospace),
        ] {
            style.text_styles.insert(name, FontId::new(size, family));
        }
    });
}

fn visuals() -> Visuals {
    let dark = true;
    let n = |s| step(neutral(), dark, s);
    let accent = step(ACCENT, dark, Step::Solid);
    let mut v = Visuals::dark();
    v.panel_fill = shell::BACK;
    v.window_fill = shell::SCREEN;
    v.faint_bg_color = n(Step::Component).gamma_multiply(0.55);
    v.extreme_bg_color = n(Step::App);
    v.code_bg_color = n(Step::Component);
    v.hyperlink_color = step(ACCENT, dark, Step::Text);
    v.warn_fg_color = step(level_color(Level::Warning), dark, Step::Text);
    v.error_fg_color = step(level_color(Level::Error), dark, Step::Text);
    v.selection.bg_fill = accent;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.window_stroke = Stroke::new(1.0, n(Step::Border));
    v.widgets.noninteractive.bg_fill = n(Step::Subtle);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, n(Step::Border));
    v.widgets.noninteractive.fg_stroke.color = n(Step::Text);
    for (widget, fill) in [
        (&mut v.widgets.inactive, n(Step::Component)),
        (&mut v.widgets.hovered, n(Step::Hovered)),
        (&mut v.widgets.active, n(Step::Hovered)),
        (&mut v.widgets.open, n(Step::Hovered)),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke.color = n(Step::Strong);
        widget.expansion = 0.0;
    }
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, accent.gamma_multiply(0.7));
    for widget in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(RADIUS);
    }
    v
}

/// The base colour of each artifact type.
pub fn kind_color(kind: &str) -> Color32 {
    match kind {
        "message" => rgb(0x5b8def),
        "qr" => rgb(0x9b72e8),
        "image" => rgb(0xd9669d),
        "gallery" => rgb(0xc65bb0),
        "markdown" => rgb(0x2fa4a9),
        "code" => rgb(0xd98a3d),
        "table" => rgb(0x45a869),
        "chart" => rgb(0x6c7cf5),
        "mermaid" => rgb(0x3f9fd1),
        "excalidraw" => rgb(0x7f6df2),
        "video" => rgb(0xe0644a),
        "audio" => rgb(0x2bb3a0),
        "secret" => rgb(0xc9a227),
        _ => rgb(0x8a90a0),
    }
}

pub fn level_color(level: Level) -> Color32 {
    match level {
        Level::Info => rgb(0x5b8def),
        Level::Success => rgb(0x3dab66),
        Level::Warning => rgb(0xd99a1e),
        Level::Error => rgb(0xe05563),
    }
}

pub fn risk_color(risk: Risk) -> Color32 {
    level_color(match risk {
        Risk::Low => Level::Success,
        Risk::Medium => Level::Warning,
        Risk::High => Level::Error,
    })
}

pub fn css_color(color: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b())
}

/// The window's palette as CSS custom properties, for shared pages.
pub fn css_variables(dark: bool) -> String {
    let n = |s| step(neutral(), dark, s);
    let mut colors = vec![
        ("app", n(Step::App)),
        ("card", n(Step::Subtle)),
        ("component", n(Step::Component)),
        ("border", n(Step::Border)),
        ("text", n(Step::Text)),
        ("strong", n(Step::Strong)),
        ("link", step(ACCENT, dark, Step::Text)),
        ("chart", kind_color("chart")),
    ];
    let levels = [
        ("info", "info-tint", Level::Info),
        ("success", "success-tint", Level::Success),
        ("warning", "warning-tint", Level::Warning),
        ("error", "error-tint", Level::Error),
    ];
    for (name, tint, level) in levels {
        let base = level_color(level);
        colors.extend([(name, step(base, dark, Step::Text)), (tint, step(base, dark, Step::Component))]);
    }
    colors.iter().map(|(name, color)| format!("--{name}: {};", css_color(*color))).collect::<Vec<_>>().join(" ")
}

/// A stable colour per agent, so the same agent always looks the same.
pub fn agent_color(name: &str) -> Color32 {
    // FNV-1a: tiny, and stable across runs and platforms.
    let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    from_oklch(0.68, 0.13, (hash % 360) as f32)
}

/// A small rounded label: text of `base`'s scale on its tint.
pub fn chip(ui: &mut egui::Ui, text: &str, base: Color32) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let (fill, color) = (step(base, dark, Step::Component), step(base, dark, Step::Text));
    let font = TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
    // Exactly as big as its text, so centred layouts can centre it.
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(22.0, 8.0), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().rect_filled(rect, rect.height() / 2.0, fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    response
}

// OKLab / OKLCH, after Björn Ottosson (https://bottosson.github.io/posts/oklab/).

fn to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

fn to_oklch(color: Color32) -> (f32, f32, f32) {
    let (r, g, b) = (to_linear(color.r()), to_linear(color.g()), to_linear(color.b()));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let lightness = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    (lightness, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// Colours outside sRGB lose chroma until they fit, keeping their lightness
/// and hue.
fn from_oklch(lightness: f32, chroma: f32, hue: f32) -> Color32 {
    let mut chroma = chroma;
    loop {
        let (a, b) = (chroma * hue.to_radians().cos(), chroma * hue.to_radians().sin());
        let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let rgb = [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ];
        let inside = rgb.iter().all(|c| (-0.001..=1.001).contains(c));
        if inside || chroma < 0.005 {
            return Color32::from_rgb(from_linear(rgb[0]), from_linear(rgb[1]), from_linear(rgb[2]));
        }
        chroma *= 0.9;
    }
}

/// WCAG relative luminance contrast.
#[cfg(test)]
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| 0.2126 * to_linear(c.r()) + 0.7152 * to_linear(c.g()) + 0.0722 * to_linear(c.b());
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklch_round_trips() {
        for color in [ACCENT, rgb(0xd99a1e), rgb(0x3dab66), Color32::WHITE, rgb(0x14151b)] {
            let (l, c, h) = to_oklch(color);
            let back = from_oklch(l, c, h);
            for (x, y) in [(color.r(), back.r()), (color.g(), back.g()), (color.b(), back.b())] {
                assert!(x.abs_diff(y) <= 1, "{color:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn chip_text_is_readable_on_its_tint_in_both_themes() {
        let levels = [Level::Info, Level::Success, Level::Warning, Level::Error];
        for base in levels.map(level_color).into_iter().chain([ACCENT])
            .chain(["gallery", "code", "mermaid", "excalidraw", "video", "audio", "secret"].map(kind_color))
        {
            for dark in [true, false] {
                let ratio = contrast(step(base, dark, Step::Text), step(base, dark, Step::Component));
                assert!(ratio >= 4.5, "{base:?} dark={dark}: {ratio}");
            }
        }
    }

    #[test]
    fn white_text_is_readable_on_the_accent() {
        assert!(contrast(ACCENT, Color32::WHITE) >= 4.5);
    }

    #[test]
    fn body_text_is_readable_on_the_card() {
        for dark in [true, false] {
            let n = |s| step(neutral(), dark, s);
            assert!(contrast(n(Step::Text), n(Step::Subtle)) >= 7.0);
            assert!(contrast(n(Step::Strong), n(Step::App)) >= 12.0);
        }
    }
}
