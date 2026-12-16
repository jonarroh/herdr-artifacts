//! The casing: the window looks like a portable cassette player. It has no
//! system title bar; its top edge carries the keys of a real one (previous,
//! next, minimize, maximize, close) and a small window where the reels turn.
//! The slide sits behind a screwed-on frame.
//!
//! Like a real player it has one colour, whatever the system's theme is.

use std::{collections::HashMap, sync::Arc};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontFamily, FontId, Id, Layout, Margin, Painter,
    PointerButton, Pos2, Rect, ResizeDirection, Response, Sense, Shape, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, Vec2, ViewportCommand, epaint::RectShape, pos2, text::LayoutJob, vec2,
};

use super::{
    Intent, icons,
    theme::{self, rgb},
};

/// Height of the top edge.
pub const STRIP: f32 = 56.0;
const RADIUS: u8 = 12;
/// How close to the window's border the mouse has to be to resize it.
const GRIP: f32 = 6.0;
const CORNER: f32 = 14.0;

/// Behind everything.
pub const BACK: Color32 = rgb(0x0d0c0b);
/// The panel with the list.
pub const SIDE: Color32 = rgb(0x171413);
/// What the slide is drawn on.
pub const SCREEN: Color32 = rgb(0x1a1716);
/// A hole in the screen, behind a picture.
pub const WELL: Color32 = rgb(0x110f0e);
pub const RAISED: Color32 = rgb(0x292524);
pub const EDGE: Color32 = rgb(0x383230);
pub const IVORY: Color32 = rgb(0xf3e7dc);
pub const DIM: Color32 = rgb(0x9c928c);
pub const ORANGE: Color32 = rgb(0xf45d20);
const PLASTIC: [Color32; 2] = [rgb(0x272221), rgb(0x1a1715)];
const KEY: [Color32; 2] = [rgb(0x2c2726), rgb(0x211d1c)];
const FRAME: [Color32; 2] = [rgb(0x282322), rgb(0x1e1a19)];
const HOLE: Color32 = rgb(0x0c0a0a);
const INK: Color32 = rgb(0x1a0f0b);
const TAPE: Color32 = rgb(0x4a342b);
const REEL: Color32 = rgb(0xb9aea7);

/// The narrow lettering printed on the case.
pub fn label(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(theme::LABEL.into()))
}

/// What the top edge shows.
pub struct Deck {
    pub maximized: bool,
    /// The slide on screen, counted from the oldest, and how many there are.
    pub index: usize,
    pub count: usize,
    /// A video or a sound is playing.
    pub playing: bool,
}

/// The colour of a key, which says what kind of thing it does.
#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Plain,
    /// The main thing to do, and the key that closes the window.
    Main,
    /// Destructive: red lettering on a dark key, so that a filled key is
    /// never the dangerous one.
    Danger,
}

impl Face {
    /// Top and bottom of the body, lettering and border.
    fn colors(self) -> ([Color32; 2], Color32, Color32) {
        match self {
            Face::Plain => (KEY, IVORY, EDGE),
            Face::Main => ([rgb(0xe25a20), rgb(0xd94e18)], INK, rgb(0xf47a3f)),
            Face::Danger => ([rgb(0x32191b), rgb(0x271315)], rgb(0xff9a9f), rgb(0x8a3238)),
        }
    }
}

// Surfaces

type Gradients = HashMap<[Color32; 2], TextureHandle>;

/// A rounded rectangle that goes from one colour at the top to another at
/// the bottom.
fn gradient(painter: &Painter, rect: Rect, radius: impl Into<CornerRadius>, colors: [Color32; 2]) {
    let memo = Id::unique("gradients");
    let known = painter.ctx().data(|d| d.get_temp::<Arc<Gradients>>(memo)).unwrap_or_default();
    let texture = known.get(&colors).cloned().unwrap_or_else(|| {
        let image = ColorImage::new([1, 2], colors.to_vec());
        let texture = painter.ctx().load_texture("gradient", image, TextureOptions::LINEAR);
        let mut all = (*known).clone();
        all.insert(colors, texture.clone());
        painter.ctx().data_mut(|d| d.insert_temp(memo, Arc::new(all)));
        texture
    });
    // From the middle of one pixel to the middle of the other.
    let uv = Rect::from_min_max(pos2(0.0, 0.25), pos2(1.0, 0.75));
    painter.add(RectShape::filled(rect, radius, Color32::WHITE).with_texture(texture.id(), uv));
}

