//! Everything around the slide: the list, the slide's header and tools, the
//! approval bar and the command palette.

use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Id, Key, Label, Layout, Modifiers, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, TextEdit, TextStyle, Ui, UiBuilder, pos2, text::LayoutJob, vec2,
};

use super::{
    Intent, ListView, icons,
    session::{self, Session},
    shell::{self, DIM, Face, IVORY, ORANGE, PILL_HEIGHT},
    theme::{self, rgb},
};
use crate::{
    protocol::{Artifact, ArtifactMeta, Content, Level, Risk},
    share, time,
};

const WAITING: Color32 = rgb(0xf2b441);
const OK: Color32 = rgb(0x4bb564);

pub fn copy_text(session: &Session) -> Option<String> {
    session.current()?.content.as_ref().ok()?.copy_text()
}

/// What the interface calls each artifact type.
pub fn kind_name(kind: &str) -> &str {
    match kind {
        "image" => "Imagen",
        "gallery" => "Galería",
        "qr" => "Código QR",
        "message" => "Mensaje",
        "markdown" => "Documento",
        "table" => "Tabla",
        "chart" => "Gráfica",
        "code" => "Código",
        "mermaid" => "Diagrama",
        "excalidraw" => "Boceto",
        "video" => "Vídeo",
        "audio" => "Audio",
        "secret" => "Secreto",
        other => other,
    }
}

/// `Hoy • 2:14 PM`, `Ayer • 5:32 PM`, `Dic 14 • 9:27 PM`; both times are in
/// seconds of the user's own clock.
fn moment(now: u64, then: u64) -> String {
    const MONTHS: [&str; 12] = ["Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic"];
    let (today, day) = (now / 86_400, then / 86_400);
    let (hour, minute) = (then % 86_400 / 3600, then % 3600 / 60);
    let clock = format!("{}:{minute:02} {}", (hour + 11) % 12 + 1, if hour < 12 { "AM" } else { "PM" });
    let (year, month, date) = time::civil_from_days(day as i64);
    let day = match today.saturating_sub(day) {
        0 => "Hoy".to_string(),
        1 => "Ayer".to_string(),
        _ if time::civil_from_days(today as i64).0 == year => format!("{} {date}", MONTHS[month as usize - 1]),
        _ => return format!("{} {date}, {year}", MONTHS[month as usize - 1]),
    };
    format!("{day} • {clock}")
}

fn when(created_at: &str) -> Option<String> {
    let (now, then) = (time::now_unix(), time::parse_rfc3339(created_at)?);
    Some(match (time::to_local(now), time::to_local(then)) {
        (Some(now), Some(then)) => moment(now, then),
        _ => time::age(now, then),
    })
}

// The list

/// The panel with every slide, newest first, and the key to add one.
pub fn sidebar(ui: &mut Ui, session: &Session, view: &ListView, intents: &mut Vec<Intent>) {
    let area = ui.max_rect();
    let title = pos2(area.left() + 3.0, area.top() + 15.0);
    ui.painter().text(title, Align2::LEFT_CENTER, "PROYECCIONES", FontId::monospace(13.5), DIM);
    let search = Rect::from_center_size(pos2(area.right() - 13.0, title.y), vec2(26.0, 26.0));
    if shell::icon_button(ui, search, Id::unique("palette-button"), "search", "Buscar proyecciones y acciones (Ctrl+K)").clicked() {
        intents.push(Intent::OpenPalette);
    }

    let add = Rect::from_min_max(pos2(area.left(), area.bottom() - 36.0), area.max);
    ui.painter().hline(area.x_range(), add.top() - 11.0, Stroke::new(1.0, rgb(0x2b2624)));
    if new_button(ui, add) {
        intents.push(Intent::New);
    }

    let list = Rect::from_min_max(pos2(area.left() - 6.0, title.y + 18.0), pos2(area.right() + 6.0, add.top() - 12.0));
    ui.scope_builder(UiBuilder::new().max_rect(list), |ui| slides(ui, session, view, intents));
}

