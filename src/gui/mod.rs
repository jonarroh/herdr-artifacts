//! The native window: a real OS window that floats above the terminal, with
//! the operating system's own dialogs for confirmations.
//!
//! The window owns the IPC socket exactly like the terminal viewer does, so
//! agents publish to it without knowing which kind of viewer is running.

mod chrome;
mod files;
mod icons;
pub mod launch;
pub mod media;
pub mod session;
mod shell;
pub(crate) mod theme;
pub mod view;

use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, FontData, FontFamily, FontTweak, Key, Margin, Modifiers, Rect, RichText, UiBuilder, ViewportCommand,
    epaint::text::VariationCoords, pos2, vec2,
};
use rfd::{AsyncFileDialog, AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};

use crate::{
    config::Config,
    error::{Error, Result},
    interaction::actions,
    protocol::{Artifact, ArtifactInput, Content, Request, Response, artifact::file_sources},
    share,
    storage::{self, Repository},
    transport::ipc::{self, IpcRequest},
};
use session::{Ask, Effect, Session};

const TITLE: &str = "Proyector";
/// The window keeps its size whatever it shows, like the player it imitates:
/// a list that moved under the mouse on every click would be unusable.
const SIZE: [f32; 2] = [1115.0, 660.0];
const MIN_SIZE: [f32; 2] = [780.0, 500.0];
const LIST_WIDTH: f32 = 218.0;
/// Below this width the slide needs the list's space more than the list does.
const ROOM_FOR_LIST: f32 = 680.0;
/// How long the result of an action stays on screen; errors wait for a click.
const TOAST: Duration = Duration::from_secs(6);

/// Show the native window until the user closes it. Returns immediately when
/// another window is already open (it is brought to the front instead).
pub fn run(cfg: Config) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    if let Err(e) = ipc::spawn_server(&cfg, tx) {
        return match launch::raise(&cfg, None)? {
            launch::Raised::Window => Ok(()),
            launch::Raised::Terminal => Err(Error::invalid(launch::TERMINAL_VIEWER_OPEN)),
            launch::Raised::Nothing => Err(e),
        };
    }
    let repo = Repository::open(cfg.clone())?;
    let session = Session::new(repo, cfg);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_app_id("proyector")
            .with_icon(icons::app())
            .with_inner_size(SIZE)
            .with_min_inner_size(MIN_SIZE)
            // The casing draws its own edges, corners and window buttons.
            .with_decorations(false)
            .with_transparent(true)
            // A modal has to be visible: it floats above the terminal.
            .with_always_on_top()
            .with_active(true),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            system_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx);
            let requests = wake_on_request(rx, cc.egui_ctx.clone());
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Focus);
            Ok(Box::new(Window {
                session,
                requests,
                dialog: None,
                job: None,
                cache: Default::default(),
                title: String::new(),
                list: ListView::default(),
                presenting: false,
                palette: None,
                toast: None,
                settling: Settling::default(),
            }))
        }),
    )
    .map_err(|e| Error::Io(format!("could not open the native window: {e}")))
}