/// The grain of the plastic.
fn grain(painter: &Painter, rect: Rect, radius: impl Into<CornerRadius>) {
    const SIDE: usize = 128;
    let memo = Id::unique("grain");
    let texture = painter.ctx().data(|d| d.get_temp::<TextureHandle>(memo)).unwrap_or_else(|| {
        let mut seed = 0x2545_f491_u32;
        let pixels = (0..SIDE * SIDE).map(|_| {
            // Xorshift: any noise will do.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            Color32::from_white_alpha((seed % 9) as u8)
        });
        let image = ColorImage::new([SIDE, SIDE], pixels.collect());
        let texture = painter.ctx().load_texture("grain", image, TextureOptions::LINEAR_REPEAT);
        painter.ctx().data_mut(|d| d.insert_temp(memo, texture.clone()));
        texture
    });
    let uv = Rect::from_min_size(Pos2::ZERO, rect.size() * painter.ctx().pixels_per_point() / SIDE as f32);
    painter.add(RectShape::filled(rect, radius, Color32::WHITE).with_texture(texture.id(), uv));
}

/// A soft light (or shadow) around a rectangle.
pub fn glow(painter: &Painter, rect: Rect, radius: u8, color: Color32, width: f32) {
    let shape = RectShape::filled(rect.expand(width / 4.0), radius, color).with_blur_width(width);
    painter.add(shape);
}

/// Something that stands out of the case: a key, a bar, a frame.
fn raised(painter: &Painter, rect: Rect, radius: u8, colors: [Color32; 2], edge: Color32) {
    glow(painter, rect.translate(vec2(0.0, 2.0)), radius, Color32::from_black_alpha(130), 8.0);
    gradient(painter, rect, radius, colors);
    painter.rect_stroke(rect, radius, Stroke::new(1.0, edge), StrokeKind::Inside);
}

/// Paint the case behind everything else.
pub fn case(ui: &Ui, maximized: bool) {
    let rect = ui.max_rect();
    let radius = if maximized { 0 } else { RADIUS };
    let painter = ui.painter();
    painter.rect_filled(rect, radius, BACK);
    let strip = Rect::from_min_size(rect.min, vec2(rect.width(), STRIP));
    let top = CornerRadius { nw: radius, ne: radius, sw: 0, se: 0 };
    gradient(painter, strip, top, PLASTIC);
    grain(painter, strip, top);
    painter.hline(strip.x_range(), strip.bottom() - 0.5, Stroke::new(1.0, EDGE));
    painter.rect_stroke(rect, radius, Stroke::new(1.0, EDGE), StrokeKind::Inside);
}

/// The panel behind the list, down to the window's corner.
pub fn side(ui: &Ui, rect: Rect, maximized: bool, reaches_bottom: bool) {
    let sw = if maximized || !reaches_bottom { 0 } else { RADIUS };
    // Right under the top edge: panels leave a gap between them.
    let bottom = if reaches_bottom { rect.bottom() - 1.0 } else { rect.bottom() };
    let rect = Rect::from_min_max(pos2(rect.left() + 1.0, STRIP), pos2(rect.right(), bottom));
    ui.painter().rect_filled(rect, CornerRadius { nw: 0, ne: 0, sw, se: 0 }, SIDE);
}

/// How much of the frame there is around the screen.
const BEZEL: Margin = Margin { left: 27, right: 27, top: 22, bottom: 19 };

