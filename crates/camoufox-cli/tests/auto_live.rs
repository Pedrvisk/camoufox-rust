//! Live tests of `camoufox auto run` and `camoufox auto serve` against the
//! real Camoufox (needs `camoufox fetch`). Run them with
//! `cargo test -p camoufox-cli --features automation --test auto_live -- --ignored`.
//!
//! Each test drives the `camoufox` binary in a temporary data directory, with
//! a small local HTTP server standing in for both the page and the API the
//! script calls.

#![cfg(feature = "automation")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = "<!doctype html><title>live</title>\
    <h1 id='t'>Hello automation</h1><input id='q'><a href='/x1'>a</a><a href='/x2'>b</a>";

/// A request the local server received.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    body: String,
}

/// Serves `PAGE` on `/page` and echoes JSON on `/api`; remembers every request.
struct LocalServer {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl LocalServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = log.clone();
                std::thread::spawn(move || {
                    let _ = handle(stream, &log);
                });
            }
        });
        Self { base, seen }
    }

    fn api_calls(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.path.starts_with("/api"))
            .cloned()
            .collect()
    }
}

fn handle(stream: TcpStream, log: &Mutex<Vec<Seen>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut length = 0usize;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let body = String::from_utf8_lossy(&body).to_string();
    log.lock().unwrap().push(Seen {
        method: method.clone(),
        path: path.clone(),
        body: body.clone(),
    });
    let (content_type, payload) = if path.starts_with("/api") {
        let received: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        (
            "application/json",
            serde_json::json!({ "ok": true, "method": method, "received": received }).to_string(),
        )
    } else if path.starts_with("/page") {
        ("text/html; charset=utf-8", PAGE.to_string())
    } else {
        ("text/plain", String::new())
    };
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )?;
    stream.flush()
}