fn new_button(ui: &mut Ui, rect: Rect) -> bool {
    const TEXT: &str = "Nueva proyección";
    let response = ui.interact(rect, Id::unique("new"), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, TEXT));
    let painter = ui.painter();
    painter.rect_filled(rect, 11, if response.hovered() { rgb(0x2a2523) } else { rgb(0x1d1a18) });
    let edge = if response.has_focus() { ORANGE } else { shell::EDGE };
    painter.rect_stroke(rect, 11, Stroke::new(1.0, edge), StrokeKind::Inside);
    icons::paint(painter, "plus", rect.left_center() + vec2(35.0, 0.0), 17.0, IVORY);
    painter.text(rect.left_center() + vec2(56.0, 0.0), Align2::LEFT_CENTER, TEXT, shell::label(14.5), IVORY);
    response.on_hover_text("Elige un archivo tuyo: imagen, vídeo, audio, Markdown, CSV, código… (N)").clicked()
}

fn slides(ui: &mut Ui, session: &Session, view: &ListView, intents: &mut Vec<Intent>) {
    let metas = session.repo().metas();
    let agents = agents(metas);
    if agents.len() > 1 {
        egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 6, top: 0, bottom: 4 }).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| filters(ui, &agents, view, intents));
        });
    }
    let shown = |m: &ArtifactMeta| view.filter.is_none() || m.agent_id.as_deref() == view.filter.as_deref();
    // Newest first; slides waiting for a reply are pinned on top.
    let (waiting, rest): (Vec<usize>, Vec<usize>) = (0..metas.len())
        .rev()
        .filter(|&i| shown(&metas[i]))
        .partition(|&i| session::is_waiting(metas[i].actions, metas[i].response.as_deref()));
    let current = session.selected_index().map(|i| metas[i].id.clone());
    let arrived = ui.data_mut(|d| {
        let last: &mut Option<String> = d.get_temp_mut_or_default(Id::unique("last-selected"));
        std::mem::replace(last, current.clone()) != current
    });
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        // Room for the selected slide's glow, which the list would cut.
        egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 6, top: 4, bottom: 6 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            if metas.is_empty() {
                let text = RichText::new("Aquí verás lo que proyecten tus agentes.").font(shell::label(13.5)).color(DIM);
                ui.label(text);
            }
            for &index in waiting.iter().chain(&rest) {
                let selected = session.selected_index() == Some(index);
                if selected && arrived {
                    // It may have been chosen with the keyboard, or by an agent.
                    let height = if view.compact { 36.0 } else { 56.0 };
                    let place = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
                    ui.scroll_to_rect(place.expand(8.0), None);
                }
                slide(ui, &metas[index], index, selected, waiting.contains(&index), view.compact, intents);
            }
        });
    });
}

/// One chip per agent: show only what it published.
fn filters(ui: &mut Ui, agents: &[String], view: &ListView, intents: &mut Vec<Intent>) {
    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
    ui.spacing_mut().button_padding = vec2(8.0, 3.0);
    ui.spacing_mut().interact_size.y = 22.0;
    if ui.add(Button::selectable(view.filter.is_none(), RichText::new("Todos").small())).clicked() {
        intents.push(Intent::Filter(None));
    }
    for agent in agents {
        let on = view.filter.as_deref() == Some(agent.as_str());
        let text = RichText::new(format!("● {agent}")).small();
        let text = if on { text } else { text.color(theme::agent_color(agent)) };
        if ui.add(Button::selectable(on, text)).clicked() {
            intents.push(Intent::Filter(if on { None } else { Some(agent.clone()) }));
        }
    }
}