/// The frame around the screen. Returns the screen.
pub fn bezel(painter: &Painter, rect: Rect) -> Rect {
    glow(painter, rect.translate(vec2(0.0, 4.0)), 20, Color32::from_black_alpha(160), 18.0);
    gradient(painter, rect, 18, FRAME);
    grain(painter, rect, 18);
    painter.rect_stroke(rect, 18, Stroke::new(1.0, EDGE), StrokeKind::Inside);
    painter.rect_stroke(rect.shrink(7.0), 13, Stroke::new(1.0, EDGE), StrokeKind::Inside);
    painter.rect_stroke(rect.shrink(6.0), 14, Stroke::new(1.0, rgb(0x141110)), StrokeKind::Inside);

    let screen = rect - BEZEL;
    painter.rect_filled(screen, 18, SCREEN);
    // The frame throws its shadow on the screen, and catches light below it.
    let inside = painter.with_clip_rect(screen.intersect(painter.clip_rect()));
    let shade = RectShape::stroke(screen, 18, Stroke::new(3.0, Color32::from_black_alpha(150)), StrokeKind::Outside);
    inside.add(shade.with_blur_width(12.0));
    painter.rect_stroke(screen, 18, Stroke::new(1.0, rgb(0x120f0e)), StrokeKind::Outside);
    let light = painter.with_clip_rect(Rect::from_min_max(pos2(screen.left(), screen.center().y), screen.max + vec2(2.0, 2.0)));
    light.rect_stroke(screen, 18, Stroke::new(1.0, EDGE), StrokeKind::Outside);

    for (corner, turn) in [
        (rect.left_top() + vec2(19.0, 21.0), 0.1),
        (rect.right_top() + vec2(-19.0, 21.0), 0.5),
        (rect.left_bottom() + vec2(19.0, -20.0), -0.3),
        (rect.right_bottom() + vec2(-19.0, -20.0), 0.0),
    ] {
        screw(painter, corner, turn);
    }
    screen
}

fn screw(painter: &Painter, at: Pos2, turn: f32) {
    painter.circle_filled(at, 9.0, HOLE);
    painter.circle_filled(at, 7.6, rgb(0x2b2625));
    painter.circle_stroke(at, 7.2, Stroke::new(0.8, EDGE));
    for angle in [turn, turn + std::f32::consts::FRAC_PI_2] {
        let arm = Vec2::angled(angle) * 3.6;
        painter.line_segment([at - arm, at + arm], Stroke::new(2.0, HOLE));
    }
}

/// The bar where decisions are made.
pub fn dock() -> egui::Frame {
    egui::Frame::new()
        .fill(rgb(0x1e1a19))
        .stroke(Stroke::new(1.0, EDGE))
        .corner_radius(20)
        .shadow(egui::Shadow { offset: [0, 3], blur: 14, spread: 0, color: Color32::from_black_alpha(160) })
        .inner_margin(Margin { left: 16, right: 14, top: 11, bottom: 12 })
}

// The top edge

/// The top edge: moves the window, and holds its keys.
pub fn strip(ui: &mut Ui, deck: &Deck, intents: &mut Vec<Intent>) {
    let frame = egui::Frame::new().inner_margin(Margin { left: 13, right: 12, top: 0, bottom: 0 });
    egui::Panel::top("strip").exact_size(STRIP).show_separator_line(false).frame(frame).show(ui, |ui| {
        let grab = ui.max_rect().shrink2(vec2(0.0, GRIP));
        let grab = ui.interact(grab, ui.scope_id().with("grab"), Sense::click_and_drag());
        if grab.drag_started_by(PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if grab.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!deck.maximized));
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_enabled_ui(deck.count > 1, |ui| {
                if glyph_key(ui, 42.0, Face::Plain, "Proyección anterior (K)", |p, c, ink| arrows(p, c, ink, -1.0)) {
                    intents.push(Intent::Move(-1));
                }
                if glyph_key(ui, 42.0, Face::Plain, "Proyección siguiente (J)", |p, c, ink| arrows(p, c, ink, 1.0)) {
                    intents.push(Intent::Move(1));
                }
            });
            // The window's own keys always fit; the rest, if there is room.
            const KEYS: f32 = 150.0;
            if ui.available_width() > KEYS + 190.0 {
                ui.add_space(7.0);
                reels(ui, deck);
                counter(ui, deck);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if glyph_key(ui, 39.0, Face::Main, "Cerrar (Esc)", cross) {
                    intents.push(Intent::Close);
                }
                let hint = if deck.maximized { "Restaurar" } else { "Maximizar" };
                if glyph_key(ui, 39.0, Face::Plain, hint, |p, c, ink| square(p, c, ink, deck.maximized)) {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!deck.maximized));
                }
                if glyph_key(ui, 39.0, Face::Plain, "Minimizar", dash) {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                grille(ui);
            });
        });
    });
}