/// The script both tests run: page, locators, screenshot, then an API call.
fn script(id: &str, schedule: &str, base: &str) -> String {
    format!(
        r##"config(#{{ id: "{id}", {schedule} timeout: "120s", vars: #{{ base: "{base}" }} }});
let page = browser.new_page();
page.navigate(`${{vars.base}}/page`);
let title = page.locator("#t").inner_text();
page.locator("#q").fill("typed");
emit("title", title);
emit("value", page.locator("#q").input_value());
emit("links", page.locator("a").count());
page.screenshot("{id}");
let r = http_request(#{{ method: "POST", url: `${{vars.base}}/api`, json: #{{ from: "{id}", title: title }} }});
if !r.ok {{ fail(`api answered ${{r.status}}`); }}
emit("api", r.json.received);
"##
    )
}

fn camoufox(data_dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_camoufox"));
    cmd.env("CAMOUFOX_AUTOMATION_DIR", data_dir)
        .env_remove("CAMOUFOX_AUTOMATION_STORE")
        // The script's HTTP calls go straight to the local server.
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .arg("auto");
    cmd
}

fn output(cmd: &mut Command) -> Output {
    let out = cmd.output().expect("camoufox binary runs");
    if !out.status.success() {
        panic!(
            "{cmd:?} failed ({}):\n{}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    out
}

fn stdout(cmd: &mut Command) -> String {
    String::from_utf8_lossy(&output(cmd).stdout).to_string()
}

/// Ids of the runs `auto history <id>` lists with this status.
fn runs_with_status(data_dir: &Path, id: &str, status: &str) -> Vec<String> {
    stdout(camoufox(data_dir).args(["history", id, "--status", status]))
        .lines()
        .skip(1)
        .filter(|l| l.contains(status))
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}

/// Checks everything the run saved in its history.
fn check_saved_run(data_dir: &Path, run_id: &str, id: &str, base: &str) {
    let json: serde_json::Value = serde_json::from_str(&stdout(
        camoufox(data_dir).args(["show-run", run_id, "--json"]),
    ))
    .unwrap();
    let run = &json["run"];
    assert_eq!(run["status"], "succeeded", "{json:#}");
    assert_eq!(run["outputs"]["title"], "Hello automation");
    assert_eq!(run["outputs"]["value"], "typed");
    assert_eq!(run["outputs"]["links"], 2);
    assert_eq!(run["outputs"]["api"]["from"], id);
    assert_eq!(run["outputs"]["api"]["title"], "Hello automation");

    let events = json["events"].as_array().unwrap();
    let http = events
        .iter()
        .find(|e| e["kind"] == "http")
        .unwrap_or_else(|| panic!("no http event in {json:#}"));
    assert_eq!(http["data"]["method"], "POST");
    assert_eq!(http["data"]["status"], 200);
    assert_eq!(http["data"]["url"], format!("{base}/api"));

    let artifacts = json["artifacts"].as_array().unwrap();
    let shot = artifacts
        .iter()
        .find(|a| a["name"] == id)
        .unwrap_or_else(|| panic!("no screenshot in {json:#}"));
    assert_eq!(shot["kind"], "screenshot");
    let path = shot["path"].as_str().unwrap();
    assert!(std::fs::metadata(path).unwrap().len() > 100, "{path}");
}

#[test]
#[ignore = "launches Camoufox"]
fn auto_run_drives_a_real_browser_and_saves_the_run() {
    let data = tempfile::tempdir().unwrap();
    let server = LocalServer::start();
    let file = data.path().join("cli_run.rhai");
    // The URL comes in through --var, as a user would pass it.
    std::fs::write(&file, script("cli_run", "", "")).unwrap();

    let out = stdout(camoufox(data.path()).args([
        "run",
        file.to_str().unwrap(),
        "--var",
        &format!("base={}", server.base),
    ]));
    assert!(out.contains("succeeded"), "{out}");

    let calls = server.api_calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].method, "POST");
    assert!(calls[0].body.contains("cli_run"), "{calls:?}");

    let runs = runs_with_status(data.path(), "cli_run", "succeeded");
    assert_eq!(runs.len(), 1, "{runs:?}");
    check_saved_run(data.path(), &runs[0], "cli_run", &server.base);
}

/// Kills the daemon even when an assertion fails.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "launches Camoufox"]
fn auto_serve_runs_a_watched_script_on_schedule() {
    let data = tempfile::tempdir().unwrap();
    let watch = data.path().join("scripts");
    std::fs::create_dir_all(&watch).unwrap();
    let server = LocalServer::start();
    // A single run a few seconds after the daemon picks the file up.
    let at = jiff::Timestamp::now() + jiff::SignedDuration::from_secs(15);
    let once = at
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .strftime("%Y-%m-%dT%H:%M:%S")
        .to_string();
    let schedule = format!(r#"once: "{once}", timezone: "UTC","#);
    std::fs::write(
        watch.join("cli_serve.rhai"),
        script("cli_serve", &schedule, &server.base),
    )
    .unwrap();

    let log = data.path().join("serve.log");
    let mut daemon = Daemon(
        camoufox(data.path())
            .args(["serve", "--watch", watch.to_str().unwrap()])
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );

    // Wait for the scheduled run to finish and be saved.
    let deadline = Instant::now() + Duration::from_secs(180);
    let run_id = loop {
        if let Some(id) = runs_with_status(data.path(), "cli_serve", "succeeded").pop() {
            break id;
        }
        if let Ok(Some(status)) = daemon.0.try_wait() {
            panic!(
                "auto serve exited ({status}):\n{}",
                std::fs::read_to_string(&log).unwrap_or_default()
            );
        }
        let failed = runs_with_status(data.path(), "cli_serve", "failed");
        assert!(
            failed.is_empty(),
            "scheduled run failed: {}\n{}",
            failed.join(", "),
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        assert!(
            Instant::now() < deadline,
            "no successful run in time; daemon output:\n{}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_secs(2));
    };
    drop(daemon);

    let history = stdout(camoufox(data.path()).args(["history", "cli_serve"]));
    assert!(history.contains("schedule"), "{history}");
    let calls = server.api_calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].body.contains("cli_serve"), "{calls:?}");
    check_saved_run(data.path(), &run_id, "cli_serve", &server.base);
}

#[test]
#[ignore = "launches Camoufox"]
fn auto_run_dry_run_loads_the_page_but_sends_nothing() {
    let data = tempfile::tempdir().unwrap();
    let server = LocalServer::start();
    let file = data.path().join("cli_dry.rhai");
    // A dry run answers http_request with `json: ()`, so skip reading it.
    let body = script("cli_dry", "", &server.base).replace(
        r#"emit("api", r.json.received);"#,
        r#"emit("dry", dry_run());"#,
    );
    std::fs::write(&file, body).unwrap();

    let out = stdout(camoufox(data.path()).args(["run", file.to_str().unwrap(), "--dry-run"]));
    assert!(out.contains("dry run: would send POST"), "{out}");
    assert!(out.contains("no HTTP call or webhook was sent"), "{out}");
    assert!(server.api_calls().is_empty(), "{:?}", server.api_calls());
    // The browser still loaded the page from the server.
    assert!(server
        .seen
        .lock()
        .unwrap()
        .iter()
        .any(|s| s.path.starts_with("/page")));

    let runs = runs_with_status(data.path(), "cli_dry", "succeeded");
    assert_eq!(runs.len(), 1, "{runs:?}");
    let json: serde_json::Value = serde_json::from_str(&stdout(
        camoufox(data.path()).args(["show-run", &runs[0], "--json"]),
    ))
    .unwrap();
    assert_eq!(json["run"]["outputs"]["dry"], true);
    assert_eq!(json["run"]["outputs"]["title"], "Hello automation");
}
