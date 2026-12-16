//! Files in and out of the window: what the user projects from their own
//! disk, and the copy of a slide's contents they save.

use std::{
    fs,
    path::{Path, PathBuf},
};

use image::{GrayImage, Luma};

use crate::{
    cli::{self, PublishArgs},
    config::Config,
    diagram::excalidraw,
    error::{Error, Result},
    highlight,
    protocol::{
        Artifact, ArtifactInput, Content,
        artifact::{AUDIO_EXTENSIONS, VIDEO_EXTENSIONS, is_store_file_name},
    },
    renderer::qr::Matrix,
    share,
};

const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The type a file is shown as. Anything unknown is read as text.
fn kind_of(path: &Path) -> &'static str {
    let ext = extension(path);
    let ext = ext.as_str();
    match ext {
        _ if IMAGE_EXTENSIONS.contains(&ext) => "image",
        // `.ts` is far more often TypeScript than a video stream.
        "ts" => "code",
        _ if VIDEO_EXTENSIONS.contains(&ext) => "video",
        _ if AUDIO_EXTENSIONS.contains(&ext) => "audio",
        "md" | "markdown" => "markdown",
        "csv" => "table",
        "mmd" | "mermaid" => "mermaid",
        "excalidraw" => "excalidraw",
        _ => "code",
    }
}

/// Copy the chosen files into the store, ready to be published: several
/// images make one gallery, anything else one slide per file.
pub fn open(cfg: &Config, paths: Vec<PathBuf>) -> Vec<Result<ArtifactInput>> {
    let input = |args: PublishArgs| {
        let mut input = cli::build_input(cfg, args)?;
        // The user projected it, not the agent that happened to open the window.
        input.agent_id = None;
        input.project_id = None;
        Ok(input)
    };
    if paths.len() > 1 && paths.iter().all(|p| kind_of(p) == "image") {
        let mut paths = paths.into_iter();
        let mut args = PublishArgs { kind: "gallery".into(), source: paths.next(), more: paths.collect(), ..Default::default() };
        args.common.title = Some(format!("{} imágenes", args.more.len() + 1));
        return vec![input(args)];
    }
    paths
        .into_iter()
        .map(|path| input(PublishArgs { kind: kind_of(&path).into(), source: Some(path), ..Default::default() }))
        .collect()
}

/// What "Descargar" writes.
pub enum Data {
    /// A file of the store, copied as it is.
    Stored(PathBuf),
    Bytes(Vec<u8>),
}

pub struct Download {
    /// Suggested name, with its extension.
    pub name: String,
    data: Data,
}

impl Download {
    pub fn extension(&self) -> String {
        extension(Path::new(&self.name))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let written = match &self.data {
            Data::Stored(source) => fs::copy(source, path).map(drop),
            Data::Bytes(bytes) => fs::write(path, bytes),
        };
        written.map_err(|e| Error::Io(format!("{}: {e}", path.display())))
    }
}

/// The contents of a slide as a file other programs open. `index` is the
/// picture of a gallery that is on screen. A secret has nothing to save.
pub fn download(cfg: &Config, artifact: &Artifact, content: &Content, index: usize) -> Option<Download> {
    let text = |ext: &str, text: &str| (ext.to_string(), Data::Bytes(text.as_bytes().to_vec()));
    let stored = |source: &str| {
        is_store_file_name(source).then(|| (extension(Path::new(source)), Data::Stored(cfg.files_dir().join(source))))
    };
    let mut title = artifact.title.clone();
    let (ext, data) = match content {
        Content::Image { source } | Content::Video { source } | Content::Audio { source } => stored(source)?,
        Content::Gallery { images } => {
            let image = images.get(index)?;
            title = image.caption.clone().unwrap_or_else(|| format!("{title} {}", index + 1));
            stored(&image.source)?
        }
        Content::Message { body, .. } => text("txt", body),
        Content::Markdown { text: body } => text("md", body),
        Content::Mermaid { text: body } => text("mmd", body),
        Content::Code { text: body, language } => {
            let syntax = highlight::syntax_for(language.as_deref(), body);
            text(syntax.and_then(|s| s.file_extensions.first()).map_or("txt", String::as_str), body)
        }
        Content::Excalidraw { scene } => text("excalidraw", &excalidraw::document(scene)),
        Content::Table { columns, rows } => {
            let row = |cells: &[String]| cells.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(",") + "\r\n";
            let body: String = std::iter::once(row(columns)).chain(rows.iter().map(|r| row(r))).collect();
            // Excel only reads UTF-8 when the file starts with a mark.
            text("csv", &format!("\u{feff}{body}"))
        }
        Content::Chart { points, .. } => {
            let body: String = points.iter().map(|p| format!("{},{}\r\n", csv_cell(&p.label), p.value)).collect();
            text("csv", &format!("\u{feff}Etiqueta,Valor\r\n{body}"))
        }
        Content::Qr { data } => ("png".to_string(), Data::Bytes(qr_png(data)?)),
        Content::Secret { .. } => return None,
    };
    // A title is often the original file name, which already has its ending.
    let ending = format!(".{ext}");
    if title.to_lowercase().ends_with(&ending) {
        title.truncate(title.len() - ending.len());
    }
    Some(Download { name: share::safe_name(&title, &artifact.id) + &ending, data })
}