/// One slide in the list: its type, its title and (unless compact) when it
/// was published.
fn slide(ui: &mut Ui, meta: &ArtifactMeta, index: usize, selected: bool, waiting: bool, compact: bool, intents: &mut Vec<Intent>) {
    let height = if compact { 36.0 } else { 56.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &meta.title));
    let painter = ui.painter().clone();
    if selected {
        shell::glow(&painter, rect, 11, ORANGE.gamma_multiply(0.3), 10.0);
        painter.rect_filled(rect, 11, rgb(0x291812));
        painter.rect_stroke(rect, 11, Stroke::new(1.5, ORANGE), StrokeKind::Inside);
    } else {
        painter.rect_filled(rect, 11, if response.hovered() { rgb(0x262120) } else { rgb(0x1c1918) });
        painter.rect_stroke(rect, 11, Stroke::new(1.0, rgb(0x272220)), StrokeKind::Inside);
    }
    let icon = if selected { ORANGE } else { DIM };
    let size = if compact { 19.0 } else { 27.0 };
    icons::paint(&painter, icons::of_kind(&meta.kind), rect.left_center() + vec2(27.0, 0.0), size, icon);

    let end = pos2(rect.right() - 16.0, rect.center().y);
    let left = rect.left() + if compact { 46.0 } else { 54.0 };
    let width = end.x - 8.0 - left;
    let title = shell::one_line(ui, &meta.title, shell::label(14.0), IVORY, width);
    if compact {
        painter.galley(pos2(left, rect.center().y - title.size().y / 2.0), title, IVORY);
    } else {
        painter.galley(pos2(left, rect.center().y - 1.0 - title.size().y), title, IVORY);
        let (detail, color) = match waiting {
            true => ("Espera tu respuesta".to_string(), WAITING),
            false => (when(&meta.created_at).unwrap_or_default(), DIM),
        };
        let detail = shell::one_line(ui, &detail, shell::label(12.5), color, width);
        painter.galley(pos2(left, rect.center().y + 3.0), detail, color);
    }

    // Under the mouse, the light becomes the key to delete the slide.
    let bin = Rect::from_center_size(end - vec2(3.0, 0.0), vec2(28.0, 28.0));
    if enabled && ui.rect_contains_pointer(rect) {
        if shell::icon_button(ui, bin, response.id.with("delete"), "trash", "Eliminar (D)").clicked() {
            intents.push(Intent::Select(index));
            intents.push(Intent::Dismiss);
        }
    } else {
        let light = if waiting { WAITING } else if selected { ORANGE } else { rgb(0x4e4642) };
        if waiting || selected {
            painter.circle_filled(end, 6.5, light.gamma_multiply(0.18));
        }
        painter.circle_filled(end, 4.0, light);
    }

    if response.clicked() {
        intents.push(Intent::Select(index));
    }
    response.context_menu(|ui| {
        if ui.button("Mostrar").clicked() {
            intents.push(Intent::Select(index));
        }
        if ui.button("Eliminar…").clicked() {
            intents.push(Intent::Select(index));
            intents.push(Intent::Dismiss);
        }
    });
    let about = [Some(meta.title.clone()), meta.agent_id.clone(), meta.status.clone(), when(&meta.created_at)];
    response.on_hover_text(about.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"));
}

// The screen

pub const HEADER_HEIGHT: f32 = 62.0;

/// What is on screen, who sent it and what type it is.
pub fn header(ui: &mut Ui, rect: Rect, artifact: &Artifact) {
    let painter = ui.painter().clone();
    let middle = rect.center().y + 2.0;
    // What kind of thing this is, at the right.
    let name = kind_name(&artifact.kind);
    let name = painter.layout_no_wrap(name.to_string(), shell::label(14.5), IVORY);
    let pill = Rect::from_min_max(
        pos2(rect.right() - name.size().x - 50.0, middle - PILL_HEIGHT / 2.0),
        pos2(rect.right() - 7.0, middle + PILL_HEIGHT / 2.0),
    );
    let waiting = session::is_waiting(artifact.actions.len(), artifact.response.as_deref());
    painter.rect_filled(pill, (PILL_HEIGHT / 2.0) as u8, shell::RAISED);
    painter.rect_stroke(pill, (PILL_HEIGHT / 2.0) as u8, Stroke::new(1.0, shell::EDGE), StrokeKind::Inside);
    painter.circle_filled(pill.left_center() + vec2(17.0, 0.0), 4.0, if waiting { WAITING } else { OK });
    painter.galley(pill.left_center() + vec2(29.0, -name.size().y / 2.0), name, IVORY);
    let mut right = pill.left() - 14.0;
    if let Some(status) = artifact.status.as_deref().filter(|s| !s.is_empty()) {
        let status = shell::one_line(ui, status, shell::label(13.0), DIM, 160.0);
        right -= status.size().x;
        painter.galley(pos2(right, middle - status.size().y / 2.0), status, DIM);
        right -= 14.0;
    }

    let icon = pos2(rect.left() + 31.0, middle);
    shell::glow(&painter, Rect::from_center_size(icon, vec2(22.0, 18.0)), 6, ORANGE.gamma_multiply(0.13), 18.0);
    icons::paint(&painter, icons::of_kind(&artifact.kind), icon, 34.0, ORANGE);
    painter.vline(rect.left() + 59.0, middle - 19.0..=middle + 19.0, Stroke::new(1.0, rgb(0x2c2725)));

    let left = rect.left() + 76.0;
    let title = shell::one_line(ui, &artifact.title, FontId::monospace(16.5), IVORY, right - left);
    let by = artifact.agent_id.as_ref().map(|agent| format!("Generado por {agent}"));
    let detail = artifact.description.clone().filter(|d| !d.is_empty()).or(by);
    if let Some(detail) = detail {
        painter.galley(pos2(left, middle - 2.0 - title.size().y), title, IVORY);
        let detail = shell::one_line(ui, &detail, shell::label(13.5), DIM, right - left);
        painter.galley(pos2(left, middle + 3.0), detail, DIM);
    } else {
        painter.galley(pos2(left, middle - title.size().y / 2.0), title, IVORY);
    }
    // What does not fit, and where it comes from.
    let about = [
        Some(artifact.title.clone()),
        artifact.description.clone(),
        artifact.agent_id.as_ref().map(|a| format!("Agente: {a}")),
        artifact.project_id.as_ref().map(|p| format!("Proyecto: {p}")),
        when(&artifact.created_at),
    ];
    let text = Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()));
    let response = ui.interact(text, Id::unique("about"), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &artifact.title));
    response.on_hover_text(about.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"));
}