/// Without a system frame, the window's own border has to resize it.
pub fn resize_edges(ui: &Ui, maximized: bool) {
    let Some(at) = ui.ctx().pointer_hover_pos().filter(|_| !maximized) else { return };
    if let Some((direction, cursor)) = edge_at(ui.max_rect(), at) {
        ui.ctx().set_cursor_icon(cursor);
        if ui.input(|i| i.pointer.primary_pressed()) {
            ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}

fn edge_at(rect: Rect, at: Pos2) -> Option<(ResizeDirection, CursorIcon)> {
    use ResizeDirection as D;
    if !rect.contains(at) {
        return None;
    }
    let sides = [at.y - rect.top(), rect.bottom() - at.y, at.x - rect.left(), rect.right() - at.x];
    if sides.iter().all(|&d| d > GRIP) {
        return None;
    }
    // Near a corner the grip is longer, so it is easy to hit.
    let [north, south, west, east] = sides.map(|d| d <= CORNER);
    let [n, s, w, _] = sides.map(|d| d <= GRIP);
    Some(match (north, south, west, east) {
        (true, _, true, _) => (D::NorthWest, CursorIcon::ResizeNwSe),
        (_, true, _, true) => (D::SouthEast, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (D::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (D::SouthWest, CursorIcon::ResizeNeSw),
        _ if n => (D::North, CursorIcon::ResizeVertical),
        _ if s => (D::South, CursorIcon::ResizeVertical),
        _ if w => (D::West, CursorIcon::ResizeHorizontal),
        _ => (D::East, CursorIcon::ResizeHorizontal),
    })
}

// Keys and buttons

/// How wide a key with this word on it is.
pub fn key_width(ui: &Ui, text: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(text.to_string(), label(15.0), IVORY);
    (galley.size().x + 36.0).max(96.0)
}

/// A key with a word on it.
pub fn key(ui: &mut Ui, text: &str, face: Face) -> Response {
    let ink = face.colors().1;
    let galley = ui.painter().layout_no_wrap(text.to_string(), label(15.0), ink);
    let (response, center) = press(ui, vec2(key_width(ui, text), 38.0), 11, face, text);
    ui.painter().galley(center - galley.size() / 2.0, galley, ink);
    response
}

/// A small key with a drawn symbol. Returns whether it was clicked.
fn glyph_key(ui: &mut Ui, width: f32, face: Face, hint: &str, glyph: impl FnOnce(&Painter, Pos2, Color32)) -> bool {
    let (response, center) = press(ui, vec2(width, 34.0), 8, face, hint);
    let ink = face.colors().1;
    glyph(ui.painter(), center, if ui.is_enabled() { ink } else { DIM });
    response.on_hover_text(hint).clicked()
}

/// Draw a key's body. Returns where its symbol goes: it moves with the key.
fn press(ui: &mut Ui, size: Vec2, radius: u8, face: Face, label: &str) -> (Response, Pos2) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let down = response.is_pointer_button_down_on();
    let rect = rect.translate(vec2(0.0, if down { 1.0 } else { 0.0 }));
    let (mut body, _, edge) = face.colors();
    if response.hovered() {
        body = body.map(|c| c.lerp_to_gamma(Color32::WHITE, 0.09));
    }
    if down {
        body.reverse();
    }
    let painter = ui.painter();
    if face == Face::Main {
        glow(painter, rect, radius, ORANGE.gamma_multiply(0.22), 14.0);
    }
    raised(painter, rect, radius, body, edge);
    focus_ring(painter, rect, radius, &response);
    (response, rect.center())
}

fn focus_ring(painter: &Painter, rect: Rect, radius: u8, response: &Response) {
    if response.has_focus() {
        painter.rect_stroke(rect.expand(3.0), radius.saturating_add(3), Stroke::new(1.5, ORANGE), StrokeKind::Outside);
    }
}

pub const PILL_HEIGHT: f32 = 34.0;

/// How wide a [`pill`] is; without its word when there is no room for it.
pub fn pill_width(ui: &Ui, text: Option<&str>) -> f32 {
    match text {
        Some(text) => ui.painter().layout_no_wrap(text.to_string(), label(14.5), IVORY).size().x + 60.0,
        None => 42.0,
    }
}

/// A rounded button on the screen: an icon and, if there is room, a word.
pub fn pill(ui: &mut Ui, icon: &'static str, text: &str, short: bool) -> Response {
    let width = pill_width(ui, (!short).then_some(text));
    let (rect, response) = ui.allocate_exact_size(vec2(width, PILL_HEIGHT), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let fill = if response.hovered() { RAISED.lerp_to_gamma(Color32::WHITE, 0.09) } else { RAISED };
    let painter = ui.painter();
    let radius = (PILL_HEIGHT / 2.0) as u8;
    glow(painter, rect.translate(vec2(0.0, 1.0)), radius, Color32::from_black_alpha(90), 6.0);
    painter.rect_filled(rect, radius, fill);
    let ink = if enabled { IVORY } else { DIM };
    if short {
        icons::paint(painter, icon, rect.center(), 18.0, ink);
    } else {
        icons::paint(painter, icon, rect.left_center() + vec2(25.0, 0.0), 18.0, ink);
        let galley = painter.layout_no_wrap(text.to_string(), label(14.5), ink);
        painter.galley(rect.left_center() + vec2(42.0, -galley.size().y / 2.0), galley, ink);
    }
    focus_ring(painter, rect, radius, &response);
    response
}

/// A bare icon that lights up under the mouse.
pub fn icon_button(ui: &mut Ui, rect: Rect, id: Id, icon: &'static str, hint: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, hint));
    if response.hovered() {
        ui.painter().rect_filled(rect, 7, Color32::from_white_alpha(14));
    }
    let ink = match (enabled, response.hovered()) {
        (false, _) => EDGE,
        (_, true) => IVORY,
        _ => DIM,
    };
    icons::paint(ui.painter(), icon, rect.center(), 16.0, ink);
    focus_ring(ui.painter(), rect, 7, &response);
    response.on_hover_text(hint)
}

pub const PAGER_WIDTH: f32 = 126.0;

/// `‹ 2 / 5 ›`. Returns which way the user wants to go.
pub fn pager(ui: &mut Ui, index: usize, count: usize) -> Option<isize> {
    let (rect, _) = ui.allocate_exact_size(vec2(PAGER_WIDTH, PILL_HEIGHT), Sense::hover());
    let radius = (PILL_HEIGHT / 2.0) as u8;
    ui.painter().rect_filled(rect, radius, WELL);
    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, EDGE), StrokeKind::Inside);
    let mut way = None;
    for (center, icon, hint, delta, on) in [
        (rect.left_center() + vec2(17.0, 0.0), "left", "Imagen anterior (←)", -1, index > 0),
        (rect.right_center() - vec2(17.0, 0.0), "right", "Imagen siguiente (→)", 1, index + 1 < count),
    ] {
        let button = Rect::from_center_size(center, vec2(PILL_HEIGHT, PILL_HEIGHT));
        let response = ui.interact(button, ui.scope_id().with(icon), if on { Sense::click() } else { Sense::hover() });
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, hint));
        let fill = if on && response.hovered() { RAISED.lerp_to_gamma(Color32::WHITE, 0.09) } else { RAISED };
        ui.painter().circle_filled(center, PILL_HEIGHT / 2.0 - 1.0, fill);
        icons::paint(ui.painter(), icon, center, 15.0, if on { IVORY } else { DIM.gamma_multiply(0.55) });
        if on && response.on_hover_text(hint).clicked() {
            way = Some(delta);
        }
    }
    let text = format!("{} / {count}", index + 1);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, label(14.0), DIM);
    way
}