fn csv_cell(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text.to_string() }
}

fn qr_png(data: &str) -> Option<Vec<u8>> {
    const MODULE: u32 = 12;
    let matrix = Matrix::encode_with_quiet(data, 4).ok()?;
    let side = matrix.side as u32 * MODULE;
    let image = GrayImage::from_fn(side, side, |x, y| {
        Luma([if matrix.dark((x / MODULE) as usize, (y / MODULE) as usize) { 0 } else { 255 }])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Limits;
    use serde_json::{Value, json};

    fn saved(kind: &str, title: &str, content: Value, index: usize) -> Option<(String, String)> {
        let artifact: Artifact = serde_json::from_value(
            json!({"id": "a", "type": kind, "title": title, "created_at": "2026-11-24T20:00:00Z", "content": content}),
        )
        .unwrap();
        let content = Content::parse(kind, &artifact.content, &Limits::default()).unwrap();
        let cfg = Config::with_home("no-such-home").unwrap();
        download(&cfg, &artifact, &content, index).map(|d| {
            let data = match d.data {
                Data::Stored(path) => path.file_name().unwrap().to_string_lossy().into_owned(),
                Data::Bytes(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            };
            (d.name, data)
        })
    }

    #[test]
    fn files_are_shown_as_what_they_are() {
        for (name, kind) in [
            ("a.PNG", "image"),
            ("b.mp4", "video"),
            ("c.mp3", "audio"),
            ("d.md", "markdown"),
            ("e.csv", "table"),
            ("f.ts", "code"),
            ("LICENSE", "code"),
            ("g.excalidraw", "excalidraw"),
        ] {
            assert_eq!(kind_of(Path::new(name)), kind, "{name}");
        }
    }

    #[test]
    fn every_type_is_saved_in_its_own_format() {
        let some = |name: &str, data: &str| Some((name.to_string(), data.to_string()));
        assert_eq!(saved("image", "foto.png", json!({"source": "img-1.png"}), 0), some("foto.png", "img-1.png"));
        let images = json!({"images": [{"source": "img-1.png"}, {"source": "img-2.jpg", "caption": "Después"}]});
        assert_eq!(saved("gallery", "Cambio", images.clone(), 0), some("Cambio 1.png", "img-1.png"));
        assert_eq!(saved("gallery", "Cambio", images, 1), some("Después.jpg", "img-2.jpg"));
        assert_eq!(saved("markdown", "Plan: a/b", json!({"text": "# T"}), 0), some("Plan a b.md", "# T"));
        assert_eq!(saved("code", "main.rs", json!({"text": "x", "language": "rust"}), 0), some("main.rs", "x"));
        let table = json!({"columns": ["a", "b"], "rows": [["x, y", "di \"no\""]]});
        assert_eq!(saved("table", "T", table, 0), some("T.csv", "\u{feff}a,b\r\n\"x, y\",\"di \"\"no\"\"\"\r\n"));
        let (name, png) = saved("qr", "QR", json!({"data": "exp://x"}), 0).unwrap();
        assert!(name == "QR.png" && png.contains("PNG"));
        assert_eq!(saved("secret", "S", json!({"name": "k"}), 0), None);
    }
}