/// The row under the slide: which picture of how many, and what can be done
/// with it.
pub fn tools(ui: &mut Ui, session: &Session, picture: Option<(usize, usize)>, intents: &mut Vec<Intent>) {
    let Some(current) = session.current() else { return };
    let copy = copy_text(session);
    let savable = matches!(&current.content, Ok(content) if !matches!(content, Content::Secret { .. }));
    let buttons: Vec<(&'static str, &str, &str, Intent)> = [
        copy.map(|text| ("copy", "Copiar", "Copiar el contenido (C)", Intent::Copy(text))),
        savable.then_some(("download", "Descargar", "Guardar el archivo en tu equipo (G)", Intent::Download)),
        savable.then_some(("open", "Abrir", "Verlo a pantalla completa (F)", Intent::Present)),
        share::is_shareable(&current.artifact.kind)
            .then_some(("share", "Compartir", "Guardarlo como página web para otra persona (S)", Intent::Share)),
    ]
    .into_iter()
    .flatten()
    .collect();
    const GAP: f32 = 11.0;
    ui.spacing_mut().item_spacing.x = GAP;
    let wanted: f32 = buttons.iter().map(|b| shell::pill_width(ui, Some(b.1)) + GAP).sum();
    let short = wanted + picture.map_or(0.0, |_| shell::PAGER_WIDTH) > ui.available_width();
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        if let Some((index, count)) = picture
            && let Some(delta) = shell::pager(ui, index, count)
        {
            intents.push(Intent::Turn(delta));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (icon, text, hint, intent) in buttons.into_iter().rev() {
                if shell::pill(ui, icon, text, short).on_hover_text(hint).clicked() {
                    intents.push(intent);
                }
            }
        });
    });
}

/// The result of the last thing the user did, over the screen.
pub fn toast(ui: &Ui, screen: Rect, text: &str, is_error: bool) -> bool {
    let color = if is_error { rgb(0xff9a9f) } else { IVORY };
    let at = pos2(screen.center().x, screen.bottom() - PILL_HEIGHT - 30.0);
    let area = egui::Area::new(Id::unique("toast")).order(egui::Order::Foreground).fixed_pos(at).pivot(Align2::CENTER_BOTTOM);
    let shown = area.show(ui.ctx(), |ui| {
        let galley = shell::one_line(ui, text, shell::label(14.0), color, screen.width() - 90.0);
        let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(58.0, 18.0), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
        let painter = ui.painter();
        let radius = (rect.height() / 2.0) as u8;
        shell::glow(painter, rect.translate(vec2(0.0, 3.0)), radius, Color32::from_black_alpha(170), 14.0);
        painter.rect_filled(rect, radius, rgb(0x322c2a));
        painter.rect_stroke(rect, radius, Stroke::new(1.0, if is_error { rgb(0x8a3238) } else { rgb(0x544b47) }), StrokeKind::Inside);
        painter.circle_filled(rect.left_center() + vec2(19.0, 0.0), 4.0, if is_error { rgb(0xe05563) } else { OK });
        painter.galley(rect.left_center() + vec2(34.0, -galley.size().y / 2.0), galley, color);
        response.on_hover_text(text).clicked()
    });
    shown.inner
}

