//! Everything around the slide: header, approval bar, history and the
//! command palette.

use eframe::egui::{
    self, Align, Button, Color32, Key, Label, Layout, Modifiers, RichText, ScrollArea, Sense, Stroke, TextEdit,
    TextStyle, Ui, pos2, text::LayoutJob, vec2,
};

use super::{
    Intent, ListView,
    session::{self, Current, Session},
    theme::{self, Step},
};
use crate::{protocol::ArtifactMeta, renderer::type_icon, time};

pub fn copy_text(session: &Session) -> Option<String> {
    session.current()?.content.as_ref().ok()?.copy_text()
}

fn age(created_at: &str) -> Option<String> {
    time::parse_rfc3339(created_at).map(|t| time::age(time::now_unix(), t))
}

/// Draw a round dot in the agent's colour, as wide as a small glyph.
fn agent_dot(ui: &mut Ui, agent: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, theme::agent_color(agent));
}

pub fn header(ui: &mut Ui, session: &Session, history_open: bool, intents: &mut Vec<Intent>) {
    let metas = session.repo().metas();
    ui.horizontal(|ui| {
        if let Some(Current { artifact, .. }) = session.current() {
            let kind = format!("{}  {}", type_icon(&artifact.kind), artifact.kind.to_uppercase());
            theme::chip(ui, &kind, theme::kind_color(&artifact.kind));
            if let Some(agent) = &artifact.agent_id {
                ui.add_space(4.0);
                agent_dot(ui, agent);
                ui.label(RichText::new(agent).small());
            }
            let info = [artifact.project_id.clone(), artifact.status.clone(), age(&artifact.created_at)]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("  ·  ");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let palette = Button::new(RichText::new("🔍").small()).frame_when_inactive(false);
                if ui.add(palette).on_hover_text("Command palette (Ctrl+K)").clicked() {
                    intents.push(Intent::OpenPalette);
                }
                if metas.len() > 1 {
                    history_toggle(ui, session, history_open, intents);
                }
                ui.add(Label::new(RichText::new(info).small().weak()).truncate());
            });
        }
    });
    if let Some(Current { artifact, .. }) = session.current() {
        ui.add_space(2.0);
        let title = RichText::new(&artifact.title).heading().strong().color(ui.visuals().widgets.active.fg_stroke.color);
        ui.add(Label::new(title).truncate());
        if let Some(description) = &artifact.description {
            ui.add(Label::new(RichText::new(description).weak()).truncate());
        }
    }
}

fn history_toggle(ui: &mut Ui, session: &Session, open: bool, intents: &mut Vec<Intent>) {
    let metas = session.repo().metas();
    // Draw attention to unanswered slides that are not on screen.
    let waiting = metas
        .iter()
        .enumerate()
        .filter(|(i, m)| Some(*i) != session.selected_index() && session::is_waiting(m.actions, m.response.as_deref()))
        .count();
    let mut label = RichText::new(format!("☰  {}", metas.len())).small();
    // While the history is open its own "waiting" section says it, and
    // warning text would be unreadable on the selected button.
    if waiting > 0 && !open {
        label =RichText::new(format!("☰  {}  ·  {waiting} waiting", metas.len())).small().color(ui.visuals().warn_fg_color);
    }
    let hint = if waiting > 0 { "History (H) · some are waiting for your reply" } else { "History (H)" };
    if ui.add(Button::selectable(open, label)).on_hover_text(hint).clicked() {
        intents.push(Intent::ToggleHistory);
    }
}

/// The approval bar: what the agent asks, what is at stake, and the buttons.
pub fn footer(ui: &mut Ui, session: &Session, intents: &mut Vec<Intent>) {
    if let Some((text, is_error)) = &session.status {
        let color = if *is_error { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() };
        ui.add(Label::new(RichText::new(text).small().color(color)).truncate());
    }
    if let Some(current) = session.current() {
        stakes(ui, current);
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(current) = session.current() {
            let artifact = &current.artifact;
            // The first plain reply is the main thing to do.
            let primary = artifact.actions.iter().position(|a| a.kind == "respond" && !a.danger);
            let button = |ui: &mut Ui, index: usize, fill: Option<Color32>| {
                let action = &artifact.actions[index];
                let chosen = artifact.response.as_deref() == Some(action.id.as_str());
                let mark = if chosen { "✔  " } else { "" };
                let mut text = RichText::new(format!("{mark}{}", action.label)).strong();
                let mut button = Button::new(text.clone()).min_size(vec2(104.0, 34.0));
                if let Some(fill) = fill {
                    text = text.color(Color32::WHITE);
                    button = Button::new(text).min_size(vec2(104.0, 34.0)).fill(fill);
                }
                ui.add(button).on_hover_text(format!("Shortcut: {}", index + 1)).clicked()
            };
            for index in (0..artifact.actions.len()).filter(|&i| !artifact.actions[i].danger) {
                let fill = (primary == Some(index)).then(|| ui.visuals().selection.bg_fill);
                if button(ui, index, fill) {
                    intents.push(Intent::Action(index));
                }
            }
            // Destructive actions stand apart, so they are never hit by habit.
            let dangerous: Vec<usize> = (0..artifact.actions.len()).filter(|&i| artifact.actions[i].danger).collect();
            if !dangerous.is_empty() {
                ui.add_space(14.0);
                ui.separator();
                ui.add_space(6.0);
                let red = theme::step(theme::level_color(crate::protocol::Level::Error), ui.visuals().dark_mode, Step::Solid);
                for index in dangerous {
                    if button(ui, index, Some(red)) {
                        intents.push(Intent::Action(index));
                    }
                }
            }
        }
        // Secondary tools stay quiet until hovered.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if session.current().is_none() {
                return;
            }
            let quiet = |label: &str| {
                Button::new(RichText::new(label).weak())
                    .frame_when_inactive(false)
                    .min_size(vec2(0.0, 34.0))
            };
            if ui.add(quiet("Delete")).on_hover_text("D").clicked() {
                intents.push(Intent::Dismiss);
            }
            if let Some(text) = copy_text(session)
                && ui.add(quiet("Copy")).on_hover_text("C").clicked()
            {
                intents.push(Intent::Copy(text));
            }
        });
    });
}