/// The window only repaints when asked, so each request has to wake it.
fn wake_on_request(rx: Receiver<IpcRequest>, ctx: egui::Context) -> Receiver<IpcRequest> {
    let (tx, forwarded) = mpsc::channel();
    thread::spawn(move || {
        for request in rx {
            if tx.send(request).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
    forwarded
}

/// Use the platform's UI fonts when they are where Windows keeps them.
fn system_fonts(ctx: &egui::Context) {
    let label = || FontFamily::Name(theme::LABEL.into());
    let mut fonts = egui::FontDefinitions::default();
    let folder = std::env::var_os("WINDIR").map(|w| PathBuf::from(w).join("Fonts"));
    let mut add = |file: &str, tweak: FontTweak, families: &[FontFamily], first: bool| {
        let Some(bytes) = folder.as_ref().and_then(|f| std::fs::read(f.join(file)).ok()) else { return };
        fonts.font_data.insert(file.to_string(), FontData::from_owned(bytes).tweak(tweak).into());
        for family in families {
            // The built-in fonts still provide missing symbols.
            let list = fonts.families.entry(family.clone()).or_default();
            list.insert(if first { 0 } else { list.len() }, file.to_string());
        }
    };
    add("segoeui.ttf", FontTweak::default(), &[FontFamily::Proportional], true);
    // Consolas sits high in its line; bring `code` down to the baseline of
    // the text around it.
    let lower = FontTweak { y_offset_factor: 0.2, ..Default::default() };
    add("consola.ttf", lower, &[FontFamily::Monospace], true);
    // Last resort for the marks and icons the other fonts lack.
    add("seguisym.ttf", FontTweak::default(), &[FontFamily::Proportional, FontFamily::Monospace], false);
    // The lettering on the case is narrower and lighter than running text,
    // and this font also sits high in its line.
    let coords = VariationCoords::new([(b"wdth", 89.0), (b"wght", 340.0)]);
    let narrow = FontTweak { coords, y_offset_factor: 0.12, ..Default::default() };
    add("bahnschrift.ttf", narrow, &[label()], true);
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.entry(label()).or_default().extend(fallback);
    ctx.set_fonts(fonts);
}

/// A native confirmation dialog that is currently open.
struct Dialog {
    ask: Ask,
    answer: Receiver<bool>,
}

/// Open the operating system's yes/no dialog, owned by the window. It runs off
/// the UI thread so agents can keep publishing while it is open.
fn open_dialog(ask: Ask, frame: &eframe::Frame, ctx: egui::Context) -> Dialog {
    let future = AsyncMessageDialog::new()
        .set_parent(frame)
        .set_level(if ask.danger { MessageLevel::Error } else { MessageLevel::Warning })
        .set_title(TITLE)
        .set_description(&ask.question)
        .set_buttons(MessageButtons::YesNo)
        .show();
    let (tx, answer) = mpsc::channel();
    thread::spawn(move || {
        let yes = pollster::block_on(future) == MessageDialogResult::Yes;
        let _ = tx.send(yes);
        ctx.request_repaint();
    });
    Dialog { ask, answer }
}

/// How something that began with a file dialog ended.
enum Done {
    Cancelled,
    /// What to tell the user, and whether it is an error.
    Told(String, bool),
    /// Files are in the store, ready to be published.
    Opened(Vec<Result<ArtifactInput>>),
}

/// Wait for a file dialog off the UI thread, then do the rest there too:
/// copying a video takes a while, and agents keep publishing meanwhile.
fn after_dialog<T: Send + 'static>(
    dialog: impl Future<Output = Option<T>> + Send + 'static,
    ctx: egui::Context,
    work: impl FnOnce(T) -> Done + Send + 'static,
) -> Receiver<Done> {
    let (tx, done) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(pollster::block_on(dialog).map_or(Done::Cancelled, work));
        ctx.request_repaint();
    });
    done
}

/// The dialog leaves the ending out when the user types a bare name.
fn with_extension(mut path: PathBuf, extension: &str) -> PathBuf {
    if path.extension().is_none() {
        path.set_extension(extension);
    }
    path
}

/// Ask where to save the page with the operating system's own dialog, write
/// it and show it in its folder, ready to be sent. Nothing is uploaded. The
/// artifact is the one the user was looking at, even if it changes meanwhile.
fn share_page(artifact: Artifact, cfg: Config, frame: &eframe::Frame, ctx: egui::Context) -> Receiver<Done> {
    let dialog = AsyncFileDialog::new()
        .set_parent(frame)
        .set_title("Compartir como página web")
        .set_file_name(share::file_name(&artifact))
        .add_filter("Página web", &["html"])
        .save_file();
    after_dialog(dialog, ctx, move |file| {
        match share::export(&cfg, &artifact, &with_extension(file.path().to_path_buf(), "html")) {
            Ok(shared) => {
                // Only a convenience: the message says where it is anyway.
                let _ = actions::reveal_file(&shared.path);
                let saved = format!("Guardado en {} ({})", shared.path.display(), share::size_label(shared.bytes));
                Done::Told(std::iter::once(saved).chain(shared.warnings).collect::<Vec<_>>().join(" · "), false)
            }
            Err(e) => Done::Told(e.to_string(), true),
        }
    })
}

