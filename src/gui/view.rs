//! Drawing artifact content with native-window widgets.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
};

use eframe::egui::{
    self, Align2, Color32, ColorImage, FontId, Key, Modifiers, Rect, RichText, ScrollArea, Sense, Stroke,
    TextFormat, TextStyle, TextureHandle, TextureOptions, Ui, pos2, text::LayoutJob, vec2,
};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::{
    Intent,
    media::{self, Kind, Player},
    shell, theme,
};
use crate::{
    config::Config,
    diagram::{self, excalidraw, mermaid},
    highlight,
    protocol::{Artifact, ChartPoint, ChartStyle, Content, GalleryImage, Level, artifact::is_store_file_name},
    renderer::{image::decode, qr::Matrix, table::fit_columns},
    secrets,
};

/// Larger images are shrunk before upload; GPUs cap the texture size.
const MAX_TEXTURE_SIDE: u32 = 2048;
/// Light border around a QR code, in modules, so cameras can read it.
const QR_QUIET: usize = 4;

/// A message this short is shown large and centred, like a headline.
const HEADLINE_CHARS: usize = 60;

fn is_headline(body: &str) -> bool {
    let body = body.trim();
    !body.contains('\n') && body.chars().count() <= HEADLINE_CHARS
}

type Texture = Result<TextureHandle, String>;

/// The one image on screen. Replaced when another one is shown.
#[derive(Default)]
pub struct ImageSlot {
    entry: Option<(String, Texture)>,
}

impl ImageSlot {
    fn get(&mut self, ctx: &egui::Context, cfg: &Config, source: &str) -> &Texture {
        if self.entry.as_ref().is_none_or(|(s, _)| s != source) {
            self.entry = Some((source.to_string(), load_texture(ctx, cfg, source)));
        }
        &self.entry.as_ref().expect("just filled").1
    }
}

fn load_texture(ctx: &egui::Context, cfg: &Config, source: &str) -> Texture {
    // The source is re-validated here: nothing outside `files/` is ever opened.
    if !is_store_file_name(source) {
        return Err("invalid image source".into());
    }
    let mut image = decode(&cfg.files_dir().join(source), cfg.limits.max_file_bytes, cfg.limits.max_image_dimension)
        .map_err(|e| e.to_string())?;
    if image.width() > MAX_TEXTURE_SIDE || image.height() > MAX_TEXTURE_SIDE {
        image = image.thumbnail(MAX_TEXTURE_SIDE, MAX_TEXTURE_SIDE);
    }
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(ctx.load_texture(source, ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), TextureOptions::LINEAR))
}

/// Bounded memo tables keep these from growing without limit.
const MAX_MEMO: usize = 32;

fn key(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

/// A rasterized diagram: the texture and its size in points at zoom 1.
type Diagram = Result<(TextureHandle, egui::Vec2), String>;

/// The secret being typed. The value is wiped when it is saved, declined, or
/// when another slide is shown.
pub struct SecretForm {
    artifact: (String, u32),
    pub name: String,
    pub value: String,
    reveal: bool,
    /// A secret by this name is already in the Credential Manager.
    exists: bool,
    focused: bool,
}

impl Drop for SecretForm {
    fn drop(&mut self) {
        secrets::wipe(&mut self.value);
    }
}

/// Pan and zoom of one picture.
#[derive(Clone, Copy)]
struct SceneState {
    key: u64,
    /// What part of the scene is on screen; only kept once the user moved it.
    view: Option<Rect>,
    /// Where the picture sits in scene coordinates, learned when it is drawn.
    picture: Option<Rect>,
}

/// Everything the content views keep between frames.
#[derive(Default)]
pub struct Cache {
    images: ImageSlot,
    /// Highlighted code, by text, language and theme.
    code: HashMap<u64, Option<Vec<highlight::Line>>>,
    diagrams: HashMap<u64, Diagram>,
    /// Pan and zoom of the picture on screen, once the user has moved it;
    /// until then it is fitted to the space every frame.
    scene: Option<SceneState>,
    /// Which picture of each gallery was on screen, by artifact id.
    gallery: HashMap<String, usize>,
    /// The player for the video or audio on screen.
    media: Option<(String, Result<Player, String>)>,
    pub secret: Option<SecretForm>,
}

impl Cache {
    /// Whether a video or a sound is playing right now.
    pub fn is_playing(&self) -> bool {
        matches!(&self.media, Some((_, Ok(player))) if player.playing)
    }

    /// Which of a gallery's `count` pictures is on screen. It may have
    /// shrunk since it was last shown.
    pub fn picture_index(&self, id: &str, count: usize) -> usize {
        gallery_step(self.gallery.get(id).copied().unwrap_or(0), count, 0)
    }

    pub fn turn(&mut self, id: &str, count: usize, delta: isize) {
        let index = gallery_step(self.picture_index(id, count), count, delta);
        self.gallery.insert(id.to_string(), index);
    }

    /// Forget what belongs to another slide: stop playback, wipe a half-typed
    /// secret. Called with whatever is on screen now.
    pub fn retain(&mut self, artifact: Option<&Artifact>) {
        let source = artifact.and_then(|a| a.content.get("source")).and_then(|s| s.as_str());
        if self.media.as_ref().is_some_and(|(s, _)| Some(s.as_str()) != source) {
            self.media = None;
        }
        let shown = artifact.map(|a| (a.id.clone(), a.revision));
        if self.secret.as_ref().is_some_and(|f| Some(&f.artifact) != shown.as_ref()) {
            self.secret = None;
        }
    }

    fn highlighted(&mut self, text: &str, language: Option<&str>, dark: bool) -> Option<&Vec<highlight::Line>> {
        let k = key((text, language, dark));
        if !self.code.contains_key(&k) {
            if self.code.len() >= MAX_MEMO {
                self.code.clear();
            }
            self.code.insert(k, highlight::highlight(text, language, dark));
        }
        self.code.get(&k).and_then(Option::as_ref)
    }

    fn diagram(
        &mut self,
        ctx: &egui::Context,
        k: u64,
        background: Option<[u8; 4]>,
        svg: impl FnOnce() -> Result<String, String>,
    ) -> &Diagram {
        if !self.diagrams.contains_key(&k) {
            if self.diagrams.len() >= MAX_MEMO {
                self.diagrams.clear();
            }
            // Drawn at twice the screen's density, so zooming in stays sharp.
            let scale = ctx.pixels_per_point() * 2.0;
            let made = svg().and_then(|svg| {
                let (w, h) = diagram::svg_size(&svg)?;
                let image = diagram::rasterize(&svg, scale, diagram::MAX_SIDE, background)?;
                let size = [image.width() as usize, image.height() as usize];
                let texture = ctx.load_texture(
                    format!("diagram-{k}"),
                    ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    TextureOptions::LINEAR,
                );
                Ok((texture, vec2(w, h)))
            });
            self.diagrams.insert(k, made);
        }
        &self.diagrams[&k]
    }
}

/// Draw the artifact's content into the remaining space of `ui`.
pub(super) fn content(ui: &mut Ui, artifact: &Artifact, content: &Content, cache: &mut Cache, cfg: &Config, intents: &mut Vec<Intent>) {
    match content {
        Content::Image { source } => picture(ui, cache, cfg, source),
        Content::Gallery { images } => gallery(ui, &artifact.id, images, cache, cfg),
        Content::Qr { data } => qr(ui, data),
        Content::Message { body, level } => message(ui, body, *level),
        Content::Markdown { text } => {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| markdown(ui, text, cache));
        }
        Content::Code { language, text } => code(ui, language.as_deref(), text, cache),
        Content::Mermaid { text } => {
            let dark = ui.visuals().dark_mode;
            let k = key(("mermaid", text, dark));
            diagram_view(ui, cache, k, Some(mermaid::background(dark)), || mermaid::to_svg(text, dark), text);
        }
        Content::Excalidraw { scene } => {
            let k = key(("excalidraw", scene.to_string()));
            let svg = || excalidraw::parse(scene).and_then(|s| excalidraw::to_svg(&s));
            diagram_view(ui, cache, k, None, svg, "");
        }
        Content::Video { source } => player_view(ui, cache, cfg, source, Kind::Video),
        Content::Audio { source } => player_view(ui, cache, cfg, source, Kind::Audio),
        Content::Secret { name, prompt } => secret_view(ui, artifact, name, prompt.as_deref(), cache, intents),
        Content::Table { columns, rows } => table(ui, columns, rows),
        Content::Chart { style, points, unit } => {
            let unit = unit.as_deref().unwrap_or_default();
            match style {
                ChartStyle::Bar => bars(ui, points, unit),
                ChartStyle::Line => line(ui, points, unit),
            }
        }
    }
}

