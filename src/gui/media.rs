//! Video and audio playback for the window.
//!
//! * Audio files are decoded in process by rodio/symphonia (MP3, WAV, FLAC,
//!   Ogg Vorbis, M4A/AAC). Anything else goes through ffmpeg.
//! * Video needs `ffmpeg` and `ffprobe` (on `PATH`, or `PROYECTOR_FFMPEG`
//!   pointing at `ffmpeg`): ffmpeg decodes frames to raw RGBA on a pipe and the
//!   soundtrack to PCM on another, so every format ffmpeg reads plays here.
//!
//! Seeking restarts the decoders at the new position. Pausing just stops
//! reading: the pipes fill up and ffmpeg waits. Nothing is ever written.

use std::{
    fs::File,
    io::Read,
    num::NonZero,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Source, buffer::SamplesBuffer};
use serde_json::Value;

/// Frames are decoded at most this wide: enough for the window, and it keeps
/// the pipe and the texture uploads small.
const MAX_FRAME_WIDTH: u32 = 1280;
const MAX_FRAME_HEIGHT: u32 = 1280;
/// Audio coming from ffmpeg.
const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// Waveform resolution: one peak per this many seconds.
const PEAK_SECONDS: f64 = 0.01;

/// `ffmpeg`, from `PROYECTOR_FFMPEG` or the `PATH`.
pub fn ffmpeg() -> Option<&'static Path> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            if let Some(path) = crate::config::env_var("FFMPEG").map(PathBuf::from).filter(|p| p.is_file()) {
                return Some(path);
            }
            find_on_path("ffmpeg")
        })
        .as_deref()
}

/// `ffprobe`, next to `ffmpeg` or on the `PATH`.
fn ffprobe() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
    ffmpeg().and_then(|f| f.parent()).map(|d| d.join(exe)).filter(|p| p.is_file()).or_else(|| find_on_path("ffprobe"))
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&exe)).find(|p| p.is_file())
}

/// A console program run without flashing a console window.
fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub const NEEDS_FFMPEG: &str =
    "Playing video needs ffmpeg. Install it (winget install Gyan.FFmpeg) or set PROYECTOR_FFMPEG to ffmpeg.exe.";

/// What ffprobe says about a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    pub duration: Option<f64>,
    /// Width, height and frames per second of the first video stream.
    pub video: Option<(u32, u32, f64)>,
    pub audio: bool,
}

fn rate(text: &str) -> Option<f64> {
    let (n, d) = text.split_once('/').unwrap_or((text, "1"));
    let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
    (d > 0.0 && n > 0.0).then(|| n / d).filter(|r| r.is_finite() && *r < 1000.0)
}

pub fn parse_probe(json: &Value) -> Probe {
    let mut probe = Probe {
        duration: json["format"]["duration"].as_str().and_then(|d| d.parse().ok()).filter(|d: &f64| d.is_finite()),
        ..Probe::default()
    };
    for stream in json["streams"].as_array().into_iter().flatten() {
        match stream["codec_type"].as_str() {
            Some("video") if probe.video.is_none() => {
                let (w, h) = (stream["width"].as_u64().unwrap_or(0) as u32, stream["height"].as_u64().unwrap_or(0) as u32);
                let fps = ["avg_frame_rate", "r_frame_rate"]
                    .iter()
                    .find_map(|k| stream[*k].as_str().and_then(rate))
                    .unwrap_or(25.0);
                // Cover art in an audio file is a one-frame "video" stream.
                let still = stream["disposition"]["attached_pic"].as_u64() == Some(1);
                if w > 0 && h > 0 && !still {
                    probe.video = Some((w, h, fps));
                }
            }
            Some("audio") => probe.audio = true,
            _ => {}
        }
    }
    probe
}