/// Save what is on screen as a file of its own type.
fn save_file(download: files::Download, frame: &eframe::Frame, ctx: egui::Context) -> Receiver<Done> {
    let extension = download.extension();
    let dialog = AsyncFileDialog::new()
        .set_parent(frame)
        .set_title("Descargar")
        .set_file_name(&download.name)
        .add_filter(format!("Archivo {}", extension.to_uppercase()), &[&extension])
        .save_file();
    after_dialog(dialog, ctx, move |file| {
        let path = with_extension(file.path().to_path_buf(), &extension);
        match download.save(&path) {
            Ok(()) => Done::Told(format!("Guardado en {}", path.display()), false),
            Err(e) => Done::Told(e.to_string(), true),
        }
    })
}

/// Let the user choose files of their own to project.
fn open_files(cfg: Config, frame: &eframe::Frame, ctx: egui::Context) -> Receiver<Done> {
    let dialog = AsyncFileDialog::new().set_parent(frame).set_title("Nueva proyección").pick_files();
    after_dialog(dialog, ctx, move |picked| {
        Done::Opened(files::open(&cfg, picked.iter().map(|f| f.path().to_path_buf()).collect()))
    })
}

/// What the user asked for during one frame.
#[derive(Clone)]
enum Intent {
    Select(usize),
    Move(isize),
    Action(usize),
    Dismiss,
    Copy(String),
    /// Save the slide as a web page for someone without Proyector.
    Share,
    /// Save the slide's contents as a file.
    Download,
    /// Show files of the user's own.
    New,
    /// Show the slide alone, on the whole monitor, or go back.
    Present,
    /// Another picture of the gallery.
    Turn(isize),
    ToggleList,
    ToggleCompact,
    /// Show only one agent's slides, or every agent's.
    Filter(Option<String>),
    OpenPalette,
    Close,
    /// Store the typed secret in the Credential Manager.
    SaveSecret,
    /// The user will not share the secret.
    DeclineSecret,
}

/// How the list of slides is shown.
#[derive(Default)]
pub struct ListView {
    pub hidden: bool,
    /// One line per slide instead of two.
    pub compact: bool,
    /// Only this agent's slides.
    pub filter: Option<String>,
}

/// Keeps what the user was typing elsewhere from becoming commands here. The
/// window comes to the front by itself when an agent shows something, and a
/// stray `1` must not approve it: keys count after a pause, or a click.
#[derive(Default)]
struct Settling {
    focused: bool,
    /// The last key since the window took the focus, in seconds.
    last_key: Option<f64>,
}

impl Settling {
    const PAUSE: f64 = 1.5;

    /// Whether keys are commands in this frame.
    fn settled(&mut self, focused: bool, typed: bool, clicked: bool, now: f64) -> bool {
        if focused && !self.focused {
            self.last_key = Some(now);
        }
        self.focused = focused;
        match self.last_key {
            Some(last) if !clicked && now - last < Self::PAUSE => {
                if typed {
                    self.last_key = Some(now);
                }
                false
            }
            _ => {
                self.last_key = None;
                true
            }
        }
    }
}

struct Window {
    session: Session,
    requests: Receiver<IpcRequest>,
    dialog: Option<Dialog>,
    /// A file being saved or opened: its dialog may still be open.
    job: Option<Receiver<Done>>,
    cache: view::Cache,
    title: String,
    list: ListView,
    /// The slide is alone on the whole monitor.
    presenting: bool,
    palette: Option<chrome::Palette>,
    /// The message on screen, and since when.
    toast: Option<(String, Instant)>,
    settling: Settling,
}