/// One image from the store, with zoom.
fn picture(ui: &mut Ui, cache: &mut Cache, cfg: &Config, source: &str) {
    match cache.images.get(ui.ctx(), cfg, source) {
        Ok(texture) => {
            let texture = texture.clone();
            // One image pixel per physical pixel at 1:1.
            let natural = texture.size_vec2() / ui.ctx().pixels_per_point();
            // Fitted to the window, small images growing at most 4x.
            zoomable(ui, &mut cache.scene, key(("image", source)), &texture, natural, Some(4.0));
        }
        Err(e) => error(ui, &format!("No se puede mostrar la imagen: {e}")),
    }
}

/// The picture a gallery moves to. The ends stop instead of wrapping, so the
/// user can tell when they have seen them all.
fn gallery_step(index: usize, count: usize, delta: isize) -> usize {
    index.min(count.saturating_sub(1)).saturating_add_signed(delta).min(count.saturating_sub(1))
}

/// Several pictures, one at a time; the arrow keys go both ways, like the
/// buttons under the screen.
fn gallery(ui: &mut Ui, id: &str, images: &[GalleryImage], cache: &mut Cache, cfg: &Config) {
    let count = images.len();
    let mut index = cache.picture_index(id, count);
    if ui.is_enabled() && !ui.ctx().egui_wants_keyboard_input() {
        let last = count.saturating_sub(1);
        let target = ui.input_mut(|i| {
            let mut pressed = |key| i.consume_key(Modifiers::NONE, key);
            let (left, right) = (pressed(Key::ArrowLeft), pressed(Key::ArrowRight));
            let (home, end) = (pressed(Key::Home), pressed(Key::End));
            match (left, right, home, end) {
                (true, ..) => Some(gallery_step(index, count, -1)),
                (_, true, ..) => Some(gallery_step(index, count, 1)),
                (_, _, true, _) => Some(0),
                (_, _, _, true) => Some(last),
                _ => None,
            }
        });
        if let Some(target) = target {
            index = target;
            // egui also moves the keyboard focus with the arrows; left alone
            // it would wander to some button that Enter then presses.
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
    }
    if let Some(caption) = images.get(index).and_then(|i| i.caption.as_deref()) {
        ui.vertical_centered(|ui| {
            let text = RichText::new(caption).font(shell::label(14.5)).color(shell::IVORY);
            ui.add(egui::Label::new(text).truncate()).on_hover_text(caption);
        });
    }
    cache.gallery.insert(id.to_string(), index);
    if let Some(image) = images.get(index) {
        picture(ui, cache, cfg, &image.source);
    }
}

fn message(ui: &mut Ui, body: &str, level: Level) {
    let label = match level {
        Level::Info => "Información",
        Level::Success => "✔ Listo",
        Level::Warning => "⚠ Atención",
        Level::Error => "✖ Error",
    };
    let color = theme::level_color(level);
    let strong = ui.visuals().widgets.active.fg_stroke.color;
    if is_headline(body) {
        // A short message is the whole point: large and centred.
        let body = body.trim();
        let fitted = (ui.available_width() * 1.9 / body.chars().count().max(1) as f32).clamp(18.0, 34.0);
        let block = 34.0 + fitted * 1.4;
        ui.add_space(((ui.available_height() - block) / 2.0).max(0.0));
        ui.vertical_centered(|ui| {
            theme::chip(ui, label, color);
            ui.add_space(6.0);
            ui.label(RichText::new(body).size(fitted).strong().color(strong));
        });
        return;
    }
    theme::chip(ui, label, color);
    ui.add_space(10.0);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.label(RichText::new(body).size(16.0).line_height(Some(24.0)));
    });
}

pub fn error(ui: &mut Ui, message: &str) {
    ui.colored_label(ui.visuals().error_fg_color, message);
}