pub fn probe(path: &Path) -> Result<Probe, String> {
    let ffprobe = ffprobe().ok_or(NEEDS_FFMPEG)?;
    let output = command(&ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .stdout(Stdio::piped())
        .output()
        .map_err(|e| format!("could not run ffprobe: {e}"))?;
    if !output.status.success() {
        return Err("ffprobe could not read this file".into());
    }
    let json: Value = serde_json::from_slice(&output.stdout).map_err(|e| format!("ffprobe: {e}"))?;
    Ok(parse_probe(&json))
}

/// Fit `w`x`h` inside the frame limits, keeping even sizes (ffmpeg's
/// scaler wants them for most pixel formats).
pub fn frame_size(w: u32, h: u32) -> (u32, u32) {
    let scale = (MAX_FRAME_WIDTH as f64 / w as f64).min(MAX_FRAME_HEIGHT as f64 / h as f64).min(1.0);
    let even = |v: f64| ((v.round() as u32) / 2 * 2).max(2);
    (even(w as f64 * scale), even(h as f64 * scale))
}

/// Format seconds as `m:ss` or `h:mm:ss`.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

struct Frame {
    pts: f64,
    rgba: Vec<u8>,
}

/// The ffmpeg processes and threads decoding from one position.
struct Stream {
    stop: Arc<AtomicBool>,
    children: Arc<Mutex<Vec<Child>>>,
    frames: Option<Receiver<Frame>>,
    video_done: Arc<AtomicBool>,
    audio_done: Arc<AtomicBool>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut children) = self.children.lock() {
            for child in children.iter_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// The sound card, if there is one.
struct Output {
    _device: MixerDeviceSink,
    player: Arc<rodio::Player>,
}

fn open_output() -> Option<Output> {
    let mut device = DeviceSinkBuilder::open_default_sink().ok()?;
    device.log_on_drop(false);
    let player = Arc::new(rodio::Player::connect_new(device.mixer()));
    Some(Output { _device: device, player })
}

/// Read until `buf` is full or the pipe ends; returns the bytes read.
fn fill(reader: &mut impl Read, buf: &mut [u8]) -> usize {
    let mut read = 0;
    while read < buf.len() {
        match reader.read(&mut buf[read..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => read += n,
        }
    }
    read
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
}

/// How the sound is decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    /// rodio decodes the file itself; its position is exact.
    Native,
    /// ffmpeg streams frames and/or PCM; the position is a wall clock.
    Ffmpeg,
}

pub struct Player {
    pub kind: Kind,
    path: PathBuf,
    engine: Engine,
    pub probe: Probe,
    output: Option<Output>,
    stream: Option<Stream>,
    /// Position when the clock last stopped, and when it started running.
    base: f64,
    since: Option<Instant>,
    pub playing: bool,
    pub ended: bool,
    /// Decoded video size.
    size: (u32, u32),
    texture: Option<TextureHandle>,
    next: Option<Frame>,
    /// Decoding just (re)started: the next frame is shown as soon as it
    /// arrives, and the clock starts with it.
    fresh: bool,
    pub volume: f32,
    /// One peak per [`PEAK_SECONDS`], filled in by a background thread.
    pub waveform: Arc<Mutex<Option<Vec<f32>>>>,
    pub error: Option<String>,
}

impl Player {
    pub fn open(path: &Path, kind: Kind) -> Result<Self, String> {
        let mut engine = Engine::Ffmpeg;
        let mut probe = Probe::default();
        if kind == Kind::Audio
            && let Ok(decoder) = File::open(path).map_err(drop).and_then(|f| Decoder::try_from(f).map_err(drop))
        {
            engine = Engine::Native;
            probe.audio = true;
            probe.duration = decoder.total_duration().map(|d| d.as_secs_f64());
        }
        if engine == Engine::Ffmpeg || kind == Kind::Video {
            probe = match probe_or_explain(path, kind) {
                Ok(p) => p,
                Err(e) if engine == Engine::Native => {
                    let _ = e;
                    probe
                }
                Err(e) => return Err(e),
            };
        }
        if kind == Kind::Video && probe.video.is_none() {
            return Err("this file has no video stream".into());
        }
        if kind == Kind::Audio && !probe.audio {
            return Err("this file has no audio stream".into());
        }
        let size = probe.video.map_or((0, 0), |(w, h, _)| frame_size(w, h));
        let output = open_output();
        let waveform = Arc::new(Mutex::new(None));
        if kind == Kind::Audio {
            spawn_waveform(path.to_path_buf(), engine, waveform.clone());
        }
        let player = Self {
            kind,
            path: path.to_path_buf(),
            engine,
            probe,
            output,
            stream: None,
            base: 0.0,
            since: None,
            playing: false,
            ended: false,
            size,
            texture: None,
            next: None,
            fresh: false,
            volume: 1.0,
            waveform,
            error: None,
        };
        if let Some(out) = &player.output {
            out.player.pause();
        }
        Ok(player)
    }

    pub fn has_sound_device(&self) -> bool {
        self.output.is_some()
    }

    pub fn duration(&self) -> Option<f64> {
        self.probe.duration.or_else(|| {
            let peaks = self.waveform.lock().ok()?;
            peaks.as_ref().map(|p| p.len() as f64 * PEAK_SECONDS)
        })
    }

    pub fn position(&self) -> f64 {
        let position = match (self.engine, &self.output) {
            (Engine::Native, Some(out)) => out.player.get_pos().as_secs_f64(),
            _ => self.base + self.since.map_or(0.0, |s| s.elapsed().as_secs_f64()),
        };
        self.duration().map_or(position, |d| position.min(d))
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }

    pub fn aspect(&self) -> f32 {
        let (w, h) = self.size;
        if h == 0 { 16.0 / 9.0 } else { w as f32 / h as f32 }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(out) = &self.output {
            out.player.set_volume(self.volume);
        }
    }

    pub fn toggle(&mut self) {
        if self.playing { self.pause() } else { self.play() }
    }

    pub fn play(&mut self) {
        if self.ended {
            self.seek(0.0);
        }
        self.playing = true;
        self.ended = false;
        match self.engine {
            Engine::Native => {
                let Some(out) = &self.output else {
                    self.error = Some("there is no sound device".into());
                    self.playing = false;
                    return;
                };
                if out.player.empty() {
                    match File::open(&self.path).map_err(|e| e.to_string()).and_then(|f| Decoder::try_from(f).map_err(|e| e.to_string())) {
                        Ok(decoder) => out.player.append(decoder),
                        Err(e) => {
                            self.error = Some(e);
                            self.playing = false;
                            return;
                        }
                    }
                }
                out.player.play();
            }
            Engine::Ffmpeg => {
                if self.stream.is_none() {
                    self.start(self.base);
                }
                // Video starts its clock with the first frame (see `update`).
                if self.kind == Kind::Audio || !self.fresh {
                    self.since = Some(Instant::now());
                    if let Some(out) = &self.output {
                        out.player.play();
                    }
                }
            }
        }
    }

    pub fn pause(&mut self) {
        self.base = self.position();
        self.since = None;
        self.playing = false;
        if let Some(out) = &self.output {
            out.player.pause();
        }
    }

    pub fn seek(&mut self, to: f64) {
        let to = self.duration().map_or(to, |d| to.min((d - 0.05).max(0.0))).max(0.0);
        self.ended = false;
        match self.engine {
            Engine::Native => {
                if let Some(out) = &self.output {
                    if out.player.empty()
                        && let Ok(decoder) = File::open(&self.path).map_err(drop).and_then(|f| Decoder::try_from(f).map_err(drop))
                    {
                        out.player.append(decoder);
                        if !self.playing {
                            out.player.pause();
                        }
                    }
                    let _ = out.player.try_seek(Duration::from_secs_f64(to));
                }
            }
            Engine::Ffmpeg => {
                self.base = to;
                self.since = None;
                self.next = None;
                self.start(to);
                if self.playing && self.kind == Kind::Audio {
                    self.since = Some(Instant::now());
                    if let Some(out) = &self.output {
                        out.player.play();
                    }
                }
            }
        }
    }

    /// Start ffmpeg at `at` seconds.
    fn start(&mut self, at: f64) {
        self.stream = None;
        self.fresh = self.kind == Kind::Video;
        if let Some(out) = &self.output {
            out.player.clear();
            out.player.set_volume(self.volume);
        }
        let Some(ffmpeg) = ffmpeg() else {
            self.error = Some(NEEDS_FFMPEG.into());
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let children = Arc::new(Mutex::new(Vec::new()));
        let video_done = Arc::new(AtomicBool::new(self.kind == Kind::Audio));
        let audio_done = Arc::new(AtomicBool::new(true));
        let mut frames = None;
        let position = format!("{at:.3}");

        if let Some((_, _, fps)) = self.probe.video.filter(|_| self.kind == Kind::Video) {
            let (w, h) = self.size;
            let spawned = command(ffmpeg)
                .args(["-v", "error", "-nostdin", "-ss", &position, "-i"])
                .arg(&self.path)
                .args(["-an", "-sn", "-dn", "-vf", &format!("scale={w}:{h}:flags=bilinear"), "-fps_mode", "cfr"])
                .args(["-r", &format!("{fps:.5}"), "-pix_fmt", "rgba", "-f", "rawvideo", "-"])
                .stdout(Stdio::piped())
                .spawn();
            match spawned {
                Ok(mut child) => {
                    let stdout = child.stdout.take();
                    children.lock().expect("fresh mutex").push(child);
                    let (tx, rx) = mpsc::sync_channel(6);
                    frames = Some(rx);
                    if let Some(stdout) = stdout {
                        let (stop, done) = (stop.clone(), video_done.clone());
                        thread::spawn(move || read_frames(stdout, (w * h * 4) as usize, at, fps, tx, stop, done));
                    }
                }
                Err(e) => {
                    self.error = Some(format!("could not run ffmpeg: {e}"));
                    return;
                }
            }
        }

        if self.probe.audio
            && let Some(out) = &self.output
        {
            let spawned = command(ffmpeg)
                .args(["-v", "error", "-nostdin", "-ss", &position, "-i"])
                .arg(&self.path)
                .args(["-vn", "-sn", "-dn", "-f", "f32le", "-ac", &CHANNELS.to_string(), "-ar", &RATE.to_string(), "-"])
                .stdout(Stdio::piped())
                .spawn();
            if let Ok(mut child) = spawned {
                let stdout = child.stdout.take();
                children.lock().expect("fresh mutex").push(child);
                if let Some(stdout) = stdout {
                    audio_done.store(false, Ordering::SeqCst);
                    let (stop, done, player) = (stop.clone(), audio_done.clone(), out.player.clone());
                    thread::spawn(move || read_audio(stdout, player, stop, done));
                }
            }
        }
        self.stream = Some(Stream { stop, children, frames, video_done, audio_done });
    }

    /// Show the frame that is due and work out when to look again.
    pub fn update(&mut self, ctx: &egui::Context) {
        if self.engine == Engine::Native {
            if self.playing && self.output.as_ref().is_some_and(|o| o.player.empty()) {
                self.playing = false;
                self.ended = true;
            }
            if self.playing {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        }
        let fps = self.probe.video.map_or(30.0, |(_, _, fps)| fps);
        // The first frame after a seek is shown even while paused.
        let waiting_first = self.fresh;
        let now = self.position();
        let mut shown = None;
        loop {
            if self.next.is_none() {
                match self.stream.as_ref().and_then(|s| s.frames.as_ref()).map(Receiver::try_recv) {
                    Some(Ok(frame)) => self.next = Some(frame),
                    Some(Err(TryRecvError::Empty)) | Some(Err(TryRecvError::Disconnected)) | None => break,
                }
            }
            let due = self.next.as_ref().is_some_and(|f| f.pts <= now + 0.5 / fps)
                || (waiting_first && shown.is_none());
            if !due {
                break;
            }
            shown = self.next.take();
            if waiting_first {
                break;
            }
        }
        if let Some(frame) = shown {
            let (w, h) = self.size;
            let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &frame.rgba);
            match &mut self.texture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.texture = Some(ctx.load_texture("proyector-video", image, TextureOptions::LINEAR)),
            }
            self.fresh = false;
            // A video's clock starts with its first frame, together with sound.
            if self.playing && self.since.is_none() {
                self.base = frame.pts;
                self.since = Some(Instant::now());
                if let Some(out) = &self.output {
                    out.player.play();
                }
            }
        }
        if self.playing {
            let finished = match &self.stream {
                None => true,
                Some(s) => {
                    let video_over = s.video_done.load(Ordering::SeqCst) && self.next.is_none();
                    let audio_over = s.audio_done.load(Ordering::SeqCst)
                        && self.output.as_ref().is_none_or(|o| o.player.empty());
                    match self.kind {
                        Kind::Video => video_over,
                        Kind::Audio => audio_over,
                    }
                }
            };
            if finished && self.since.is_some() {
                self.pause();
                self.ended = true;
                self.stream = None;
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64((0.5 / fps).clamp(0.005, 0.05)));
            }
        } else if waiting_first && self.stream.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    /// Decode the first frame so a paused video shows a picture.
    pub fn preview(&mut self) {
        if self.kind == Kind::Video && self.stream.is_none() && self.texture.is_none() {
            self.start(0.0);
        }
    }
}

fn probe_or_explain(path: &Path, kind: Kind) -> Result<Probe, String> {
    if ffmpeg().is_none() {
        return Err(match kind {
            Kind::Video => NEEDS_FFMPEG.to_string(),
            Kind::Audio => "This audio format is not supported without ffmpeg (winget install Gyan.FFmpeg).".to_string(),
        });
    }
    probe(path)
}

fn read_frames(
    mut stdout: impl Read,
    frame_bytes: usize,
    start: f64,
    fps: f64,
    tx: SyncSender<Frame>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
) {
    let mut index = 0u64;
    while !stop.load(Ordering::SeqCst) {
        let mut rgba = vec![0u8; frame_bytes];
        if fill(&mut stdout, &mut rgba) < frame_bytes {
            break;
        }
        let frame = Frame { pts: start + index as f64 / fps, rgba };
        index += 1;
        if tx.send(frame).is_err() {
            break;
        }
    }
    done.store(true, Ordering::SeqCst);
}

fn read_audio(mut stdout: impl Read, player: Arc<rodio::Player>, stop: Arc<AtomicBool>, done: Arc<AtomicBool>) {
    // 100 ms per buffer; at most ~1 s queued ahead of the speakers.
    let mut bytes = vec![0u8; (RATE as usize / 10) * CHANNELS as usize * 4];
    let channels = NonZero::new(CHANNELS).expect("non-zero");
    let rate = NonZero::new(RATE).expect("non-zero");
    while !stop.load(Ordering::SeqCst) {
        while player.len() > 10 && !stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(15));
        }
        let read = fill(&mut stdout, &mut bytes) / 4 * 4;
        if read == 0 || stop.load(Ordering::SeqCst) {
            break;
        }
        let samples: Vec<f32> = bytes[..read].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        player.append(SamplesBuffer::new(channels, rate, samples));
    }
    done.store(true, Ordering::SeqCst);
}