/// One line of text, cut with an ellipsis where it does not fit.
pub fn one_line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

fn dash(painter: &Painter, at: Pos2, ink: Color32) {
    painter.hline(at.x - 6.5..=at.x + 6.5, at.y, Stroke::new(1.6, ink));
}

fn square(painter: &Painter, at: Pos2, ink: Color32, maximized: bool) {
    let stroke = Stroke::new(1.6, ink);
    if maximized {
        let front = Rect::from_center_size(at + vec2(-1.5, 1.5), vec2(9.0, 9.0));
        painter.rect_stroke(front, 1, stroke, StrokeKind::Middle);
        let (left, top, right) = (front.left() + 3.0, front.top() - 3.0, front.right() + 3.0);
        painter.line(vec![pos2(left, top), pos2(right, top), pos2(right, front.bottom() - 3.0)], stroke);
    } else {
        painter.rect_stroke(Rect::from_center_size(at, vec2(12.0, 12.0)), 1, stroke, StrokeKind::Middle);
    }
}

fn cross(painter: &Painter, at: Pos2, ink: Color32) {
    let stroke = Stroke::new(2.0, ink);
    painter.line_segment([at - vec2(5.5, 5.5), at + vec2(5.5, 5.5)], stroke);
    painter.line_segment([at + vec2(-5.5, 5.5), at + vec2(5.5, -5.5)], stroke);
}