fn qr(ui: &mut Ui, data: &str) {
    let matrix = match Matrix::encode_with_quiet(data, QR_QUIET) {
        Ok(m) => m,
        Err(e) => return error(ui, &format!("No se puede dibujar el QR: {e}")),
    };
    let caption_height = 40.0;
    let area = ui.available_size();
    let modules = matrix.side as f32;
    // Whole physical pixels per module keep the edges sharp.
    let ppp = ui.ctx().pixels_per_point();
    let module = ((area.x.min(area.y - caption_height) * ppp / modules).floor().max(1.0)) / ppp;
    let side = module * modules;
    ui.add_space(((area.y - side - caption_height) / 2.0).max(0.0));
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
        // Always dark on light, whatever the theme.
        ui.painter().rect_filled(rect, 11.0, Color32::WHITE);
        for y in 0..matrix.side {
            for x in 0..matrix.side {
                if matrix.dark(x, y) {
                    let min = rect.min + vec2(x as f32 * module, y as f32 * module);
                    ui.painter().rect_filled(Rect::from_min_size(min, vec2(module, module)), 0.0, Color32::BLACK);
                }
            }
        }
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new(data).monospace().weak()).truncate());
    });
}

/// One line of highlighted code as a layout job.
fn code_line(ui: &Ui, spans: Option<&highlight::Line>, plain: &str, gutter: Option<String>) -> LayoutJob {
    let font = TextStyle::Monospace.resolve(ui.style());
    let mut job = LayoutJob::default();
    if let Some(gutter) = gutter {
        job.append(&gutter, 0.0, TextFormat::simple(font.clone(), ui.visuals().weak_text_color()));
    }
    match spans {
        Some(spans) => {
            for span in spans {
                let [r, g, b] = span.color;
                let format = TextFormat { italics: span.italic, ..TextFormat::simple(font.clone(), Color32::from_rgb(r, g, b)) };
                job.append(&span.text, 0.0, format);
            }
        }
        None => job.append(plain, 0.0, TextFormat::simple(font, ui.visuals().text_color())),
    }
    job
}

fn code(ui: &mut Ui, language: Option<&str>, text: &str, cache: &mut Cache) {
    let dark = ui.visuals().dark_mode;
    let lines: Vec<&str> = text.lines().collect();
    let highlighted = cache.highlighted(text, language, dark);
    let label = match (language, highlighted.is_some()) {
        (Some(language), true) => Some(language.to_string()),
        (Some(language), false) => Some(format!("{language} · texto sin formato")),
        (None, true) => highlight::syntax_for(None, text).map(|s| s.name.to_lowercase()),
        (None, false) => None,
    };
    if let Some(label) = label {
        ui.weak(label);
    }
    let digits = lines.len().to_string().len();
    let height = ui.text_style_height(&TextStyle::Monospace);
    // Only the visible lines are laid out, so huge files stay responsive.
    ScrollArea::both().auto_shrink(false).show_rows(ui, height, lines.len(), |ui, range| {
        for i in range {
            let spans = highlighted.and_then(|h| h.get(i));
            let job = code_line(ui, spans, lines[i], Some(format!("{:>digits$}  ", i + 1)));
            ui.add(egui::Label::new(job).extend());
        }
    });
}

/// A diagram that can be zoomed (wheel) and moved (drag); double-click or
/// "Fit" brings the whole drawing back.
fn diagram_view(
    ui: &mut Ui,
    cache: &mut Cache,
    k: u64,
    background: Option<[u8; 4]>,
    svg: impl FnOnce() -> Result<String, String>,
    source: &str,
) {
    let ctx = ui.ctx().clone();
    let (texture, natural) = match cache.diagram(&ctx, k, background, svg) {
        Ok((texture, natural)) => (texture.clone(), *natural),
        Err(e) => {
            error(ui, &format!("No se puede dibujar el diagrama: {e}"));
            if !source.is_empty() {
                ui.add_space(8.0);
                ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(source).monospace()).extend());
                });
            }
            return;
        }
    };
    zoomable(ui, &mut cache.scene, k, &texture, natural, None);
}

/// A picture that can be zoomed (wheel, or the buttons) and moved (drag).
/// It starts fitted to the space; a double-click brings that back.
/// `max_fit` caps how much fitting may enlarge it.
fn zoomable(ui: &mut Ui, scene: &mut Option<SceneState>, k: u64, texture: &TextureHandle, natural: egui::Vec2, max_fit: Option<f32>) {
    const RADIUS: f32 = 11.0;
    let state = scene.filter(|s| s.key == k).unwrap_or(SceneState { key: k, view: None, picture: None });
    let mut rect = state.view.unwrap_or(Rect::NOTHING);
    let mut moved = state.view.is_some();
    let well = ui.available_rect_before_wrap();
    let area = well.size();
    ui.painter().rect_filled(well, RADIUS, shell::WELL);
    if rect == Rect::NOTHING
        && let Some(picture) = state.picture
    {
        // Fit, but do not blow small pictures up past `max_fit`. Until the
        // picture's place is known (first frame), the scene fits itself.
        let fit = (area.x / natural.x).min(area.y / natural.y);
        let scale = max_fit.map_or(fit, |m| fit.min(m));
        rect = Rect::from_center_size(picture.center(), area / scale.max(0.01));
    }
    let first = state.picture.is_none();
    // The corners are rounded on screen, so undo the scene's scale.
    let corner = if first { 0.0 } else { (RADIUS * rect.width() / area.x.max(1.0)).min(255.0) };
    let response = egui::Scene::new().zoom_range(0.02..=16.0).scroll_zooms(true).show(ui, &mut rect, |ui| {
        ui.add(egui::Image::new((texture.id(), natural)).corner_radius(corner as u8)).rect
    });
    moved |= response.response.changed() || response.response.dragged();
    if response.response.double_clicked() {
        moved = false;
    }
    if first {
        // Drawn once to learn where the picture is; fit it on the next frame.
        moved = false;
        ui.ctx().request_repaint();
    } else if ui.is_enabled() && (moved || ui.ctx().pointer_hover_pos().is_some_and(|at| well.contains(at))) {
        // Only while the user is at it. The scene is a layer of its own, so
        // its buttons need another one to be above the picture.
        let place = egui::Area::new(ui.scope_id().with("zoom")).order(egui::Order::Middle);
        let at = well.right_top() + vec2(-ZOOM_KEYS.x - 10.0, 10.0);
        match place.fixed_pos(at).show(ui.ctx(), |ui| zoom_keys(ui, area.x / rect.width())).inner {
            Some(Zoom::Fit) => moved = false,
            // One picture point per screen point.
            Some(Zoom::Actual) => (rect, moved) = (Rect::from_center_size(rect.center(), area), true),
            Some(Zoom::By(factor)) => (rect, moved) = (Rect::from_center_size(rect.center(), rect.size() * factor), true),
            None => {}
        }
    }
    *scene = Some(SceneState { key: k, view: moved.then_some(rect), picture: Some(response.inner) });
}

enum Zoom {
    Fit,
    Actual,
    By(f32),
}

const ZOOM_KEYS: egui::Vec2 = vec2(144.0, 32.0);