// The approval bar

/// Whether the slide asks the user for something.
pub fn has_dock(session: &Session) -> bool {
    session.current().is_some_and(|c| !c.artifact.actions.is_empty())
}

/// The approval bar: who asks, what is at stake, and the answers.
pub fn dock(ui: &mut Ui, session: &Session, intents: &mut Vec<Intent>) {
    const GAP: f32 = 10.0;
    let Some(current) = session.current() else { return };
    let artifact = &current.artifact;
    // The first plain reply is the main thing to do; it goes last, where the
    // hand expects it. Destructive ones stand apart, never hit by habit.
    let primary = artifact.actions.iter().position(|a| a.kind == "respond" && !a.danger);
    let indices = || 0..artifact.actions.len();
    let dangerous: Vec<usize> = indices().filter(|&i| artifact.actions[i].danger).collect();
    let others: Vec<usize> = indices().filter(|&i| !artifact.actions[i].danger && Some(i) != primary).collect();
    let text = |i: usize| {
        let action = &artifact.actions[i];
        let chosen = artifact.response.as_deref() == Some(action.id.as_str());
        format!("{}{}", if chosen { "✔  " } else { "" }, action.label)
    };
    let mut buttons = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        let mut button = |ui: &mut Ui, index: usize, face: Face| {
            if shell::key(ui, &text(index), face).on_hover_text(format!("Tecla {}", index + 1)).clicked() {
                intents.push(Intent::Action(index));
            }
        };
        for &index in &dangerous {
            button(ui, index, Face::Danger);
        }
        if !dangerous.is_empty() && artifact.actions.len() > dangerous.len() {
            let (gap, _) = ui.allocate_exact_size(vec2(9.0, 38.0), Sense::hover());
            ui.painter().vline(gap.center().x, gap.y_range().shrink(6.0), Stroke::new(1.0, shell::EDGE));
        }
        for &index in &others {
            button(ui, index, Face::Plain);
        }
        if let Some(index) = primary {
            button(ui, index, Face::Main);
        }
    };
    let width: f32 = indices().map(|i| shell::key_width(ui, &text(i)) + GAP).sum::<f32>() + 9.0 + GAP;
    let side_by_side = width + 330.0 <= ui.available_width();
    if side_by_side {
        let room = ui.available_width() - width;
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(room, 42.0), Layout::left_to_right(Align::Center), |ui| stakes(ui, artifact));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.allocate_ui_with_layout(vec2(width, 42.0), Layout::left_to_right(Align::Center), |ui| buttons(ui));
            });
        });
    } else {
        ui.horizontal(|ui| stakes(ui, artifact));
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| buttons(ui));
    }
}

/// Who is waiting and what is at stake.
fn stakes(ui: &mut Ui, artifact: &Artifact) {
    let waiting = session::is_waiting(artifact.actions.len(), artifact.response.as_deref());
    let (rect, _) = ui.allocate_exact_size(vec2(38.0, 40.0), Sense::hover());
    icons::paint(ui.painter(), "spark", rect.center(), 25.0, if waiting { ORANGE } else { DIM });
    let answer = artifact.actions.iter().find(|a| artifact.response.as_deref() == Some(a.id.as_str()));
    let (text, color) = match answer {
        _ if waiting => (format!("{} espera tu decisión", session::agent(artifact)), IVORY),
        Some(action) => (format!("Respondiste «{}»", action.label), DIM),
        None => ("Ya respondiste".to_string(), DIM),
    };
    let chips = [
        artifact.risk.map(|risk| {
            let text = match risk {
                Risk::Low => "Riesgo bajo",
                Risk::Medium => "Riesgo medio",
                Risk::High => "Riesgo alto",
            };
            (text, theme::risk_color(risk))
        }),
        artifact.reversible.map(|reversible| match reversible {
            true => ("Se puede deshacer", theme::level_color(Level::Success)),
            false => ("No se puede deshacer", theme::level_color(Level::Error)),
        }),
    ];
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
        let line = Label::new(RichText::new(text).font(shell::label(15.0)).color(color)).truncate();
        if chips.iter().all(Option::is_none) {
            ui.add_space(10.0);
            ui.add(line);
            return;
        }
        ui.add(line);
        ui.horizontal(|ui| {
            for (text, color) in chips.into_iter().flatten() {
                theme::chip(ui, text, color);
            }
        });
    });
}