/// Two triangles: rewind (`way` -1) or fast forward (1).
fn arrows(painter: &Painter, at: Pos2, ink: Color32, way: f32) {
    for start in [-9.5, 0.0] {
        let x = |d: f32| at.x + way * (start + d);
        let mut points = vec![pos2(x(0.0), at.y - 6.5), pos2(x(9.5), at.y), pos2(x(0.0), at.y + 6.5)];
        if way < 0.0 {
            points.reverse();
        }
        painter.add(Shape::convex_polygon(points, ink, Stroke::NONE));
    }
}

/// How much tape each reel holds, as a radius, with `part` of it played.
fn packs(part: f32) -> [f32; 2] {
    const EMPTY: f32 = 10.0;
    const FULL: f32 = 14.5;
    // The area of the tape is what stays the same, not the sum of the radii.
    let radius = |share: f32| (EMPTY * EMPTY + (FULL * FULL - EMPTY * EMPTY) * share.clamp(0.0, 1.0)).sqrt();
    [radius(1.0 - part), radius(part)]
}

/// The cassette's window. The tape runs from the first slide to the last, and
/// the reels turn when the slide changes or something plays.
fn reels(ui: &mut Ui, deck: &Deck) {
    let (rect, response) = ui.allocate_exact_size(vec2(106.0, 35.0), Sense::hover());
    let at = ui.ctx().animate_value_with_time(ui.scope_id().with("reels"), deck.index as f32, 0.45);
    let part = if deck.count > 1 { at / (deck.count - 1) as f32 } else { 0.0 };
    // The player keeps repainting the window while something plays.
    let playing = if deck.playing { ui.input(|i| i.time * 2.6) as f32 } else { 0.0 };
    let angle = -(at * 2.1 + playing);
    let painter = ui.painter();
    glow(painter, rect, 17, ORANGE.gamma_multiply(0.28), 10.0);
    painter.rect_filled(rect, 17, HOLE);
    for (x, pack) in [rect.left() + 20.5, rect.right() - 20.5].into_iter().zip(packs(part)) {
        let center = pos2(x, rect.center().y);
        painter.circle_filled(center, pack, TAPE);
        painter.circle_filled(center, 9.0, REEL);
        painter.circle_filled(center, 2.2, HOLE);
        for hole in 0..5 {
            let turn = Vec2::angled(angle + hole as f32 * std::f32::consts::TAU / 5.0);
            painter.circle_filled(center + turn * 5.6, 1.7, HOLE);
        }
    }
    for i in -1..=1 {
        let color = if i == 0 { ORANGE } else { DIM };
        let y = rect.center().y;
        painter.vline(rect.center().x + i as f32 * 8.5, y - 5.0..=y + 5.0, Stroke::new(1.2, color));
    }
    painter.rect_stroke(rect, 17, Stroke::new(1.6, ORANGE), StrokeKind::Inside);
    if deck.count > 1 {
        response.on_hover_text(format!("Proyección {} de {}", deck.index + 1, deck.count));
    }
}