/// The zoom buttons, in the corner of the picture.
fn zoom_keys(ui: &mut Ui, scale: f32) -> Option<Zoom> {
    let (bar, _) = ui.allocate_exact_size(ZOOM_KEYS, Sense::hover());
    ui.painter().rect_filled(bar, 16, shell::SCREEN.gamma_multiply(0.92));
    ui.painter().rect_stroke(bar, 16, Stroke::new(1.0, shell::EDGE), egui::StrokeKind::Inside);
    let mut zoom = None;
    let mut button = |ui: &mut Ui, x: f32, icon: &'static str, hint: &str, what: Zoom| {
        let rect = Rect::from_center_size(bar.left_center() + vec2(x, 0.0), vec2(26.0, 26.0));
        let id = ui.scope_id().with(icon);
        if shell::icon_button(ui, rect, id, icon, hint).clicked() {
            zoom = Some(what);
        }
    };
    button(ui, 18.0, "minus", "Alejar (rueda)", Zoom::By(1.25));
    button(ui, 98.0, "plus", "Acercar (rueda)", Zoom::By(0.8));
    button(ui, 126.0, "fit", "Ver entera (doble clic)", Zoom::Fit);
    let percent = Rect::from_center_size(bar.left_center() + vec2(58.0, 0.0), vec2(48.0, 26.0));
    let actual = ui.interact(percent, ui.scope_id().with("actual"), Sense::click());
    actual.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Tamaño real"));
    let color = if actual.hovered() { shell::IVORY } else { shell::DIM };
    ui.painter().text(percent.center(), Align2::CENTER_CENTER, format!("{:.0}%", scale * 100.0), shell::label(13.5), color);
    if actual.on_hover_text("Tamaño real").clicked() {
        zoom = Some(Zoom::Actual);
    }
    zoom
}

fn player_view(ui: &mut Ui, cache: &mut Cache, cfg: &Config, source: &str, kind: Kind) {
    if cache.media.as_ref().is_none_or(|(s, _)| s != source) {
        let player = if is_store_file_name(source) {
            Player::open(&cfg.files_dir().join(source), kind)
        } else {
            Err("invalid media source".into())
        };
        let player = player.map(|mut p| {
            p.preview();
            p
        });
        cache.media = Some((source.to_string(), player));
    }
    let Some((_, Ok(player))) = &mut cache.media else {
        if let Some((_, Err(e))) = &cache.media {
            error(ui, &format!("No se puede reproducir este {}: {e}", if kind == Kind::Video { "vídeo" } else { "audio" }));
        }
        return;
    };
    player.update(ui.ctx());

    // Space plays or pauses; the arrows jump 5 seconds.
    let (toggle, back, forward) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::Space),
            i.consume_key(Modifiers::NONE, Key::ArrowLeft),
            i.consume_key(Modifiers::NONE, Key::ArrowRight),
        )
    });
    if toggle {
        player.toggle();
    }
    if back || forward {
        let step = if forward { 5.0 } else { -5.0 };
        player.seek(player.position() + step);
    }

    // The gaps around the buttons, and the buttons.
    let controls = 58.0;
    let area = ui.available_size() - vec2(0.0, controls);
    match kind {
        Kind::Video => {
            let (rect, response) = ui.allocate_exact_size(area, Sense::click());
            let aspect = player.aspect();
            let size = if rect.width() / rect.height().max(1.0) > aspect {
                vec2(rect.height() * aspect, rect.height())
            } else {
                vec2(rect.width(), rect.width() / aspect)
            };
            let frame = Rect::from_center_size(rect.center(), size);
            ui.painter().rect_filled(frame, f32::from(theme::RADIUS), Color32::BLACK);
            match player.texture() {
                Some(texture) => {
                    egui::Image::new((texture.id(), size)).corner_radius(theme::RADIUS).paint_at(ui, frame);
                }
                None => {
                    egui::Spinner::new().paint_at(ui, Rect::from_center_size(frame.center(), vec2(24.0, 24.0)));
                }
            }
            if response.clicked() {
                player.toggle();
            }
        }
        Kind::Audio => waveform(ui, player, area),
    }
    if let Some(e) = &player.error {
        error(ui, e);
    }
    ui.add_space(8.0);
    transport(ui, player);
}

/// The sound's peaks; the part already played is drawn in the accent colour.
/// Clicking seeks.
fn waveform(ui: &mut Ui, player: &mut Player, area: egui::Vec2) {
    let (rect, response) = ui.allocate_exact_size(vec2(area.x, area.y.clamp(60.0, 220.0)), Sense::click_and_drag());
    let dark = ui.visuals().dark_mode;
    let played_color = theme::kind_color("audio");
    let rest_color = theme::step(played_color, dark, theme::Step::Border);
    let duration = player.duration().unwrap_or(0.0);
    let progress = if duration > 0.0 { (player.position() / duration) as f32 } else { 0.0 };
    let peaks = player.waveform.lock().ok().and_then(|p| p.clone());
    let painter = ui.painter_at(rect);
    let bars = ((rect.width() / 4.0) as usize).max(1);
    match peaks.filter(|p| !p.is_empty()) {
        Some(peaks) => {
            for i in 0..bars {
                let from = i * peaks.len() / bars;
                let to = ((i + 1) * peaks.len() / bars).max(from + 1).min(peaks.len());
                let level = peaks[from..to].iter().copied().fold(0.0f32, f32::max).sqrt();
                let x = rect.left() + (i as f32 + 0.5) * rect.width() / bars as f32;
                let half = (level * rect.height() / 2.0).max(1.5);
                let color = if (i as f32 + 0.5) / (bars as f32) <= progress { played_color } else { rest_color };
                painter.line_segment([pos2(x, rect.center().y - half), pos2(x, rect.center().y + half)], Stroke::new(2.5, color));
            }
        }
        None => {
            painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(2.0, rest_color));
            let played = pos2(rect.left() + rect.width() * progress, rect.center().y);
            painter.line_segment([rect.left_center(), played], Stroke::new(2.0, played_color));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
    if duration > 0.0
        && (response.clicked() || response.dragged())
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let fraction = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        player.seek(fraction as f64 * duration);
    }
}

