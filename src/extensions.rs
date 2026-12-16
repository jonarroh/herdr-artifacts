//! Extensions: artifact types of the user's own, without recompiling.
//!
//! An extension is a directory `<home>/extensions/<type>/` with an
//! `extension.json` naming a command. `proyector publish <type> [file]` runs
//! it with the file on stdin, and it prints the JSON contract of an artifact
//! made of built-in types. That is what gets validated, stored and shown.
//!
//! The command runs here, in the publishing CLI, never in the window: a slow
//! or broken extension cannot freeze it, and the store and the protocol only
//! ever see built-in types. An artifact cannot name a command; only what is
//! installed on disk runs.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::Deserialize;

use crate::{
    config::Config,
    error::{Error, Result},
    protocol::artifact::{ARTIFACT_TYPES, clean_text, is_valid_id},
    storage::random_hex,
};

const MANIFEST: &str = "extension.json";
const DEFAULT_TIMEOUT: u64 = 30;
const MAX_TIMEOUT: u64 = 600;
/// How much of a failing extension's stderr is repeated in the error.
const MAX_STDERR: u64 = 64 * 1024;
const SHOWN_STDERR: usize = 800;
/// How long to wait for the rest of the output once the command has exited.
const PIPE_GRACE: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct Manifest {
    command: Vec<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    timeout_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Extension {
    pub name: String,
    pub description: Option<String>,
    /// Program and arguments. It runs in the extension's own directory.
    pub command: Vec<String>,
    pub timeout: Duration,
    dir: PathBuf,
}

/// The extension for type `name`, if one is installed.
pub fn find(cfg: &Config, name: &str) -> Result<Option<Extension>> {
    if !is_valid_id(name) {
        return Ok(None);
    }
    let dir = cfg.extensions_dir().join(name);
    if !dir.join(MANIFEST).is_file() {
        return Ok(None);
    }
    load(name, dir).map(Some)
}

/// Every installed extension by name, with what is wrong with the broken ones.
pub fn list(cfg: &Config) -> Vec<(String, Result<Extension>)> {
    let Ok(entries) = fs::read_dir(cfg.extensions_dir()) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().join(MANIFEST).is_file())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let extension = load(&name, e.path());
            (name, extension)
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn load(name: &str, dir: PathBuf) -> Result<Extension> {
    let bad = |why: String| Error::Invalid(format!("extension '{name}': {why}"));
    if !is_valid_id(name) {
        return Err(bad("its directory name must be 1..=64 chars of [A-Za-z0-9._-]".into()));
    }
    if name == "json" || ARTIFACT_TYPES.contains(&name) {
        return Err(bad("that type is built in; rename the directory".into()));
    }
    let raw = fs::read_to_string(dir.join(MANIFEST)).map_err(|e| bad(e.to_string()))?;
    // Windows editors like to add a byte order mark.
    let manifest: Manifest =
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| bad(format!("{MANIFEST}: {e}")))?;
    if manifest.command.first().is_none_or(|c| c.trim().is_empty()) {
        return Err(bad(format!("{MANIFEST} needs a command")));
    }
    let timeout = manifest.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT).clamp(1, MAX_TIMEOUT);
    Ok(Extension {
        name: name.to_string(),
        description: manifest.description,
        command: manifest.command,
        timeout: Duration::from_secs(timeout),
        dir,
    })
}

impl Extension {
    /// Run the command and return what it printed. `source` is the published
    /// file, if there is one; `out` is where it may leave images.
    pub fn run(&self, stdin: Vec<u8>, source: Option<&Path>, out: &Path, max_output: usize) -> Result<String> {
        let failed = |why: String| Error::Invalid(format!("extension '{}' {why}", self.name));
        let (program, args) = self.command.split_first().expect("checked when loaded");
        // `./render` means the extension's own file, not the caller's.
        let local = self.dir.join(program);
        let is_path = Path::new(program).components().count() > 1 || program.starts_with('.');
        let program = if is_path && local.is_file() { local.into_os_string() } else { program.into() };

        let mut command = Command::new(&program);
        command
            .args(args)
            .current_dir(&self.dir)
            .env("PROYECTOR_TYPE", &self.name)
            .env("PROYECTOR_OUT", out)
            .env_remove("PROYECTOR_SOURCE")
            // Python on Windows would otherwise use the ANSI code page.
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(source) = source {
            command.env("PROYECTOR_SOURCE", std::path::absolute(source)?);
        }
        let mut child =
            command.spawn().map_err(|e| failed(format!("could not start '{}': {e}", program.to_string_lossy())))?;

        // One thread per pipe, so none of them can fill up and block the rest.
        let mut input = child.stdin.take().expect("piped");
        // It may exit without reading its input, which is fine.
        thread::spawn(move || drop(input.write_all(&stdin)));
        let stdout = collect(child.stdout.take().expect("piped"), max_output as u64 + 1);
        let stderr = collect(child.stderr.take().expect("piped"), MAX_STDERR);

        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if started.elapsed() >= self.timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(format!("took longer than {} s and was stopped", self.timeout.as_secs())));
            }
            thread::sleep(Duration::from_millis(10));
        };
        if !status.success() {
            let text = stderr.recv_timeout(PIPE_GRACE).unwrap_or_default();
            let text = clean_text(&String::from_utf8_lossy(&text));
            let text = text.trim();
            // The end is where the reason is.
            let skip = text.chars().count().saturating_sub(SHOWN_STDERR);
            return Err(failed(format!("failed ({status}): {}", text.chars().skip(skip).collect::<String>())));
        }
        let bytes = stdout
            .recv_timeout(PIPE_GRACE)
            .map_err(|_| failed("exited, but something it started still holds its output open".into()))?;
        if bytes.len() > max_output {
            return Err(Error::TooLarge(format!("extension '{}' printed more than {max_output} bytes", self.name)));
        }
        String::from_utf8(bytes).map_err(|_| failed("printed text that is not UTF-8".into()))
    }
}

/// Read up to `limit` bytes in the background, then drain the rest so the
/// writer never blocks.
fn collect(mut pipe: impl Read + Send + 'static, limit: u64) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.by_ref().take(limit).read_to_end(&mut bytes);
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        let _ = tx.send(bytes);
    });
    rx
}

/// A directory for the images an extension makes, deleted once they have been
/// copied into the store.
pub struct OutputDir(PathBuf);

impl OutputDir {
    pub fn create(cfg: &Config) -> Result<Self> {
        let dir = std::path::absolute(cfg.home.join(format!("tmp-{}", random_hex(6))))?;
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for OutputDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