/// Peak level per [`PEAK_SECONDS`] of an audio file, for the waveform.
fn spawn_waveform(path: PathBuf, engine: Engine, out: Arc<Mutex<Option<Vec<f32>>>>) {
    thread::spawn(move || {
        let peaks = match engine {
            Engine::Native => File::open(&path).ok().and_then(|f| Decoder::try_from(f).ok()).map(|decoder| {
                let window = ((decoder.sample_rate().get() as f64 * PEAK_SECONDS) as usize).max(1)
                    * decoder.channels().get() as usize;
                peaks(decoder, window)
            }),
            Engine::Ffmpeg => ffmpeg().and_then(|ffmpeg| {
                // Mono at 8 kHz is plenty for a picture of the sound.
                let mut child = command(ffmpeg)
                    .args(["-v", "error", "-nostdin", "-i"])
                    .arg(&path)
                    .args(["-vn", "-f", "f32le", "-ac", "1", "-ar", "8000", "-"])
                    .stdout(Stdio::piped())
                    .spawn()
                    .ok()?;
                let mut bytes = Vec::new();
                child.stdout.take()?.read_to_end(&mut bytes).ok()?;
                let _ = child.wait();
                let samples = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                Some(peaks(samples, (8000.0 * PEAK_SECONDS) as usize))
            }),
        };
        if let (Some(peaks), Ok(mut slot)) = (peaks, out.lock()) {
            *slot = Some(peaks);
        }
    });
}