/// Play/pause, position, seek bar and volume.
fn transport(ui: &mut Ui, player: &mut Player) {
    ui.horizontal(|ui| {
        let icon = if player.playing { "⏸" } else { "▶" };
        let hint = if player.playing { "Pausa (Espacio)" } else { "Reproducir (Espacio)" };
        if ui.add(egui::Button::new(RichText::new(icon).size(18.0)).min_size(vec2(40.0, 32.0))).on_hover_text(hint).clicked() {
            player.toggle();
        }
        let position = player.position();
        let duration = player.duration();
        let time = match duration {
            Some(d) => format!("{} / {}", media::clock(position), media::clock(d)),
            None => media::clock(position),
        };
        ui.label(RichText::new(time).monospace());
        let volume_width = 110.0;
        if let Some(duration) = duration.filter(|d| *d > 0.0) {
            let mut at = position;
            let width = (ui.available_width() - volume_width - 40.0).max(60.0);
            ui.spacing_mut().slider_width = width;
            let seek = ui.add(egui::Slider::new(&mut at, 0.0..=duration).show_value(false));
            if seek.drag_stopped() || (seek.changed() && !seek.dragged()) {
                player.seek(at);
            }
        }
        if player.has_sound_device() {
            ui.label("🔊");
            ui.spacing_mut().slider_width = volume_width - 30.0;
            let mut volume = player.volume;
            if ui.add(egui::Slider::new(&mut volume, 0.0..=1.0).show_value(false)).changed() {
                player.set_volume(volume);
            }
        } else {
            ui.weak("sin dispositivo de sonido");
        }
    });
}

/// Ask the user for a secret; it goes to the Windows Credential Manager.
fn secret_view(ui: &mut Ui, artifact: &Artifact, name: &str, prompt: Option<&str>, cache: &mut Cache, intents: &mut Vec<Intent>) {
    let target = format!("{}{name}", secrets::PREFIX);
    ui.add_space(4.0);
    if let Some(prompt) = prompt {
        ui.label(RichText::new(prompt).size(15.0));
        ui.add_space(8.0);
    }
    match artifact.response.as_deref() {
        Some("saved") => {
            ui.label(RichText::new(format!("✔ Guardado en el Administrador de credenciales de Windows como {target}.")).size(15.0));
            ui.weak("El agente ya puede usarlo, sin haber visto el valor.");
            return;
        }
        Some("declined") => {
            ui.label(RichText::new("✖ Decidiste no compartir este secreto.").size(15.0));
            return;
        }
        _ => {}
    }
    if !secrets::is_supported() {
        error(ui, "Los secretos se guardan en el Administrador de credenciales de Windows, que este sistema no tiene.");
        return;
    }
    let shown = (artifact.id.clone(), artifact.revision);
    if cache.secret.as_ref().is_none_or(|f| f.artifact != shown) {
        let exists = secrets::get(name).map(|v| v.map(|mut v| secrets::wipe(&mut v)).is_some()).unwrap_or(false);
        cache.secret = Some(SecretForm { artifact: shown, name: name.to_string(), value: String::new(), reveal: false, exists, focused: false });
    }
    let form = cache.secret.as_mut().expect("just filled");
    ui.horizontal(|ui| {
        ui.weak("Se guarda como");
        ui.label(RichText::new(&target).monospace());
    });
    if form.exists {
        ui.colored_label(theme::level_color(Level::Warning), "Ya hay un secreto con este nombre; si guardas, se reemplaza.");
    }
    ui.add_space(8.0);
    let edit = ui.add(
        egui::TextEdit::singleline(&mut form.value)
            .password(!form.reveal)
            .hint_text("Pega o escribe el secreto")
            .desired_width(ui.available_width().min(520.0)),
    );
    if !form.focused {
        edit.request_focus();
        form.focused = true;
    }
    ui.checkbox(&mut form.reveal, "Mostrar");
    ui.add_space(10.0);
    let submit = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    ui.horizontal(|ui| {
        let save = ui.add_enabled(!form.value.is_empty(), egui::Button::new("Guardar en Windows").min_size(vec2(130.0, 32.0)));
        if save.clicked() || (submit && !form.value.is_empty()) {
            intents.push(Intent::SaveSecret);
        }
        if ui.add(egui::Button::new("No compartir").min_size(vec2(110.0, 32.0))).clicked() {
            intents.push(Intent::DeclineSecret);
        }
    });
    ui.add_space(8.0);
    ui.weak("El valor va directo al Administrador de credenciales, cifrado con tu usuario de Windows. Al agente solo se le dice que está ahí.");
}

fn table(ui: &mut Ui, columns: &[String], rows: &[Vec<String>]) {
    ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        egui::Grid::new("artifact-table").striped(true).spacing(vec2(24.0, 6.0)).show(ui, |ui| {
            for column in columns {
                ui.add(egui::Label::new(RichText::new(column).strong()).extend());
            }
            ui.end_row();
            for row in rows {
                for cell in row {
                    ui.add(egui::Label::new(cell).extend());
                }
                ui.end_row();
            }
        });
    });
}

fn number(value: f64, unit: &str) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text}{unit}")
}

fn bars(ui: &mut Ui, points: &[ChartPoint], unit: &str) {
    let max = points.iter().map(|p| p.value.abs()).fold(0.0, f64::max);
    let color = theme::kind_color("chart");
    // Measured outside the grid, whose columns only know their contents.
    let longest = points.iter().map(|p| p.label.chars().count()).max().unwrap_or(0);
    let track = (ui.available_width() - longest.min(30) as f32 * 8.0 - 110.0).max(120.0);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        egui::Grid::new("artifact-bars").spacing(vec2(12.0, 8.0)).show(ui, |ui| {
            let rail = ui.visuals().faint_bg_color;
            for point in points {
                ui.label(&point.label);
                let (rect, _) = ui.allocate_exact_size(vec2(track, 16.0), Sense::hover());
                let fraction = if max > 0.0 { (point.value.abs() / max) as f32 } else { 0.0 };
                // Negative values keep their length but are drawn in red.
                let fill = if point.value < 0.0 { Color32::from_rgb(220, 70, 70) } else { color };
                let bar = Rect::from_min_size(rect.min, vec2(track * fraction, rect.height()));
                ui.painter().rect_filled(rect, 8.0, rail);
                ui.painter().rect_filled(bar, 8.0, fill);
                ui.label(number(point.value, unit));
                ui.end_row();
            }
        });
    });
}