/// Who is waiting and what is at stake, above the buttons.
fn stakes(ui: &mut Ui, current: &Current) {
    let artifact = &current.artifact;
    if artifact.actions.is_empty() {
        return;
    }
    let waiting = session::is_waiting(artifact.actions.len(), artifact.response.as_deref());
    if !waiting && artifact.risk.is_none() && artifact.reversible.is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if waiting {
            theme::chip(ui, "⏳  WAITING FOR YOU", theme::level_color(crate::protocol::Level::Warning));
            if let Some(agent) = &artifact.agent_id {
                ui.label(RichText::new(format!("{agent} needs your decision")).small().weak());
            }
        }
        if let Some(risk) = artifact.risk {
            let label = match risk {
                crate::protocol::Risk::Low => "RISK · LOW",
                crate::protocol::Risk::Medium => "RISK · MEDIUM",
                crate::protocol::Risk::High => "RISK · HIGH",
            };
            theme::chip(ui, label, theme::risk_color(risk));
        }
        match artifact.reversible {
            Some(true) => {
                theme::chip(ui, "↺  REVERSIBLE", theme::level_color(crate::protocol::Level::Success));
            }
            Some(false) => {
                theme::chip(ui, "⚠  CANNOT BE UNDONE", theme::level_color(crate::protocol::Level::Error));
            }
            None => {}
        }
    });
    ui.add_space(4.0);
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

pub fn history(ui: &mut Ui, session: &Session, view: &ListView, intents: &mut Vec<Intent>) {
    let metas = session.repo().metas();
    let agents = agents(metas);
    if agents.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            ui.spacing_mut().button_padding = vec2(8.0, 3.0);
            if ui.add(Button::selectable(view.filter.is_none(), RichText::new("All").small())).clicked() {
                intents.push(Intent::Filter(None));
            }
            for agent in &agents {
                let on = view.filter.as_deref() == Some(agent.as_str());
                let label = RichText::new(format!("● {agent}")).small().color(theme::agent_color(agent));
                if ui.add(Button::selectable(on, label)).clicked() {
                    intents.push(Intent::Filter(if on { None } else { Some(agent.clone()) }));
                }
            }
        });
        ui.add_space(6.0);
    }

    let shown = |m: &ArtifactMeta| view.filter.is_none() || m.agent_id.as_deref() == view.filter.as_deref();
    // Newest first; slides waiting for a reply are pinned on top.
    let (waiting, rest): (Vec<usize>, Vec<usize>) = (0..metas.len())
        .rev()
        .filter(|&i| shown(&metas[i]))
        .partition(|&i| session::is_waiting(metas[i].actions, metas[i].response.as_deref()));
    let selected = session.selected_index();
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        if !waiting.is_empty() {
            section(ui, &format!("WAITING  ·  {}", waiting.len()), Some(ui.visuals().warn_fg_color));
            for &index in &waiting {
                block(ui, &metas[index], index, selected == Some(index), true, view.compact, intents);
            }
            ui.add_space(10.0);
        }
        section(ui, &format!("HISTORY  ·  {}", rest.len()), None);
        for &index in &rest {
            block(ui, &metas[index], index, selected == Some(index), false, view.compact, intents);
        }
    });
}

fn section(ui: &mut Ui, text: &str, color: Option<Color32>) {
    let mut text = RichText::new(text).small().strong();
    text = match color {
        Some(c) => text.color(c),
        None => text.weak(),
    };
    ui.label(text);
    ui.add_space(2.0);
}