impl Window {
    fn finish(&mut self, done: Done) {
        match done {
            Done::Cancelled => {}
            Done::Told(text, is_error) => self.session.status = Some((text, is_error)),
            Done::Opened(inputs) => {
                let mut failed = Vec::new();
                for input in inputs {
                    let input = match input {
                        Ok(input) => input,
                        Err(e) => {
                            failed.push(e.to_string());
                            continue;
                        }
                    };
                    let copies: Vec<String> =
                        file_sources(&input.kind, &input.content).into_iter().map(str::to_string).collect();
                    let (response, _) = self.session.handle(Request::Publish { artifact: input });
                    if let Response::Error { message, .. } = response {
                        // Do not leave orphan copies behind.
                        copies.iter().for_each(|name| storage::discard_file(self.session.cfg(), name));
                        failed.push(message);
                    }
                }
                self.session.status = (!failed.is_empty()).then(|| (failed.join(" · "), true));
            }
        }
    }

    /// The last action's result, until it has been read.
    fn toast(&mut self, ui: &egui::Ui, screen: Rect) {
        let Some((text, is_error)) = self.session.status.clone() else {
            self.toast = None;
            return;
        };
        let since = match &self.toast {
            Some((shown, since)) if *shown == text => *since,
            _ => Instant::now(),
        };
        self.toast = Some((text.clone(), since));
        let left = TOAST.saturating_sub(since.elapsed());
        if chrome::toast(ui, screen, &text, is_error) || (left.is_zero() && !is_error) {
            self.session.status = None;
        }
        if !is_error {
            ui.ctx().request_repaint_after(left);
        }
    }

    /// The slide inside its frame, with its header and its tools.
    fn player(&mut self, ui: &mut egui::Ui, intents: &mut Vec<Intent>) -> Rect {
        let screen = shell::bezel(ui.painter(), ui.max_rect());
        let header = Rect::from_min_max(screen.min, pos2(screen.right(), screen.top() + chrome::HEADER_HEIGHT));
        let tools = Rect::from_min_max(
            pos2(screen.left() + 14.0, screen.bottom() - shell::PILL_HEIGHT - 13.0),
            pos2(screen.right() - 14.0, screen.bottom() - 13.0),
        );
        if let Some(current) = self.session.current() {
            chrome::header(ui, header, &current.artifact);
        }
        let body = Rect::from_min_max(
            pos2(screen.left() + 13.0, header.bottom() + 4.0),
            pos2(screen.right() - 13.0, tools.top() - 13.0),
        );
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| slide(ui, &self.session, &mut self.cache, intents));
        let picture = self.picture();
        ui.scope_builder(UiBuilder::new().max_rect(tools), |ui| chrome::tools(ui, &self.session, picture, intents));
        screen
    }

    /// The slide and nothing else.
    fn stage(&mut self, ui: &mut egui::Ui, intents: &mut Vec<Intent>) -> Rect {
        let area = ui.max_rect();
        let row = Rect::from_min_max(pos2(area.left(), area.bottom() - shell::PILL_HEIGHT), area.max);
        let body = Rect::from_min_max(area.min, pos2(area.right(), row.top() - 14.0));
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| slide(ui, &self.session, &mut self.cache, intents));
        let picture = self.picture();
        ui.scope_builder(UiBuilder::new().max_rect(row), |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if let Some((index, count)) = picture.filter(|(_, count)| *count > 1)
                    && let Some(delta) = shell::pager(ui, index, count)
                {
                    intents.push(Intent::Turn(delta));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if shell::pill(ui, "close", "Salir", false).on_hover_text("Volver a la ventana (Esc)").clicked() {
                        intents.push(Intent::Present);
                    }
                });
            });
        });
        area
    }

    /// Which picture is on screen and how many there are.
    fn picture(&self) -> Option<(usize, usize)> {
        let current = self.session.current()?;
        match current.content.as_ref().ok()? {
            Content::Image { .. } => Some((0, 1)),
            Content::Gallery { images } => {
                Some((self.cache.picture_index(&current.artifact.id, images.len()), images.len()))
            }
            _ => None,
        }
    }
}