fn line(ui: &mut Ui, points: &[ChartPoint], unit: &str) {
    let min = points.iter().map(|p| p.value).fold(f64::INFINITY, f64::min);
    let max = points.iter().map(|p| p.value).fold(f64::NEG_INFINITY, f64::max);
    let span = if max > min { max - min } else { 1.0 };
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let plot = Rect::from_min_max(rect.min + vec2(8.0, 22.0), rect.max - vec2(8.0, 22.0));
    let step = if points.len() > 1 { plot.width() / (points.len() - 1) as f32 } else { 0.0 };
    let place = |i: usize, value: f64| {
        let x = if points.len() > 1 { plot.left() + step * i as f32 } else { plot.center().x };
        pos2(x, plot.bottom() - ((value - min) / span) as f32 * plot.height())
    };
    let path: Vec<_> = points.iter().enumerate().map(|(i, p)| place(i, p.value)).collect();
    let color = theme::kind_color("chart");
    let text = ui.visuals().text_color();
    let painter = ui.painter();
    for &point in &path {
        painter.circle_filled(point, 3.0, color);
    }
    painter.line(path, Stroke::new(2.0, color));

    let font = FontId::proportional(12.0);
    painter.text(rect.left_top(), Align2::LEFT_TOP, format!("máx {}", number(max, unit)), font.clone(), text);
    painter.text(rect.right_top(), Align2::RIGHT_TOP, format!("mín {}", number(min, unit)), font.clone(), text);
    if let (Some(first), Some(last)) = (points.first(), points.last()) {
        painter.text(rect.left_bottom(), Align2::LEFT_BOTTOM, &first.label, font.clone(), text);
        painter.text(rect.right_bottom(), Align2::RIGHT_BOTTOM, &last.label, font, text);
    }
    // The nearest point's exact value on hover.
    if let Some(pointer) = response.hover_pos()
        && let Some(i) = (0..points.len()).min_by(|&a, &b| {
            let distance = |i: usize| (place(i, points[i].value).x - pointer.x).abs();
            distance(a).total_cmp(&distance(b))
        })
    {
        response.on_hover_text(format!("{}: {}", points[i].label, number(points[i].value, unit)));
    }
}

/// A block of Markdown, ready to be laid out.
#[derive(Debug, Default, PartialEq)]
pub struct Block {
    pub spans: Vec<(String, Inline)>,
    /// Fenced or indented code: framed and monospaced.
    pub code: bool,
    /// The fence's language, which picks the highlighting; `mermaid` fences
    /// are drawn as diagrams.
    pub language: Option<String>,
    /// How many lists it is inside of.
    pub indent: usize,
    /// It opens a list item: its first span is the bullet or number.
    pub item: bool,
    pub table: Option<TableBlock>,
}

#[derive(Debug, Default, PartialEq)]
pub struct TableBlock {
    align: Vec<Alignment>,
    /// The header, then the body; each cell is a list of styled pieces.
    pub rows: Vec<Vec<Vec<(String, Inline)>>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Inline {
    pub heading: u8,
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
    pub weak: bool,
}

/// Turn Markdown into styled blocks. HTML is kept as literal text and links
/// are not clickable: only artifact actions may open URLs.
pub fn markdown_blocks(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut block = Block::default();
    let mut style = Inline::default();
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut links: Vec<String> = Vec::new();
    let mut quotes = 0usize;
    let mut table: Option<TableBlock> = None;

    fn flush(blocks: &mut Vec<Block>, block: &mut Block) {
        if !block.spans.is_empty() {
            blocks.push(std::mem::take(block));
        }
        *block = Block::default();
    }
    let push = |block: &mut Block, quotes: usize, text: &str, style: Inline| {
        if block.spans.is_empty() && quotes > 0 {
            block.spans.push(("▎ ".repeat(quotes), Inline { weak: true, ..Inline::default() }));
        }
        block.spans.push((text.to_string(), style));
    };

    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(source, options) {
        // Only blocks of their own get the quote mark, not every table cell.
        let marks = if table.is_some() { 0 } else { quotes };
        if block.spans.is_empty() {
            block.indent = lists.len();
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Table(align) => {
                    flush(&mut blocks, &mut block);
                    table = Some(TableBlock { align, rows: Vec::new() });
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some(table) = &mut table {
                        table.rows.push(Vec::new());
                    }
                }
                Tag::Heading { level, .. } => {
                    flush(&mut blocks, &mut block);
                    style.heading = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    };
                }
                Tag::BlockQuote(_) => {
                    flush(&mut blocks, &mut block);
                    quotes += 1;
                }
                Tag::CodeBlock(kind) => {
                    flush(&mut blocks, &mut block);
                    let mut fence = None;
                    if let CodeBlockKind::Fenced(language) = kind {
                        // Only the first word names the language (```rust ignore).
                        fence = language.split_whitespace().next().map(str::to_string);
                    }
                    if let Some(language) = fence.as_ref().filter(|l| !l.eq_ignore_ascii_case("mermaid")) {
                        let weak = Inline { weak: true, ..Inline::default() };
                        blocks.push(Block { spans: vec![(language.clone(), weak)], indent: lists.len(), ..Block::default() });
                    }
                    block.code = true;
                    block.language = fence;
                    style.code = true;
                }
                Tag::List(start) => {
                    flush(&mut blocks, &mut block);
                    lists.push(start);
                }
                Tag::Item => {
                    flush(&mut blocks, &mut block);
                    let indent = "    ".repeat(lists.len().saturating_sub(1));
                    let bullet = match lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{indent}{}. ", *n - 1)
                        }
                        _ => format!("{indent}• "),
                    };
                    push(&mut block, marks, &bullet, Inline::default());
                    block.indent = lists.len();
                    block.item = quotes == 0;
                }
                Tag::Emphasis => style.emphasis = true,
                Tag::Strong => style.strong = true,
                Tag::Strikethrough => style.strike = true,
                Tag::Link { dest_url, .. } => links.push(dest_url.into_string()),
                Tag::Image { .. } => push(&mut block, marks, "[image: ", Inline { weak: true, ..style }),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    flush(&mut blocks, &mut block);
                    style.heading = 0;
                }
                TagEnd::Paragraph | TagEnd::Item => flush(&mut blocks, &mut block),
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut block.spans);
                    if let Some(row) = table.as_mut().and_then(|t| t.rows.last_mut()) {
                        row.push(cell);
                    }
                }
                TagEnd::Table => {
                    blocks.push(Block { table: table.take(), indent: lists.len(), ..Block::default() });
                }
                TagEnd::BlockQuote(_) => {
                    flush(&mut blocks, &mut block);
                    quotes = quotes.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    if let Some((text, _)) = block.spans.last_mut() {
                        text.truncate(text.trim_end_matches('\n').len());
                    }
                    flush(&mut blocks, &mut block);
                    style.code = false;
                }
                TagEnd::List(_) => {
                    flush(&mut blocks, &mut block);
                    lists.pop();
                }
                TagEnd::Emphasis => style.emphasis = false,
                TagEnd::Strong => style.strong = false,
                TagEnd::Strikethrough => style.strike = false,
                TagEnd::Link => {
                    if let Some(url) = links.pop() {
                        push(&mut block, marks, &format!(" ({url})"), Inline { weak: true, ..style });
                    }
                }
                TagEnd::Image => push(&mut block, marks, "]", Inline { weak: true, ..style }),
                _ => {}
            },
            Event::Text(text) => push(&mut block, marks, &text, style),
            Event::Code(text) => push(&mut block, marks, &text, Inline { code: true, ..style }),
            // The usual way to break a line inside a table cell.
            Event::InlineHtml(tag) if table.is_some() && is_line_break(&tag) => push(&mut block, marks, "\n", style),
            Event::Html(text) | Event::InlineHtml(text) => {
                push(&mut block, marks, &text, Inline { weak: true, ..style })
            }
            Event::SoftBreak => push(&mut block, marks, " ", style),
            Event::HardBreak => push(&mut block, marks, "\n", style),
            Event::Rule => {
                flush(&mut blocks, &mut block);
                // An empty block is drawn as a separator line.
                blocks.push(Block::default());
            }
            Event::TaskListMarker(done) => push(&mut block, marks, if done { "☑ " } else { "☐ " }, style),
            _ => {}
        }
    }
    flush(&mut blocks, &mut block);
    blocks
}