/// Distinct agents, in order of first appearance.
pub fn agents(metas: &[ArtifactMeta]) -> Vec<String> {
    let mut agents: Vec<String> = Vec::new();
    for agent in metas.iter().filter_map(|m| m.agent_id.as_ref()) {
        if !agents.contains(agent) {
            agents.push(agent.clone());
        }
    }
    agents
}

/// The command palette's state while it is open.
#[derive(Default)]
pub struct Palette {
    query: String,
    selected: usize,
}

/// Something the palette can do.
struct Entry {
    label: String,
    detail: String,
    intent: Intent,
}

fn entries(session: &Session, view: &ListView) -> Vec<Entry> {
    let entry = |label: String, detail: &str, intent| Entry { label, detail: detail.to_string(), intent };
    let mut out = Vec::new();
    if let Some(current) = session.current() {
        for (index, action) in current.artifact.actions.iter().enumerate() {
            let detail = format!("Acción · {}{}", index + 1, if action.danger { " · destructiva" } else { "" });
            out.push(Entry { label: format!("▶  {}", action.label), detail, intent: Intent::Action(index) });
        }
        if let Some(text) = copy_text(session) {
            out.push(entry("Copiar el contenido".into(), "C", Intent::Copy(text)));
        }
        if share::is_shareable(&current.artifact.kind) {
            out.push(entry("Descargar…".into(), "G", Intent::Download));
            out.push(entry("Abrir a pantalla completa".into(), "F", Intent::Present));
            out.push(entry("Compartir como página web…".into(), "S", Intent::Share));
        }
        out.push(entry("Eliminar esta proyección…".into(), "D", Intent::Dismiss));
    }
    let label = if view.hidden { "Mostrar la lista" } else { "Ocultar la lista" };
    out.push(entry(label.into(), "H", Intent::ToggleList));
    let label = if view.compact { "Lista con detalles" } else { "Lista compacta" };
    out.push(entry(label.into(), "M", Intent::ToggleCompact));
    let metas = session.repo().metas();
    if view.filter.is_some() {
        out.push(entry("Mostrar todos los agentes".into(), "Filtro", Intent::Filter(None)));
    }
    for agent in agents(metas) {
        if view.filter.as_deref() != Some(agent.as_str()) {
            out.push(entry(format!("Solo {agent}"), "Filtro", Intent::Filter(Some(agent))));
        }
    }
    for (index, meta) in metas.iter().enumerate().rev() {
        let waiting = session::is_waiting(meta.actions, meta.response.as_deref());
        let detail = [Some(kind_name(&meta.kind).to_string()), meta.agent_id.clone(), when(&meta.created_at)]
            .into_iter()
            .flatten()
            .chain(waiting.then(|| "espera tu respuesta".to_string()))
            .collect::<Vec<_>>()
            .join(" · ");
        out.push(Entry { label: meta.title.clone(), detail, intent: Intent::Select(index) });
    }
    out.push(entry("Nueva proyección…".into(), "N", Intent::New));
    out.push(entry("Cerrar la ventana".into(), "Esc", Intent::Close));
    out
}

/// Every word of the query has to appear in the label or the detail.
fn matches(query: &str, entry: &Entry) -> bool {
    let haystack = format!("{} {}", entry.label, entry.detail).to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| haystack.contains(word))
}