impl eframe::App for Window {
    /// Nothing behind the casing: its rounded corners show the desktop.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(IpcRequest { request, reply }) = self.requests.try_recv() {
            let (response, effect) = self.session.handle(request);
            let _ = reply.send(response);
            match effect {
                Effect::None => {}
                Effect::Attention => ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Informational,
                )),
                Effect::Raise => {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
            }
        }

        if let Some(dialog) = &self.dialog {
            let answer = match dialog.answer.try_recv() {
                Ok(yes) => Some(yes),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(false),
            };
            if let Some(yes) = answer {
                let dialog = self.dialog.take().expect("checked above");
                self.session.resolve(&dialog.ask, yes);
            }
        }

        if let Some(job) = &self.job {
            let done = match job.try_recv() {
                Ok(done) => Some(done),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Done::Cancelled),
            };
            if let Some(done) = done {
                self.job = None;
                self.finish(done);
            }
        }

        let title = match self.session.current() {
            Some(current) => format!("{} — {TITLE}", current.artifact.title),
            None => TITLE.to_string(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let mut intents = Vec::new();
        // Stop sounds and wipe half-typed secrets that are no longer on screen.
        self.cache.retain(self.session.current().map(|c| &c.artifact));
        // While a text field has the keyboard, letters are text, not commands.
        let enabled = self.dialog.is_none() && self.job.is_none();
        let settled = ui.input(|i| {
            let typed = i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }));
            self.settling.settled(i.focused, typed, i.pointer.any_pressed(), i.time)
        });
        if enabled && settled && self.palette.is_none() && !ui.ctx().egui_wants_keyboard_input() {
            keys(ui, &self.session, self.presenting, &mut intents);
        }
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let docked = chrome::has_dock(&self.session);
        let window = ui.max_rect();
        if self.presenting {
            ui.painter().rect_filled(ui.max_rect(), 0, shell::BACK);
        } else {
            shell::case(ui, maximized);
            let deck = shell::Deck {
                maximized,
                index: self.session.selected_index().unwrap_or(0),
                count: self.session.repo().metas().len(),
                playing: self.cache.is_playing(),
            };
            ui.add_enabled_ui(enabled, |ui| shell::strip(ui, &deck, &mut intents));
        }
        let space = |left: i8, right: i8, top: i8, bottom: i8| {
            egui::Frame::new().inner_margin(Margin { left, right, top, bottom })
        };
        if docked {
            egui::Panel::bottom("dock").show_separator_line(false).frame(space(16, 16, 4, 16)).show(ui, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    shell::dock().show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        // However many answers there are, what they are about
                        // has to stay in view.
                        let tallest = (window.height() * 0.3).max(44.0);
                        // The panel remembers its last height; without a
                        // minimum it would never grow for more answers.
                        let bar = egui::ScrollArea::vertical().max_height(tallest).min_scrolled_height(tallest);
                        bar.show(ui, |ui| {
                            chrome::dock(ui, &self.session, &mut intents);
                        });
                    });
                });
            });
        }
        if !self.list.hidden && !self.presenting && window.width() >= ROOM_FOR_LIST {
            let panel = egui::Panel::left("list").resizable(false).show_separator_line(false).exact_size(LIST_WIDTH);
            panel.frame(space(0, 0, 0, 0)).show(ui, |ui| {
                let area = ui.max_rect();
                shell::side(ui, area, maximized, !docked);
                let inside = Rect::from_min_max(area.min + vec2(14.0, 14.0), area.max - vec2(11.0, 16.0));
                ui.scope_builder(UiBuilder::new().max_rect(inside), |ui| {
                    ui.add_enabled_ui(enabled, |ui| chrome::sidebar(ui, &self.session, &self.list, &mut intents));
                });
            });
        }
        let margin = if self.presenting {
            space(24, 24, 24, 16)
        } else {
            space(15, 16, 16, if docked { 14 } else { 22 })
        };
        let screen = egui::CentralPanel::default().frame(margin).show(ui, |ui| {
            ui.add_enabled_ui(enabled, |ui| match self.presenting {
                true => self.stage(ui, &mut intents),
                false => self.player(ui, &mut intents),
            })
            .inner
        });
        self.toast(ui, screen.inner);
        if let Some(state) = &mut self.palette {
            let ctx = ui.ctx().clone();
            if !chrome::palette(&ctx, state, &self.session, &self.list, &mut intents) {
                self.palette = None;
            }
        }
        shell::resize_edges(ui, maximized || self.presenting);

        for intent in intents {
            let ask = match intent {
                Intent::Select(index) => {
                    self.session.select(index);
                    None
                }
                Intent::Move(delta) => {
                    self.session.move_by(delta);
                    None
                }
                Intent::Action(index) => self.session.request_action(index),
                Intent::Dismiss => self.session.request_dismiss(),
                Intent::Copy(text) => {
                    self.session.status = Some((format!("Copiados {} caracteres", text.chars().count()), false));
                    ui.ctx().copy_text(text);
                    None
                }
                Intent::Share => {
                    if let Some(current) = self.session.current().filter(|c| share::is_shareable(&c.artifact.kind)) {
                        let (artifact, cfg) = (current.artifact.clone(), self.session.cfg().clone());
                        self.job = Some(share_page(artifact, cfg, frame, ui.ctx().clone()));
                    }
                    None
                }
                Intent::Download => {
                    let index = self.picture().map_or(0, |(index, _)| index);
                    let download = self.session.current().and_then(|c| {
                        files::download(self.session.cfg(), &c.artifact, c.content.as_ref().ok()?, index)
                    });
                    if let Some(download) = download {
                        self.job = Some(save_file(download, frame, ui.ctx().clone()));
                    }
                    None
                }
                Intent::New => {
                    self.job = Some(open_files(self.session.cfg().clone(), frame, ui.ctx().clone()));
                    None
                }
                Intent::Present => {
                    self.presenting = !self.presenting && self.session.current().is_some();
                    ui.ctx().send_viewport_cmd(ViewportCommand::Fullscreen(self.presenting));
                    None
                }
                Intent::Turn(delta) => {
                    if let Some(((_, count), current)) = self.picture().zip(self.session.current()) {
                        self.cache.turn(&current.artifact.id, count, delta);
                    }
                    None
                }
                Intent::ToggleList => {
                    self.list.hidden = !self.list.hidden;
                    None
                }
                Intent::ToggleCompact => {
                    self.list.compact = !self.list.compact;
                    None
                }
                Intent::Filter(agent) => {
                    self.list.filter = agent;
                    // A filter is only useful where the list is visible.
                    self.list.hidden &= self.list.filter.is_none();
                    None
                }
                Intent::OpenPalette => {
                    if self.dialog.is_none() {
                        self.palette = Some(chrome::Palette::default());
                    }
                    None
                }
                Intent::Close => {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    None
                }
                Intent::SaveSecret => {
                    if let Some(mut form) = self.cache.secret.take() {
                        let comment = self.session.current().map(|c| c.artifact.title.clone());
                        match crate::secrets::set(&form.name, &form.value, comment.as_deref()) {
                            Ok(()) => self.session.answer_secret(true),
                            Err(e) => self.session.status = Some((e.to_string(), true)),
                        }
                        crate::secrets::wipe(&mut form.value);
                    }
                    None
                }
                Intent::DeclineSecret => {
                    self.cache.secret = None;
                    self.session.answer_secret(false);
                    None
                }
            };
            if let Some(ask) = ask {
                self.dialog = Some(open_dialog(ask, frame, ui.ctx().clone()));
            }
            ui.ctx().request_repaint();
        }
    }
}