pub(crate) fn is_line_break(tag: &str) -> bool {
    let name = tag.trim_start_matches('<').trim_end_matches('>').trim_end_matches('/').trim();
    name.eq_ignore_ascii_case("br")
}

/// A fenced code block: a Mermaid diagram, or highlighted code.
fn fenced(ui: &mut Ui, block: &Block, cache: &mut Cache) -> bool {
    let Some(language) = block.language.as_deref() else { return false };
    let text: String = block.spans.iter().map(|(t, _)| t.as_str()).collect();
    if language.eq_ignore_ascii_case("mermaid") {
        let dark = ui.visuals().dark_mode;
        let ctx = ui.ctx().clone();
        let k = key(("mermaid", &text, dark));
        match cache.diagram(&ctx, k, Some(mermaid::background(dark)), || mermaid::to_svg(&text, dark)) {
            Ok((texture, natural)) => {
                // As wide as it naturally is, but never wider than the page.
                let scale = (ui.available_width() / natural.x).min(1.0);
                ui.add(egui::Image::new((texture.id(), *natural * scale)).corner_radius(theme::RADIUS));
            }
            Err(e) => {
                error(ui, &format!("No se puede dibujar el diagrama: {e}"));
                return false;
            }
        }
        ui.add_space(6.0);
        return true;
    }
    let dark = ui.visuals().dark_mode;
    let Some(lines) = cache.highlighted(&text, Some(language), dark).cloned() else { return false };
    egui::Frame::group(ui.style()).fill(ui.visuals().code_bg_color).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ScrollArea::horizontal().id_salt(key(&text)).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (line, plain) in lines.iter().zip(text.lines()) {
                    ui.add(egui::Label::new(code_line(ui, Some(line), plain, None)).extend());
                }
            });
        });
    });
    ui.add_space(4.0);
    true
}

/// Styled text as one layout job. `code` is a whole code block, whose
/// background is already there.
fn inline_job(ui: &Ui, spans: &[(String, Inline)], code: bool, header: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    let visuals = ui.visuals();
    for (text, style) in spans {
        let size = match style.heading {
            1 => 24.0,
            2 => 20.0,
            3 => 17.0,
            _ => 14.5,
        };
        let mut rich = RichText::new(text).size(size);
        if style.strong || style.heading > 0 || header {
            rich = rich.strong().color(visuals.strong_text_color());
        }
        if style.emphasis {
            rich = rich.italics();
        }
        if style.strike {
            rich = rich.strikethrough();
        }
        if style.weak {
            rich = rich.weak();
        }
        if style.code {
            rich = rich.monospace().size(13.5);
            if !code {
                rich = rich.code();
            }
        }
        rich.append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    }
    job
}

/// A table with aligned columns whose long cells wrap. One that cannot fit
/// even so scrolls sideways.
fn table_block(ui: &mut Ui, table: &TableBlock, id: usize) {
    let columns = table.rows.first().map_or(0, Vec::len);
    if columns == 0 {
        return;
    }
    let pad = vec2(12.0, 7.0);
    let width_of = |ui: &Ui, mut job: LayoutJob| {
        job.wrap.max_width = f32::INFINITY;
        ui.fonts_mut(|f| f.layout_job(job)).size().x.ceil() + 1.0
    };
    let mut natural = vec![0.0f32; columns];
    let mut minimum = vec![0.0f32; columns];
    for (r, row) in table.rows.iter().enumerate() {
        for (c, cell) in row.iter().enumerate().take(columns) {
            natural[c] = natural[c].max(width_of(ui, inline_job(ui, cell, false, r == 0)));
            let longest = cell
                .iter()
                .flat_map(|(text, style)| text.split_whitespace().map(move |word| (word, style)))
                .max_by_key(|(word, _)| word.chars().count());
            if let Some((word, style)) = longest {
                // A long URL may be cut; it must not push the rest out of sight.
                let word = width_of(ui, inline_job(ui, &[(word.to_string(), *style)], false, r == 0)).min(220.0);
                minimum[c] = minimum[c].max(word);
            }
        }
    }
    let widths = fit_columns(&natural, &minimum, ui.available_width() - pad.x * 2.0 * columns as f32);
    let total: f32 = widths.iter().map(|w| w + pad.x * 2.0).sum();
    let border = ui.visuals().widgets.noninteractive.bg_stroke;
    let header_fill = ui.visuals().code_bg_color;
    let stripe = ui.visuals().faint_bg_color;

    ScrollArea::horizontal().id_salt(("table", id)).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let top = ui.cursor().min;
            for (r, row) in table.rows.iter().enumerate() {
                let cells: Vec<_> = (0..columns)
                    .map(|c| {
                        let mut job = inline_job(ui, row.get(c).map_or(&[][..], Vec::as_slice), false, r == 0);
                        job.wrap.max_width = widths[c];
                        let size = ui.fonts_mut(|f| f.layout_job(job.clone())).size();
                        (job, size)
                    })
                    .collect();
                let height = cells.iter().map(|(_, size)| size.y).fold(0.0, f32::max) + pad.y * 2.0;
                let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
                // Long tables: only what is on screen becomes widgets.
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let fill = if r == 0 { header_fill } else if r % 2 == 0 { stripe } else { Color32::TRANSPARENT };
                ui.painter().rect_filled(rect, 0.0, fill);
                if r > 0 {
                    ui.painter().hline(rect.x_range(), rect.top(), border);
                }
                let mut x = rect.left();
                for (c, (job, size)) in cells.into_iter().enumerate() {
                    if c > 0 {
                        ui.painter().vline(x, rect.y_range(), border);
                    }
                    let free = (widths[c] - size.x).max(0.0);
                    let shift = match table.align.get(c) {
                        Some(Alignment::Center) => free / 2.0,
                        Some(Alignment::Right) => free,
                        _ => 0.0,
                    };
                    let place = Rect::from_min_size(pos2(x + pad.x + shift, rect.top() + pad.y), vec2(widths[c] - shift, size.y));
                    let layout = egui::Layout::top_down(egui::Align::Min);
                    let mut cell = ui.new_child(egui::UiBuilder::new().id_salt((r, c)).max_rect(place).layout(layout));
                    cell.label(job);
                    x += widths[c] + pad.x * 2.0;
                }
            }
            let outline = Rect::from_min_max(top, pos2(top.x + total, ui.cursor().min.y));
            ui.painter().rect_stroke(outline, 0.0, border, egui::StrokeKind::Inside);
        });
    });
    ui.add_space(4.0);
}

