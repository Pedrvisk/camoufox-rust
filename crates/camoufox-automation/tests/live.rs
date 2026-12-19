//! Live run against a real Camoufox (needs `camoufox fetch`):
//! `cargo test -p camoufox-automation --test live -- --ignored`.

use std::sync::Arc;

use camoufox_automation::model::RunStatus;
use camoufox_automation::runner::RunOptions;
use camoufox_automation::secrets::SecretBox;
use camoufox_automation::store::SqliteAutomationStore;
use camoufox_automation::AutomationService;

/// The tests share `CAMOUFOX_AUTOMATION_DIR`: run them one at a time.
static LIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread")]
#[ignore = "launches Camoufox"]
async fn script_drives_a_real_browser() {
    let _one_at_a_time = LIVE.lock().await;
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("CAMOUFOX_AUTOMATION_DIR", dir.path());
    let svc = AutomationService::with_store(
        Arc::new(SqliteAutomationStore::open_in_memory().unwrap()),
        SecretBox::from_key(&[5u8; 32]).unwrap(),
    );
    let script = r##"
        config(#{ id: "live", timeout: "90s" });
        let page = browser.new_page();
        // No '#' in the data: URL, it would start a fragment and cut the HTML.
        page.navigate("data:text/html,<h1 id='t'>Hello</h1><input id='q'><a href='x1'>a</a><a href='x2'>b</a>");
        page.locator("#q").fill("typed");
        emit("value", page.locator("#q").input_value());
        emit("title", page.locator("#t").inner_text());
        emit("links", page.locator("a").count());
        page.screenshot("live");
    "##;
    svc.add_script(script, None, None).await.unwrap();
    let run = svc.run_now("live", RunOptions::default()).await.unwrap();
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    assert_eq!(run.outputs["title"], serde_json::json!("Hello"));
    assert_eq!(run.outputs["value"], serde_json::json!("typed"));
    assert_eq!(run.outputs["links"], serde_json::json!(2));
    let files = svc.store().list_artifacts(&run.id).await.unwrap();
    assert!(std::fs::metadata(&files[0].path).unwrap().len() > 100);
}

/// Pages served by `serve()`: a page whose numbers arrive late by fetch, an
/// iframe, a popup link, a file input that offers its upload back as a
/// download, and a red box far down the page for the element screenshot.
const MAIN: &str = r#"<!doctype html><title>more</title>
<p id="late">waiting</p>
<iframe id="widget" srcdoc="<b class='v'>inside frame</b>"></iframe>
<a id="open" href="/popup" target="_blank">open</a>
<input type="file" id="file">
<a id="save" download="shout.txt">save</a>
<div style="height:2000px"></div>
<div id="box" style="width:300px;height:150px;background:rgb(255,0,0)"></div>
<script>
  setTimeout(() => fetch('/slow').then(r => r.text()).then(t => {
    document.querySelector('#late').textContent = t;
  }), 300);
  document.querySelector('#file').addEventListener('change', async e => {
    const text = await e.target.files[0].text();
    const link = document.querySelector('#save');
    link.href = URL.createObjectURL(new Blob([text.toUpperCase()], {type: 'text/plain'}));
    link.click();
  });
</script>"#;

fn serve() -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body = match path.as_str() {
                    "/slow" => {
                        std::thread::sleep(std::time::Duration::from_millis(1200));
                        "loaded late".to_string()
                    }
                    "/popup" => "<!doctype html><title>popup</title><h1>popup page</h1>".into(),
                    _ => MAIN.to_string(),
                };
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    base
}

/// Fraction of pixels in a PNG that are pure-ish red.
fn red_fraction(path: &str) -> (u32, u32, f64) {
    let decoder = png::Decoder::new(std::fs::File::open(path).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let channels = info.color_type.samples();
    let pixels = buf[..info.buffer_size()].chunks(channels);
    let total = (info.width * info.height) as f64;
    let red = pixels
        .filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
        .count() as f64;
    (info.width, info.height, red / total)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "launches Camoufox"]
async fn network_idle_tabs_frames_files_live() {
    let _one_at_a_time = LIVE.lock().await;
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("CAMOUFOX_AUTOMATION_DIR", dir.path());
    let upload = dir.path().join("upload.txt");
    std::fs::write(&upload, "hello upload\n").unwrap();
    let svc = AutomationService::with_store(
        Arc::new(SqliteAutomationStore::open_in_memory().unwrap()),
        SecretBox::from_key(&[6u8; 32]).unwrap(),
    );
    let script = r##"
        config(#{ id: "live_more", timeout: "150s", vars: #{ base: "", upload: "" } });
        let page = browser.new_page();
        page.navigate(`${vars.base}/main`);
        page.wait_for_network_idle(20000);
        emit("late", page.locator("#late").inner_text());

        let frame = page.frame("#widget");
        emit("frame_text", frame.locator(".v").inner_text());

        page.locator("#box").screenshot("box");
        page.screenshot("viewport");

        page.locator("#open").click();
        let popup = browser.wait_for_popup(20000);
        popup.wait_for_selector("h1", 20000);
        emit("popup_title", popup.evaluate("document.title"));
        emit("tabs", browser.pages().len());
        page.bring_to_front();

        page.locator("#file").set_input_files(vars.upload);
        let file = browser.wait_for_download(30000);
        emit("download", file);
    "##;
    svc.add_script(script, None, None).await.unwrap();
    let mut opts = RunOptions::default();
    opts.vars.insert("base".into(), serde_json::json!(serve()));
    opts.vars.insert(
        "upload".into(),
        serde_json::json!(upload.display().to_string()),
    );
    let run = svc.run_now("live_more", opts).await.unwrap();
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    assert_eq!(run.outputs["late"], serde_json::json!("loaded late"));
    assert_eq!(run.outputs["frame_text"], serde_json::json!("inside frame"));
    assert_eq!(run.outputs["popup_title"], serde_json::json!("popup"));
    assert_eq!(run.outputs["tabs"], serde_json::json!(2));
    assert_eq!(
        run.outputs["download"]["name"],
        serde_json::json!("shout.txt")
    );
    let files = svc.store().list_artifacts(&run.id).await.unwrap();
    let find = |name: &str| files.iter().find(|f| f.name == name).unwrap().path.clone();

    // The element screenshot is the red box only (any device pixel ratio).
    let (w, h, red) = red_fraction(&find("box"));
    assert!((w as f64 / h as f64 - 2.0).abs() < 0.1, "box is {w}x{h}");
    assert!(red > 0.9, "box screenshot is {:.0}% red", red * 100.0);
    // The viewport screenshot follows the scroll position (the box was
    // scrolled into view, 2000px down).
    let (_, _, red) = red_fraction(&find("viewport"));
    assert!(red > 0.01, "viewport screenshot shows no red box");

    let text = std::fs::read_to_string(find("shout")).unwrap();
    assert_eq!(text.trim(), "HELLO UPLOAD");
}