fn keys(ui: &mut egui::Ui, session: &Session, presenting: bool, intents: &mut Vec<Intent>) {
    const DIGITS: [Key; 9] =
        [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
    ui.input_mut(|input| {
        // Before the bare letters, so Ctrl+K is never read as K.
        if input.consume_key(Modifiers::COMMAND, Key::K) || input.consume_key(Modifiers::COMMAND, Key::P) {
            intents.push(Intent::OpenPalette);
        }
        let mut pressed = |key| input.consume_key(Modifiers::NONE, key);
        if pressed(Key::Escape) {
            intents.push(if presenting { Intent::Present } else { Intent::Close });
        }
        if pressed(Key::Q) {
            intents.push(Intent::Close);
        }
        if pressed(Key::F) || pressed(Key::F11) {
            intents.push(Intent::Present);
        }
        if pressed(Key::G) {
            intents.push(Intent::Download);
        }
        if pressed(Key::N) {
            intents.push(Intent::New);
        }
        if pressed(Key::J) || pressed(Key::ArrowDown) {
            intents.push(Intent::Move(1));
        }
        if pressed(Key::K) || pressed(Key::ArrowUp) {
            intents.push(Intent::Move(-1));
        }
        if pressed(Key::H) {
            intents.push(Intent::ToggleList);
        }
        if pressed(Key::S) {
            intents.push(Intent::Share);
        }
        if pressed(Key::M) {
            intents.push(Intent::ToggleCompact);
        }
        if pressed(Key::D) || pressed(Key::Delete) {
            intents.push(Intent::Dismiss);
        }
        for (index, key) in DIGITS.into_iter().enumerate() {
            if pressed(key) {
                intents.push(Intent::Action(index));
            }
        }
    });
    // Ctrl+C with selected text belongs to egui; a bare `c` copies everything.
    if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::C))
        && let Some(text) = chrome::copy_text(session)
    {
        intents.push(Intent::Copy(text));
    }
}