/// Draw the palette. Returns false once it should close.
pub fn palette(
    ctx: &egui::Context,
    state: &mut Palette,
    session: &Session,
    view: &ListView,
    intents: &mut Vec<Intent>,
) -> bool {
    let found: Vec<Entry> = entries(session, view).into_iter().filter(|e| matches(&state.query, e)).collect();
    let (escape, enter, up, down) = ctx.input_mut(|input| {
        (
            input.consume_key(Modifiers::NONE, Key::Escape),
            input.consume_key(Modifiers::NONE, Key::Enter),
            input.consume_key(Modifiers::NONE, Key::ArrowUp),
            input.consume_key(Modifiers::NONE, Key::ArrowDown),
        )
    });
    if escape {
        return false;
    }
    if !found.is_empty() {
        if up {
            state.selected = (state.selected + found.len() - 1) % found.len();
        }
        if down {
            state.selected = (state.selected + 1) % found.len();
        }
    }
    state.selected = state.selected.min(found.len().saturating_sub(1));
    let mut chosen = enter.then_some(state.selected).filter(|_| !found.is_empty());

    let response = egui::Modal::new(egui::Id::unique("palette")).show(ctx, |ui| {
        ui.set_width(460.0);
        let edit = ui.add(
            TextEdit::singleline(&mut state.query)
                .hint_text("Escribe una acción o el título de una proyección…")
                .desired_width(f32::INFINITY)
                .font(TextStyle::Body),
        );
        edit.request_focus();
        if edit.changed() {
            state.selected = 0;
        }
        ui.add_space(6.0);
        if found.is_empty() {
            ui.label(RichText::new("No hay resultados.").weak());
        }
        ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
            for (i, entry) in found.iter().enumerate() {
                let on = i == state.selected;
                let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &entry.label));
                let visuals = ui.visuals();
                let (fill, text) = if on {
                    (visuals.selection.bg_fill, Color32::WHITE)
                } else if row.hovered() {
                    (visuals.widgets.hovered.bg_fill, visuals.widgets.active.fg_stroke.color)
                } else {
                    (Color32::TRANSPARENT, visuals.widgets.active.fg_stroke.color)
                };
                let weak = if on { Color32::WHITE.gamma_multiply(0.75) } else { visuals.weak_text_color() };
                let painter = ui.painter().clone();
                painter.rect_filled(rect, theme::RADIUS, fill);
                let single = |text: &str, style: TextStyle, color: Color32, max: f32| {
                    let mut job = LayoutJob::simple_singleline(text.to_string(), style.resolve(ui.style()), color);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(max);
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let detail = single(&entry.detail, TextStyle::Small, weak, 170.0);
                let label = single(&entry.label, TextStyle::Body, text, rect.width() - detail.size().x - 40.0);
                painter.galley(pos2(rect.left() + 12.0, rect.center().y - label.size().y / 2.0), label, text);
                let at = pos2(rect.right() - 12.0 - detail.size().x, rect.center().y - detail.size().y / 2.0);
                painter.galley(at, detail, weak);
                if on && (up || down) {
                    row.scroll_to_me(None);
                }
                if row.clicked() {
                    chosen = Some(i);
                }
            }
        });
        ui.add_space(4.0);
        ui.label(RichText::new("↑↓ moverse   ⏎ elegir   Esc cerrar").small().weak());
    });
    if let Some(i) = chosen {
        intents.push(found[i].intent.clone());
        return false;
    }
    !response.should_close()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_has_to_match() {
        let entry = Entry { label: "▦  Expo QR".into(), detail: "qr · claude · 2m".into(), intent: Intent::Close };
        assert!(matches("", &entry));
        assert!(matches("expo claude", &entry));
        assert!(matches("QR", &entry));
        assert!(!matches("expo codex", &entry));
    }

    #[test]
    fn times_read_like_a_calendar() {
        let at = |s: &str| time::parse_rfc3339(s).unwrap();
        let now = at("2026-12-16T15:00:00Z");
        for (then, text) in [
            ("2026-12-16T14:14:00Z", "Hoy • 2:14 PM"),
            ("2026-12-16T00:05:00Z", "Hoy • 12:05 AM"),
            ("2026-12-15T12:32:00Z", "Ayer • 12:32 PM"),
            ("2026-12-14T21:27:00Z", "Dic 14 • 9:27 PM"),
            ("2025-01-02T21:27:00Z", "Ene 2, 2025"),
            // Another computer's clock may be ahead.
            ("2026-12-17T01:00:00Z", "Hoy • 1:00 AM"),
        ] {
            assert_eq!(moment(now, at(then)), text);
        }
    }

    #[test]
    fn every_type_has_a_name_people_understand() {
        for kind in crate::protocol::artifact::ARTIFACT_TYPES {
            assert!(kind_name(kind).starts_with(char::is_uppercase), "{kind}");
        }
    }
}