/// The tape counter: three little wheels with the slide's number.
fn counter(ui: &mut Ui, deck: &Deck) {
    let number = if deck.count == 0 { 0 } else { deck.index + 1 };
    let text = format!("{:03}", number % 1000);
    let (rect, _) = ui.allocate_exact_size(vec2(60.0, 28.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 5, HOLE);
    painter.rect_stroke(rect, 5, Stroke::new(1.0, EDGE), StrokeKind::Outside);
    for (i, digit) in text.chars().enumerate() {
        let wheel = Rect::from_min_size(rect.min + vec2(2.5 + i as f32 * 18.5, 2.5), vec2(17.5, 23.0));
        gradient(painter, wheel, 3, [rgb(0x171413), rgb(0x262120)]);
        painter.text(wheel.center(), Align2::CENTER_CENTER, digit, FontId::monospace(15.0), IVORY);
    }
}

/// The name and the speaker, where there is room for them.
fn grille(ui: &mut Ui) {
    const STEP: f32 = 5.6;
    const ROWS: i32 = 5;
    let mut space = ui.available_rect_before_wrap();
    space.min.x += 9.0;
    space.max.x -= 26.0;
    let painter = ui.painter();
    if space.width() > 110.0 {
        let name = painter.layout_no_wrap("PROYECTOR".into(), label(15.5), IVORY);
        let width = name.size().x;
        painter.galley(pos2(space.left(), space.center().y - name.size().y / 2.0), name, IVORY);
        space.min.x += width + 24.0;
    }
    let columns = (space.width() / STEP) as i32;
    if columns < 6 {
        return;
    }
    for column in 0..columns {
        for row in 0..ROWS {
            let x = space.right() - (column as f32 + 0.5) * STEP;
            let y = space.center().y + (row as f32 - (ROWS - 1) as f32 / 2.0) * STEP;
            painter.circle_filled(pos2(x, y + 0.7), 1.7, EDGE.gamma_multiply(0.7));
            painter.circle_filled(pos2(x, y), 1.7, HOLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_border_resizes_and_the_inside_does_not() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 400.0));
        let direction = |x, y| edge_at(rect, pos2(x, y)).map(|(d, _)| d);
        assert_eq!(direction(250.0, 200.0), None);
        // The keys are near the corner, but not on the border.
        assert_eq!(direction(485.0, 12.0), None);
        assert_eq!(direction(250.0, 2.0), Some(ResizeDirection::North));
        assert_eq!(direction(250.0, 398.0), Some(ResizeDirection::South));
        assert_eq!(direction(2.0, 200.0), Some(ResizeDirection::West));
        assert_eq!(direction(498.0, 200.0), Some(ResizeDirection::East));
        assert_eq!(direction(10.0, 2.0), Some(ResizeDirection::NorthWest));
        assert_eq!(direction(498.0, 390.0), Some(ResizeDirection::SouthEast));
        assert_eq!(direction(600.0, 2.0), None);
    }

    #[test]
    fn the_tape_moves_from_one_reel_to_the_other() {
        let ([a, b], [c, d]) = (packs(0.0), packs(1.0));
        assert!(a > b && c < d && a == d && b == c);
        let [left, right] = packs(0.5);
        assert!((left - right).abs() < 0.01);
    }

    #[test]
    fn everything_printed_on_the_case_is_readable() {
        for face in [Face::Plain, Face::Main, Face::Danger] {
            let (body, ink, _) = face.colors();
            for fill in body {
                assert!(theme::contrast(fill, ink) >= 4.5, "{fill:?}");
            }
        }
        for surface in [BACK, SIDE, SCREEN, WELL, RAISED] {
            assert!(theme::contrast(surface, IVORY) >= 7.0);
            assert!(theme::contrast(surface, DIM) >= 4.5, "{surface:?}");
        }
    }
}