/// Space each list level moves its text to the right; bullets sit in it.
const LIST_INDENT: f32 = 24.0;

fn markdown(ui: &mut Ui, source: &str, cache: &mut Cache) {
    for (id, block) in markdown_blocks(source).iter().enumerate() {
        if block.indent == 0 {
            markdown_block(ui, block, id, cache);
            continue;
        }
        // Text that wraps stays to the right of its bullet.
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let marker = block.item.then(|| block.spans.split_first()).flatten();
            let levels = if marker.is_some() { block.indent - 1 } else { block.indent };
            ui.add_space(levels as f32 * LIST_INDENT);
            let rest = match marker {
                Some(((text, style), rest)) => {
                    let start = ui.cursor().left();
                    ui.label(inline_job(ui, &[(text.trim().to_string(), *style)], false, false));
                    ui.add_space((LIST_INDENT - (ui.cursor().left() - start)).max(6.0));
                    Some(rest)
                }
                None => None,
            };
            ui.vertical(|ui| match rest {
                Some(rest) => {
                    ui.label(inline_job(ui, rest, false, false));
                }
                None => markdown_block(ui, block, id, cache),
            });
        });
        ui.add_space(2.0);
    }
}

fn markdown_block(ui: &mut Ui, block: &Block, id: usize, cache: &mut Cache) {
    if let Some(table) = &block.table {
        return table_block(ui, table, id);
    }
    if block.spans.is_empty() {
        ui.separator();
        return;
    }
    if block.code && fenced(ui, block, cache) {
        return;
    }
    let job = inline_job(ui, &block.spans, block.code, false);
    if block.code {
        egui::Frame::group(ui.style()).fill(ui.visuals().code_bg_color).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(job);
        });
    } else {
        ui.label(job);
    }
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(block: &Block) -> String {
        block.spans.iter().map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn markdown_blocks_keep_structure_and_show_html_literally() {
        let source = "# Title\n\nSome **bold** [link](http://x.dev).\n\n- one\n- two\n\n> quoted\n\n```rs\nfn a() {}\n```\n\n<script>x</script>\n";
        let blocks = markdown_blocks(source);
        let lines: Vec<String> = blocks.iter().map(text).collect();
        assert_eq!(
            lines,
            ["Title", "Some bold link (http://x.dev).", "• one", "• two", "▎ quoted", "rs", "fn a() {}", "<script>x</script>\n"]
        );
        assert_eq!(blocks[0].spans[0].1.heading, 1);
        assert!(blocks[1].spans[1].1.strong);
        assert!(blocks[6].code && !blocks[5].code);
        assert_eq!(blocks[6].language.as_deref(), Some("rs"));
    }

    #[test]
    fn mermaid_fences_are_kept_for_drawing_without_a_label() {
        let blocks = markdown_blocks("Intro\n\n```mermaid\nflowchart LR\n  A --> B\n```\n");
        let lines: Vec<String> = blocks.iter().map(text).collect();
        assert_eq!(lines, ["Intro", "flowchart LR\n  A --> B"]);
        assert_eq!(blocks[1].language.as_deref(), Some("mermaid"));
    }

    #[test]
    fn tables_keep_their_cells_apart() {
        let source = "Intro\n\n| **#** | Texto |\n|:-:|---|\n| 1 | con **negrita** y `x` |\n| 2 | uno<br>dos |\n\nFin";
        let blocks = markdown_blocks(source);
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        let table = blocks[1].table.as_ref().unwrap();
        let cell = |r: usize, c: usize| table.rows[r][c].iter().map(|(t, _)| t.as_str()).collect::<String>();
        assert_eq!((table.rows.len(), table.rows[0].len()), (3, 2));
        assert_eq!((cell(0, 0).as_str(), cell(1, 1).as_str(), cell(2, 1).as_str()), ("#", "con negrita y x", "uno\ndos"));
        assert_eq!(table.align, [Alignment::Center, Alignment::None]);
        assert!(table.rows[1][1][1].1.strong && !table.rows[1][1][0].1.strong);
        assert_eq!(text(&blocks[2]), "Fin");
    }

    #[test]
    fn list_items_know_their_level() {
        let blocks = markdown_blocks("1. uno\n\n   sigue\n   - dentro\n\nfuera");
        let got: Vec<_> = blocks.iter().map(|b| (text(b), b.indent, b.item)).collect();
        let want = [("1. uno", 1, true), ("sigue", 1, false), ("    • dentro", 2, true), ("fuera", 0, false)];
        assert_eq!(got, want.map(|(t, i, item)| (t.to_string(), i, item)));
    }

    #[test]
    fn galleries_go_both_ways_and_stop_at_the_ends() {
        assert_eq!(gallery_step(0, 3, 1), 1);
        assert_eq!(gallery_step(1, 3, -1), 0);
        assert_eq!(gallery_step(0, 3, -1), 0);
        assert_eq!(gallery_step(2, 3, 1), 2);
        assert_eq!(gallery_step(9, 3, 0), 2, "the gallery shrank");
    }

    #[test]
    fn chart_numbers_drop_trailing_zeros() {
        assert_eq!(number(38.4, "s"), "38.4s");
        assert_eq!(number(12.0, ""), "12");
        assert_eq!(number(0.125, "ms"), "0.12ms");
    }
}