/// One slide in the history: a coloured edge for its type, its title, and
/// (unless compact) who sent it and when.
fn block(ui: &mut Ui, meta: &ArtifactMeta, index: usize, selected: bool, waiting: bool, compact: bool, intents: &mut Vec<Intent>) {
    let height = if compact { 30.0 } else { 48.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let visuals = ui.visuals().clone();
    let dark = visuals.dark_mode;
    let edge = if waiting { theme::level_color(crate::protocol::Level::Warning) } else { theme::kind_color(&meta.kind) };
    let fill = if selected {
        theme::step(theme::kind_color("chart"), dark, Step::Component)
    } else if response.hovered() {
        visuals.widgets.hovered.bg_fill
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter().clone();
    painter.rect_filled(rect, theme::RADIUS, fill);
    let stripe = egui::Rect::from_min_size(rect.min + vec2(0.0, 6.0), vec2(3.0, rect.height() - 12.0));
    painter.rect_filled(stripe, 2.0, theme::step(edge, dark, Step::Solid));

    let left = rect.left() + 12.0;
    let width = rect.width() - 22.0;
    let strong = visuals.widgets.active.fg_stroke.color;
    let line = |text: String, style: TextStyle, color: Color32, max: f32| {
        let mut job = LayoutJob::simple_singleline(text, style.resolve(ui.style()), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(max);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let title = line(format!("{}  {}", type_icon(&meta.kind), meta.title), TextStyle::Body, strong, width - 14.0);
    if compact {
        painter.galley(pos2(left, rect.center().y - title.size().y / 2.0), title, strong);
    } else {
        painter.galley(pos2(left, rect.top() + 6.0), title, strong);
        let mut x = left;
        let y = rect.top() + 29.0;
        if let Some(agent) = &meta.agent_id {
            painter.circle_filled(pos2(x + 4.0, y + 7.0), 3.5, theme::agent_color(agent));
            x += 13.0;
        }
        let detail = [meta.agent_id.clone(), meta.status.clone(), age(&meta.created_at)]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let weak = visuals.weak_text_color();
        painter.galley(pos2(x, y), line(detail, TextStyle::Small, weak, rect.right() - x - 10.0), weak);
    }
    if waiting {
        let dot = pos2(rect.right() - 10.0, rect.top() + if compact { rect.height() / 2.0 } else { 15.0 });
        painter.circle_filled(dot, 4.0, visuals.warn_fg_color);
    }
    if selected {
        painter.rect_stroke(rect, theme::RADIUS, Stroke::new(1.0, visuals.selection.bg_fill), egui::StrokeKind::Inside);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &meta.title));

    if response.clicked() {
        intents.push(Intent::Select(index));
    }
    response.context_menu(|ui| {
        if ui.button("Show").clicked() {
            intents.push(Intent::Select(index));
        }
        if ui.button("Delete…").clicked() {
            intents.push(Intent::Select(index));
            intents.push(Intent::Dismiss);
        }
    });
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

fn entries(session: &Session, view: &ListView, history_open: bool) -> Vec<Entry> {
    let entry = |label: String, detail: &str, intent| Entry { label, detail: detail.to_string(), intent };
    let mut out = Vec::new();
    if let Some(current) = session.current() {
        for (index, action) in current.artifact.actions.iter().enumerate() {
            let detail = format!("Action · {}{}", index + 1, if action.danger { " · destructive" } else { "" });
            out.push(Entry { label: format!("▶  {}", action.label), detail, intent: Intent::Action(index) });
        }
        if let Some(text) = copy_text(session) {
            out.push(entry("Copy content".into(), "C", Intent::Copy(text)));
        }
        out.push(entry("Delete this slide".into(), "D", Intent::Dismiss));
    }
    if session.repo().metas().len() > 1 {
        let label = if history_open { "Hide history" } else { "Show history" };
        out.push(entry(label.into(), "H", Intent::ToggleHistory));
    }
    let label = if view.compact { "Comfortable history" } else { "Compact history" };
    out.push(entry(label.into(), "M", Intent::ToggleCompact));
    let metas = session.repo().metas();
    if view.filter.is_some() {
        out.push(entry("Show every agent".into(), "Filter", Intent::Filter(None)));
    }
    for agent in agents(metas) {
        if view.filter.as_deref() != Some(agent.as_str()) {
            out.push(entry(format!("Only {agent}"), "Filter", Intent::Filter(Some(agent))));
        }
    }
    for (index, meta) in metas.iter().enumerate().rev() {
        let waiting = session::is_waiting(meta.actions, meta.response.as_deref());
        let detail = [Some(meta.kind.clone()), meta.agent_id.clone(), age(&meta.created_at)]
            .into_iter()
            .flatten()
            .chain(waiting.then(|| "waiting".to_string()))
            .collect::<Vec<_>>()
            .join(" · ");
        out.push(Entry { label: format!("{}  {}", type_icon(&meta.kind), meta.title), detail, intent: Intent::Select(index) });
    }
    out.push(entry("Close window".into(), "Esc", Intent::Close));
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
    history_open: bool,
    intents: &mut Vec<Intent>,
) -> bool {
    let found: Vec<Entry> = entries(session, view, history_open).into_iter().filter(|e| matches(&state.query, e)).collect();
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
                .hint_text("Type a command or a slide title…")
                .desired_width(f32::INFINITY)
                .font(TextStyle::Body),
        );
        edit.request_focus();
        if edit.changed() {
            state.selected = 0;
        }
        ui.add_space(6.0);
        if found.is_empty() {
            ui.label(RichText::new("Nothing matches.").weak());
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
        ui.label(RichText::new("↑↓ move   ⏎ run   Esc close").small().weak());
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
}