fn peaks(samples: impl Iterator<Item = f32>, window: usize) -> Vec<f32> {
    let mut out = Vec::new();
    let (mut peak, mut count) = (0.0f32, 0);
    for sample in samples {
        peak = peak.max(sample.abs());
        count += 1;
        if count == window {
            out.push(peak.min(1.0));
            (peak, count) = (0.0, 0);
        }
    }
    if count > 0 {
        out.push(peak.min(1.0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn probe_output_is_understood() {
        let json = json!({
            "streams": [
                {"codec_type": "video", "width": 1920, "height": 1080, "avg_frame_rate": "30000/1001"},
                {"codec_type": "audio"}
            ],
            "format": {"duration": "12.5"}
        });
        let p = parse_probe(&json);
        assert_eq!(p.duration, Some(12.5));
        let (w, h, fps) = p.video.unwrap();
        assert_eq!((w, h), (1920, 1080));
        assert!((fps - 29.97).abs() < 0.01);
        assert!(p.audio);
        // Cover art is not a video.
        let art = json!({"streams": [{"codec_type": "video", "width": 500, "height": 500, "disposition": {"attached_pic": 1}}, {"codec_type": "audio"}]});
        assert_eq!(parse_probe(&art).video, None);
        assert_eq!(rate("0/0"), None);
    }

    #[test]
    fn frames_fit_and_stay_even() {
        assert_eq!(frame_size(1920, 1080), (1280, 720));
        assert_eq!(frame_size(641, 361), (640, 360));
        assert_eq!(frame_size(1080, 1920), (720, 1280));
    }

    #[test]
    fn clocks_and_peaks() {
        assert_eq!(clock(5.0), "0:05");
        assert_eq!(clock(125.9), "2:05");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(peaks([0.1, -0.5, 0.2, 0.3, -0.9].into_iter(), 2), vec![0.5, 0.3, 0.9]);
    }

    /// Decodes a real clip when ffmpeg is installed; skipped otherwise.
    #[test]
    fn decodes_a_generated_clip_with_ffmpeg() {
        let Some(ffmpeg) = ffmpeg() else { return };
        let dir = std::env::temp_dir().join(format!("proyector-media-{}", crate::storage::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        let ok = command(ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=10:duration=1"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=1", "-shortest", "-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let p = probe(&clip).unwrap();
        assert_eq!(p.video.map(|(w, h, _)| (w, h)), Some((320, 240)));
        assert!(p.audio);
        assert!((p.duration.unwrap() - 1.0).abs() < 0.2);

        let (tx, rx) = mpsc::sync_channel(64);
        let mut child = command(ffmpeg)
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(&clip)
            .args(["-an", "-pix_fmt", "rgba", "-f", "rawvideo", "-"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let done = Arc::new(AtomicBool::new(false));
        read_frames(child.stdout.take().unwrap(), 320 * 240 * 4, 0.0, 10.0, tx, Arc::new(AtomicBool::new(false)), done.clone());
        let _ = child.wait();
        let frames: Vec<Frame> = rx.try_iter().collect();
        assert!(frames.len() >= 9, "{} frames", frames.len());
        assert!((frames[5].pts - 0.5).abs() < 1e-9);
        assert!(done.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(dir);
    }
}