/// The slide's content, in the space it is given.
fn slide(ui: &mut egui::Ui, session: &Session, cache: &mut view::Cache, intents: &mut Vec<Intent>) {
    let Some(current) = session.current() else {
        ui.add_space(ui.available_height() * 0.36);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Nada en pantalla todavía").font(shell::label(21.0)).color(shell::IVORY));
            ui.label(RichText::new("Pulsa «Nueva proyección», o deja que un agente publique algo:").color(shell::DIM));
            ui.label(RichText::new("proyector publish message --body \"Listo\"").monospace().color(shell::DIM));
        });
        return;
    };
    // Pictures use all the space; text needs some air around it.
    let picture = matches!(current.artifact.kind.as_str(), "image" | "gallery" | "mermaid" | "excalidraw" | "video");
    let air = if picture { Margin::ZERO } else { Margin { left: 16, right: 8, top: 4, bottom: 2 } };
    egui::Frame::new().inner_margin(air).show(ui, |ui| {
        // A separate id per artifact keeps scroll positions from leaking over.
        ui.push_id(&current.artifact.id, |ui| match &current.content {
            Ok(content) => view::content(ui, &current.artifact, content, cache, session.cfg(), intents),
            Err(e) => view::error(ui, &format!("Proyección no válida: {e}")),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_meant_for_another_window_is_not_a_command() {
        let mut s = Settling::default();
        assert!(!s.settled(true, true, false, 10.0), "it just took the focus");
        assert!(!s.settled(true, true, false, 11.0));
        assert!(!s.settled(true, true, false, 12.2), "still the same burst of typing");
        assert!(s.settled(true, true, false, 13.8), "a pause: this key is for the window");
        assert!(s.settled(true, true, false, 13.9));
        // The focus goes and comes back.
        s.settled(false, false, false, 20.0);
        assert!(!s.settled(true, true, false, 21.0));
        assert!(s.settled(true, false, true, 21.1), "a click settles it at once");
        assert!(s.settled(true, true, false, 21.2));
    }
}
