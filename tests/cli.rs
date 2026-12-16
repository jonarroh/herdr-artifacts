//! The real binary, end to end: publish from the CLI (as an agent would),
//! with and without a running viewer, then read results back.

mod common;

use std::{
    path::Path,
    process::{Command, Output},
    sync::mpsc,
    thread,
};

use common::{TempHome, fixture, write_png};
use proyector::{
    interaction::actions::{self, build_event},
    storage::Repository,
    transport::{self, ipc},
};
use serde_json::{Value, json};

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_proyector"))
        .args(args)
        .env("PROYECTOR_HOME", home)
        .env("PROYECTOR_PROJECT", "cli-test")
        .env("PROYECTOR_AGENT", "test-agent")
        .output()
        .expect("binary runs")
}

fn ok(home: &Path, args: &[&str]) -> Value {
    let out = run(home, args);
    assert!(out.status.success(), "{args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("{args:?} printed non-JSON ({e}): {stdout}"))
}

fn fails(home: &Path, args: &[&str], code: &str) {
    let out = run(home, args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{args:?} should fail");
    assert!(stderr.contains(&format!("error[{code}]")), "{args:?}: expected {code}, got: {stderr}");
}

fn show(home: &Path, id: &str) -> Value {
    ok(home, &["show", id])
}

#[test]
fn spec_examples_publish_every_type_offline() {
    let home = TempHome::new();
    let h = home.path();
    let png = write_png(h, "qr.png", 64);
    let f = |name: &str| fixture(name).to_string_lossy().into_owned();

    let r = ok(h, &["publish", "image", png.to_str().unwrap(), "--title", "Expo QR", "--id", "img"]);
    assert_eq!(r, json!({"ok": true, "id": "img", "revision": 1, "delivered": "store"}));
    ok(h, &["publish", "message", "--title", "Build completed", "--body", "La compilación terminó correctamente", "--id", "msg", "--level", "success"]);
    ok(h, &["publish", "markdown", &f("report.md"), "--title", "Architecture Report", "--id", "md"]);
    ok(h, &["publish", "qr", "--data", "exp://192.168.1.100:8081", "--id", "qr"]);
    ok(h, &["publish", "table", &f("build.csv"), "--id", "tbl"]);
    ok(h, &["publish", "chart", &f("timings.json"), "--id", "chart-file"]);
    ok(h, &["publish", "chart", "--point", "a=1", "--point", "b=2.5", "--style", "line", "--id", "chart-args"]);
    ok(h, &["publish", "code", &f("snippet.rs"), "--id", "code"]);
    ok(h, &["publish", "json", &f("approval.json")]);

    let list = ok(h, &["list", "--json"]);
    assert_eq!(list.as_array().unwrap().len(), 9);

    let img = show(h, "img");
    let stored = img["content"]["source"].as_str().unwrap();
    assert!(stored.starts_with("img-") && stored.ends_with(".png"), "image was copied into the store as {stored}");
    assert!(home.cfg.files_dir().join(stored).is_file());
    assert_eq!(img["project_id"], "cli-test");
    assert_eq!(img["agent_id"], "test-agent");

    assert_eq!(show(h, "msg")["content"], json!({"body": "La compilación terminó correctamente", "level": "success"}));
    assert_eq!(show(h, "md")["title"], "Architecture Report");
    assert!(show(h, "md")["content"]["text"].as_str().unwrap().starts_with("# Architecture Report"));
    assert_eq!(show(h, "qr")["title"], "qr", "title defaults to the type");
    assert_eq!(show(h, "tbl")["content"]["rows"][0], json!(["install, cached", "2.1s", "ok"]));
    assert_eq!(show(h, "tbl")["title"], "build.csv", "title defaults to the file name");
    assert_eq!(show(h, "chart-args")["content"], json!({"points": [{"label": "a", "value": 1.0}, {"label": "b", "value": 2.5}], "style": "line"}));
    assert_eq!(show(h, "code")["content"]["language"], "rs");

    let approval = show(h, "deploy-approval");
    assert_eq!(approval["agent_id"], "claude", "values in the JSON contract win over environment defaults");
    assert_eq!(approval["actions"].as_array().unwrap().len(), 3);
    assert_eq!(approval["actions"][1]["confirm"], true);
}

#[test]
fn update_and_remove_by_id() {
    let home = TempHome::new();
    let h = home.path();
    ok(h, &["publish", "message", "--id", "build", "--title", "Build", "--body", "running", "--status", "running"]);
    let r = ok(h, &["update", "build", "--body", "done in 38s", "--level", "success", "--status", "done", "--action", "ok:Entendido"]);
    assert_eq!(r["revision"], 2);
    let a = show(h, "build");
    assert_eq!(a["content"], json!({"body": "done in 38s", "level": "success"}));
    assert_eq!(a["status"], "done");
    assert_eq!(a["actions"][0]["label"], "Entendido");
    assert_eq!(a["title"], "Build", "untouched fields are kept");

    ok(h, &["update", "build", "--clear-actions"]);
    assert!(show(h, "build").get("actions").is_none());

    ok(h, &["remove", "build"]);
    fails(h, &["show", "build"], "not_found");
    fails(h, &["update", "build", "--title", "x"], "not_found");
    fails(h, &["remove", "build"], "not_found");
}

#[test]
fn bad_input_is_rejected_with_clear_errors() {
    let home = TempHome::new();
    let h = home.path();
    fails(h, &["publish", "html", "--body", "<b>x</b>"], "invalid");
    fails(h, &["publish", "qr"], "invalid");
    fails(h, &["publish", "image", "does-not-exist.png"], "invalid");
    fails(h, &["publish", "message", "--body", "x", "--id", "../../etc/passwd"], "invalid");
    fails(h, &["publish", "message", "--body", "x", "--action", "run:Run:exec"], "invalid");
    fails(h, &["publish", "message", "--body", "x", "--action", "open:Open:open_url:file:///etc/passwd"], "invalid");
    fails(h, &["publish", "message", "--body", "x", "--action", "open:Open:open_url:javascript:alert(1)"], "invalid");

    // A text file posing as an image is refused and leaves nothing behind.
    let fake = h.join("fake.png");
    std::fs::write(&fake, "not really a png").unwrap();
    fails(h, &["publish", "image", fake.to_str().unwrap()], "invalid");
    assert_eq!(std::fs::read_dir(home.cfg.files_dir()).unwrap().count(), 0, "rejected image is not kept in the store");
    assert_eq!(ok(h, &["list", "--json"]), json!([]));
}

#[test]
fn file_size_limit_is_configurable() {
    let home = TempHome::new();
    let h = home.path();
    std::fs::write(h.join("config.json"), r#"{"max_file_bytes": 100, "max_payload_bytes": 64}"#).unwrap();
    let png = write_png(h, "pic.png", 64);
    fails(h, &["publish", "image", png.to_str().unwrap()], "too_large");
    fails(h, &["publish", "markdown", &fixture("report.md").to_string_lossy()], "too_large");
    ok(h, &["publish", "message", "--body", "small"]);
}

#[test]
fn publishing_reaches_a_running_viewer_over_ipc() {
    let home = TempHome::new();
    let h = home.path();
    // Stand-in for the viewer's event loop.
    let (tx, rx) = mpsc::channel::<ipc::IpcRequest>();
    ipc::spawn_server(&home.cfg, tx).unwrap();
    let cfg = home.cfg.clone();
    thread::spawn(move || {
        let mut repo = Repository::open(cfg).unwrap();
        for request in rx {
            let (response, _) = transport::handle(&mut repo, request.request);
            let _ = request.reply.send(response);
        }
    });

    let r = ok(h, &["publish", "qr", "--data", "exp://192.168.1.100:8081", "--title", "Expo QR", "--id", "expo"]);
    assert_eq!(r["delivered"], "viewer");
    let r = ok(h, &["update", "expo", "--data", "exp://10.0.0.2:8081"]);
    assert_eq!((r["delivered"].as_str(), r["revision"].as_u64()), (Some("viewer"), Some(2)));
    assert_eq!(show(h, "expo")["content"]["data"], "exp://10.0.0.2:8081");
    fails(h, &["publish", "qr", "--data", ""], "invalid");

    let doctor = run(h, &["doctor"]);
    assert!(String::from_utf8_lossy(&doctor.stdout).contains("viewer (ipc)    running"));
}

#[test]
fn an_answer_never_passes_to_a_new_artifact_with_the_same_id() {
    let home = TempHome::new();
    let h = home.path();
    let ask = |body: &str| ok(h, &["publish", "message", "--id", "deploy", "--body", body, "--action", "yes:Sí", "--action", "no:No"]);
    let answer = |index: usize| {
        let mut repo = Repository::open(home.cfg.clone()).unwrap();
        let artifact = repo.load("deploy").unwrap();
        actions::execute(&mut repo, &artifact, index, &|_| Ok(())).unwrap();
    };
    assert_eq!(ask("Deploy to staging?")["revision"], 1);
    answer(0);
    assert_eq!(ok(h, &["wait", "deploy", "--timeout", "5"])["action_id"], "yes");

    // Deleted, and the id used again for another question.
    ok(h, &["remove", "deploy"]);
    assert_eq!(ask("Deploy to production?")["revision"], 2);
    assert_eq!(run(h, &["wait", "deploy", "--timeout", "1"]).status.code(), Some(2), "nobody answered this one");
    answer(1);
    assert_eq!(ok(h, &["wait", "deploy", "--timeout", "5"])["action_id"], "no");
}

#[test]
fn wait_returns_the_users_response() {
    let home = TempHome::new();
    let h = home.path();
    ok(h, &["publish", "message", "--id", "ask", "--title", "Continue?", "--body", "?", "--action", "yes:Sí", "--action", "no:No"]);

    // Nobody answered yet.
    let out = run(h, &["wait", "ask", "--timeout", "1"]);
    assert_eq!(out.status.code(), Some(2), "timeout has its own exit code");

    // The user picks "Sí" in the viewer (same code path the TUI uses).
    let mut repo = Repository::open(home.cfg.clone()).unwrap();
    let artifact = repo.load("ask").unwrap();
    actions::execute(&mut repo, &artifact, 0, &|_| Ok(())).unwrap();

    let event = ok(h, &["wait", "ask", "--timeout", "5"]);
    assert_eq!(event["type"], "action_invoked");
    assert_eq!(event["artifact_id"], "ask");
    assert_eq!(event["action_id"], "yes");
    assert_eq!(event["agent_id"], "test-agent");

    // After the agent updates the artifact (a new question), old answers no longer count.
    ok(h, &["update", "ask", "--body", "And now?"]);
    assert_eq!(run(h, &["wait", "ask", "--timeout", "1"]).status.code(), Some(2));
    fails(h, &["wait", "missing", "--timeout", "1"], "not_found");

    // `events` lists everything, optionally filtered.
    repo.append_event(&build_event(&artifact, "artifact_dismissed", None)).unwrap();
    let out = run(h, &["events", "--artifact", "ask"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), 2);
    let out = run(h, &["events", "--artifact", "other"]);
    assert!(out.stdout.is_empty());
}

#[test]
fn diagrams_and_media_publish_and_are_validated() {
    let home = TempHome::new();
    let h = home.path();
    ok(h, &["publish", "mermaid", "--body", "flowchart LR\n  A --> B", "--id", "flow"]);
    assert_eq!(show(h, "flow")["content"]["text"], "flowchart LR\n  A --> B");
    fails(h, &["publish", "mermaid", "--body", "this is not mermaid"], "invalid");

    let scene = h.join("sketch.excalidraw");
    std::fs::write(&scene, r#"{"type":"excalidraw","elements":[{"type":"ellipse","x":0,"y":0,"width":40,"height":30}]}"#).unwrap();
    ok(h, &["publish", "excalidraw", scene.to_str().unwrap(), "--id", "sketch"]);
    assert_eq!(show(h, "sketch")["content"]["scene"]["elements"][0]["type"], "ellipse");

    // Media files are copied into the store and deleted with their artifact.
    let clip = h.join("clip.mp3");
    std::fs::write(&clip, b"ID3 not really audio").unwrap();
    ok(h, &["publish", "audio", clip.to_str().unwrap(), "--id", "song"]);
    let source = show(h, "song")["content"]["source"].as_str().unwrap().to_string();
    assert!(source.starts_with("media-") && source.ends_with(".mp3"));
    let stored = h.join("files").join(&source);
    assert!(stored.is_file());
    ok(h, &["remove", "song"]);
    assert!(!stored.exists());

    // A "video" that is really a script is refused, and leaves nothing behind.
    let script = h.join("evil.bat");
    std::fs::write(&script, b"echo pwned").unwrap();
    fails(h, &["publish", "video", script.to_str().unwrap()], "invalid");
    assert_eq!(std::fs::read_dir(h.join("files")).unwrap().count(), 0);
}

#[test]
fn secret_requests_never_carry_a_value() {
    let home = TempHome::new();
    let h = home.path();
    if !proyector::secrets::is_supported() {
        return;
    }
    let r = ok(h, &["secret", "request", "api-key", "--prompt", "Clave de la API"]);
    assert_eq!(r["id"], "secret-api-key");
    let artifact = show(h, "secret-api-key");
    assert_eq!(artifact["type"], "secret");
    assert_eq!(artifact["content"], json!({"name": "api-key", "prompt": "Clave de la API"}));
    fails(h, &["secret", "request", "../bad"], "invalid");
}

#[test]
fn galleries_keep_every_image_and_clean_up_after_themselves() {
    let home = TempHome::new();
    let h = home.path();
    let files = |h: &Path| std::fs::read_dir(h.join("files")).map(|d| d.count()).unwrap_or(0);
    let path = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
    let (a, b, c) = (path(write_png(h, "antes.png", 16)), path(write_png(h, "despues.png", 24)), path(write_png(h, "otra.png", 32)));

    ok(h, &["publish", "gallery", &a, &b, &c, "--id", "g", "--title", "Pantallas", "--caption", "Antes del cambio"]);
    let images = show(h, "g")["content"]["images"].clone();
    let captions: Vec<&str> = images.as_array().unwrap().iter().map(|i| i["caption"].as_str().unwrap()).collect();
    assert_eq!(captions, ["Antes del cambio", "despues", "otra"], "captions default to the file name");
    assert_eq!(files(h), 3);

    // Replacing it drops the pictures it no longer uses.
    ok(h, &["publish", "gallery", &a, &b, "--id", "g"]);
    assert_eq!(files(h), 2);

    // Through the JSON contract, by path.
    let contract = h.join("g.json");
    let json = json!({"type": "gallery", "id": "j", "content": {"images": [{"source": a, "caption": "A"}, {"source": b}]}});
    std::fs::write(&contract, json.to_string()).unwrap();
    ok(h, &["publish", "json", contract.to_str().unwrap()]);
    assert_eq!(files(h), 4);

    // All or nothing, and a failed republish must not touch the stored one.
    fails(h, &["publish", "gallery", &a, "missing.png"], "invalid");
    let stored = json!({"type": "gallery", "id": "j", "content": show(h, "j")["content"], "actions": [{"id": "x", "label": "X", "type": "exec"}]});
    std::fs::write(&contract, stored.to_string()).unwrap();
    fails(h, &["publish", "json", contract.to_str().unwrap()], "invalid");
    assert_eq!(files(h), 4);
    fails(h, &["publish", "image", &a, &b], "invalid");
    fails(h, &["update", "g", "--source", &a], "invalid");

    ok(h, &["remove", "g"]);
    ok(h, &["remove", "j"]);
    assert_eq!(files(h), 0);
}

/// Install an extension that runs `script` with the platform's shell.
fn install(home: &Path, name: &str, script: &str, timeout: u64) {
    let dir = home.join("extensions").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let command = if cfg!(windows) {
        std::fs::write(dir.join("run.ps1"), script).unwrap();
        json!(["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "run.ps1"])
    } else {
        std::fs::write(dir.join("run.sh"), script).unwrap();
        json!(["sh", "run.sh"])
    };
    let manifest = json!({"command": command, "description": "Prueba", "timeout_seconds": timeout});
    std::fs::write(dir.join("extension.json"), manifest.to_string()).unwrap();
}

#[test]
fn extensions_turn_their_own_types_into_built_in_ones() {
    let home = TempHome::new();
    let h = home.path();
    let pick = |windows: &'static str, unix: &'static str| if cfg!(windows) { windows } else { unix };

    // The published text arrives on stdin; the answer is a built-in type.
    install(
        h,
        "shout",
        pick(
            "$t = [Console]::In.ReadToEnd().Trim().ToUpper(); @{type='message'; content=@{body=\"$env:PROYECTOR_TYPE $t\"}} | ConvertTo-Json -Compress",
            "t=$(tr a-z A-Z); printf '{\"type\":\"message\",\"content\":{\"body\":\"%s %s\"}}' \"$PROYECTOR_TYPE\" \"$t\"",
        ),
        30,
    );
    ok(h, &["publish", "shout", "--body", "hola", "--id", "s", "--action", "ok:Vale"]);
    let a = show(h, "s");
    assert_eq!((a["type"].as_str(), a["content"]["body"].as_str()), (Some("message"), Some("shout HOLA")));
    assert_eq!((a["title"].as_str(), a["actions"][0]["id"].as_str()), (Some("shout"), Some("ok")), "flags still apply");

    // Images it leaves in PROYECTOR_OUT are copied, then the directory goes away.
    let png = write_png(h, "pic.png", 16);
    install(
        h,
        "copy",
        pick(
            "Copy-Item $env:PROYECTOR_SOURCE \"$env:PROYECTOR_OUT/a.png\"; '{\"type\":\"gallery\",\"content\":{\"images\":[{\"source\":\"a.png\"}]}}'",
            "cp \"$PROYECTOR_SOURCE\" \"$PROYECTOR_OUT/a.png\"; echo '{\"type\":\"gallery\",\"content\":{\"images\":[{\"source\":\"a.png\"}]}}'",
        ),
        30,
    );
    ok(h, &["publish", "copy", png.to_str().unwrap(), "--id", "c"]);
    assert_eq!(show(h, "c")["title"], "pic.png");
    assert!(show(h, "c")["content"]["images"][0]["source"].as_str().unwrap().starts_with("img-"));
    let left = std::fs::read_dir(h).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("tmp-")).count();
    assert_eq!(left, 0);

    // What goes wrong is reported, and nothing is published.
    install(h, "broken", pick("[Console]::Error.WriteLine('falta el token'); exit 3", "echo 'falta el token' >&2; exit 3"), 30);
    let out = run(h, &["publish", "broken"]);
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("falta el token"), "{out:?}");
    install(h, "chatty", "echo hola", 30);
    fails(h, &["publish", "chatty"], "invalid");
    install(h, "nested", pick("'{\"type\":\"shout\",\"content\":{}}'", "echo '{\"type\":\"shout\",\"content\":{}}'"), 30);
    fails(h, &["publish", "nested"], "invalid");
    install(h, "slow", pick("Start-Sleep 20", "sleep 20"), 1);
    let started = std::time::Instant::now();
    fails(h, &["publish", "slow"], "invalid");
    assert!(started.elapsed().as_secs() < 10, "stopped at its time limit");

    // Built-in types cannot be replaced, and the list says so.
    install(h, "message", "echo no", 30);
    ok(h, &["publish", "message", "--body", "normal", "--id", "m"]);
    assert_eq!(show(h, "m")["content"]["body"], "normal");
    fails(h, &["publish", "nope"], "invalid");
    let found = ok(h, &["extensions", "--json"]);
    let find = |name: &str| found.as_array().unwrap().iter().find(|e| e["name"] == name).unwrap().clone();
    assert_eq!(find("shout")["description"], "Prueba");
    assert!(find("message")["error"].as_str().unwrap().contains("built in"));
}

#[test]
fn share_writes_one_page_that_carries_everything_and_nothing_private() {
    let home = TempHome::new();
    let h = home.path();
    let page = |id: &str| {
        let path = h.join(format!("{id}.html"));
        let r = ok(h, &["share", id, "--output", path.to_str().unwrap()]);
        assert_eq!(r["bytes"], json!(std::fs::metadata(&path).unwrap().len()));
        std::fs::read_to_string(path).unwrap()
    };
    let (a, b) = (write_png(h, "a.png", 32), write_png(h, "b.png", 48));
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
    ok(h, &["publish", "gallery", a, b, "--caption", "Before <1>", "--caption", "After", "--id", "g", "--title", "A & B",
        "--status", "internal-state", "--action", "go:Secret button"]);
    let html = page("g");
    assert_eq!(html.matches("src=\"data:image/png;base64,").count(), 2);
    assert!(html.contains("<h1>A &amp; B</h1>") && html.contains("Before &lt;1&gt;"));
    for private in ["cli-test", "test-agent", "internal-state", "Secret button"] {
        assert!(!html.contains(private), "{private} leaked");
    }
    assert!(html.contains("default-src 'none'") && !html.contains("src=\"http") && !html.contains("href=\"http"));

    // Every other type makes a page too.
    let f = |name: &str| fixture(name).to_string_lossy().into_owned();
    ok(h, &["publish", "markdown", &f("report.md"), "--id", "md"]);
    ok(h, &["publish", "message", "--body", "Done", "--level", "success", "--id", "msg"]);
    ok(h, &["publish", "qr", "--data", "https://example.com", "--id", "qr"]);
    ok(h, &["publish", "code", "--body", "fn main() {}", "--language", "rust", "--id", "code"]);
    ok(h, &["publish", "mermaid", "--body", "flowchart LR; A-->B", "--id", "mermaid"]);
    ok(h, &["publish", "chart", "--point", "a=1", "--point", "b=2", "--style", "line", "--id", "chart"]);
    ok(h, &["publish", "image", a, "--id", "img"]);
    for id in ["md", "msg", "qr", "code", "mermaid", "chart", "img"] {
        assert!(page(id).trim_end().ends_with("</html>"), "{id}");
    }

    // Its own page is refreshed; someone else's file is left alone.
    page("g");
    let other = h.join("index.html");
    std::fs::write(&other, "<html>mine</html>").unwrap();
    fails(h, &["share", "g", "--output", other.to_str().unwrap()], "io");
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "<html>mine</html>");

    let secret = h.join("secret.json");
    std::fs::write(&secret, r#"{"id":"s","type":"secret","title":"T","content":{"name":"tok"}}"#).unwrap();
    ok(h, &["publish", "json", secret.to_str().unwrap()]);
    fails(h, &["share", "s"], "invalid");
    fails(h, &["share", "nope"], "not_found");
    let left: Vec<_> = std::fs::read_dir(h).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "part")).collect();
    assert!(left.is_empty(), "{left:?}");
}
