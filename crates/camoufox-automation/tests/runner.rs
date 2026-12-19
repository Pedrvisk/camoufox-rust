//! Runs real scripts against a mock browser and a local HTTP server.

use std::path::Path;
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use camoufox_automation::model::{EventKind, RunStatus};
use camoufox_automation::runner::{DriverFactory, RunOptions};
use camoufox_automation::script::driver::{BrowserDriver, DriverResult, PageDriver, Target};
use camoufox_automation::secrets::SecretBox;
use camoufox_automation::store::SqliteAutomationStore;
use camoufox_automation::AutomationService;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Default)]
struct MockPage {
    calls: Mutex<Vec<String>>,
}

impl MockPage {
    fn log(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
}

impl PageDriver for MockPage {
    fn navigate(&self, url: &str, _: Option<Duration>) -> DriverResult<()> {
        self.log(format!("navigate {url}"));
        Ok(())
    }
    fn reload(&self) -> DriverResult<()> {
        Ok(())
    }
    fn url(&self) -> String {
        "https://shop.example/".into()
    }
    fn content(&self) -> DriverResult<String> {
        Ok("<html></html>".into())
    }
    fn evaluate(&self, _: &str) -> DriverResult<serde_json::Value> {
        Ok(serde_json::json!({"title": "Shop", "n": 2}))
    }
    fn screenshot(&self, path: &Path) -> DriverResult<()> {
        std::fs::write(path, b"\x89PNG fake").map_err(|e| e.to_string())
    }
    fn press(&self, _: &str) -> DriverResult<()> {
        Ok(())
    }
    fn type_text(&self, _: &str) -> DriverResult<()> {
        Ok(())
    }
    fn set_viewport_size(&self, _: u32, _: u32) -> DriverResult<()> {
        Ok(())
    }
    fn cookies(&self) -> DriverResult<serde_json::Value> {
        Ok(serde_json::json!([]))
    }
    fn solve_cloudflare(&self, _: Duration) -> DriverResult<String> {
        Ok("none".into())
    }
    fn close(&self) -> DriverResult<()> {
        Ok(())
    }
    fn click(&self, t: &Target) -> DriverResult<()> {
        if t.selector == "#missing" {
            return Err("element not found".into());
        }
        self.log(format!("click {t}"));
        Ok(())
    }
    fn dblclick(&self, _: &Target) -> DriverResult<()> {
        Ok(())
    }
    fn hover(&self, _: &Target) -> DriverResult<()> {
        Ok(())
    }
    fn fill(&self, t: &Target, text: &str) -> DriverResult<()> {
        self.log(format!("fill {t} {text}"));
        Ok(())
    }
    fn type_into(&self, _: &Target, _: &str) -> DriverResult<()> {
        Ok(())
    }
    fn press_on(&self, _: &Target, _: &str) -> DriverResult<()> {
        Ok(())
    }
    fn inner_text(&self, t: &Target) -> DriverResult<String> {
        Ok(format!("text of {t}"))
    }
    fn text_content(&self, _: &Target) -> DriverResult<Option<String>> {
        Ok(None)
    }
    fn input_value(&self, _: &Target) -> DriverResult<String> {
        Ok(String::new())
    }
    fn get_attribute(&self, t: &Target, name: &str) -> DriverResult<Option<String>> {
        Ok(Some(format!("{name}-{}", t.nth.unwrap_or(-9))))
    }
    fn is_visible(&self, _: &Target) -> DriverResult<bool> {
        Ok(true)
    }
    fn count(&self, _: &Target) -> DriverResult<usize> {
        Ok(3)
    }
    fn wait_for(&self, _: &Target, _: &str) -> DriverResult<()> {
        Ok(())
    }
}

#[derive(Default)]
struct MockBrowser {
    page: Arc<MockPage>,
    launched: Mutex<bool>,
}

impl BrowserDriver for MockBrowser {
    fn new_page(&self) -> DriverResult<Arc<dyn PageDriver>> {
        *self.launched.lock().unwrap() = true;
        Ok(self.page.clone())
    }
    fn persona_id(&self) -> Option<String> {
        None
    }
    fn last_page(&self) -> Option<Arc<dyn PageDriver>> {
        (*self.launched.lock().unwrap()).then(|| self.page.clone() as Arc<dyn PageDriver>)
    }
    fn close(&self) {}
}

fn setup() -> (AutomationService, Arc<MockBrowser>) {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let dir =
            std::env::temp_dir().join(format!("camoufox-automation-test-{}", std::process::id()));
        std::env::set_var("CAMOUFOX_AUTOMATION_DIR", dir);
    });
    let browser = Arc::new(MockBrowser::default());
    let b = browser.clone();
    let factory: DriverFactory = Arc::new(move |_, _| {
        let b = b.clone();
        Box::pin(async move { Ok(b as Arc<dyn BrowserDriver>) })
    });
    let svc = AutomationService::with_store(
        Arc::new(SqliteAutomationStore::open_in_memory().unwrap()),
        SecretBox::from_key(&[9u8; 32]).unwrap(),
    )
    .with_driver_factory(factory);
    (svc, browser)
}

/// Tiny HTTP server: answers every request with a JSON echo of the
/// request line and body; returns its base URL.
async fn echo_server() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let mut len = 0;
                // Read headers, then the body by Content-Length.
                loop {
                    let n = sock.read(&mut buf[len..]).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    len += n;
                    let text = String::from_utf8_lossy(&buf[..len]).to_string();
                    if let Some(idx) = text.find("\r\n\r\n") {
                        let cl = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if len >= idx + 4 + cl {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf[..len]).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                let status = if line.contains("/fail") {
                    "500 Internal Server Error"
                } else {
                    "200 OK"
                };
                let resp_body = serde_json::json!({"line": line, "body": body}).to_string();
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_steps_outputs_and_result() {
    let (svc, browser) = setup();
    let script = r##"
        config(#{ id: "shop", vars: #{ query: "shoes" } });
        let page = browser.new_page();
        page.navigate("https://shop.example/");
        page.locator("#q").fill(vars.query);
        page.locator("button").click();
        let n = page.locator(".item").count();
        let items = [];
        for i in 0..n {
            items.push(page.locator(".item").nth(i).get_attribute("data-id"));
        }
        emit("items", items);
        emit("title", page.evaluate("document.title").title);
        page.screenshot("result");
        log(`found ${n}`);
        n * 10
    "##;
    svc.add_script(script, None, None).await.unwrap();
    let run = svc.run_now("shop", RunOptions::default()).await.unwrap();
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    assert_eq!(run.result, Some(serde_json::json!(30)));
    assert_eq!(
        run.outputs["items"],
        serde_json::json!(["data-id-0", "data-id-1", "data-id-2"])
    );
    assert_eq!(run.outputs["title"], serde_json::json!("Shop"));

    let calls = browser.page.calls.lock().unwrap().clone();
    assert_eq!(calls[0], "navigate https://shop.example/");
    assert_eq!(calls[1], "fill #q shoes");
    assert_eq!(calls[2], "click button");

    let events = svc.events(&run.id, 0).await.unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == EventKind::Step && e.message == "fill #q"));
    assert!(events
        .iter()
        .any(|e| e.kind == EventKind::Log && e.message == "found 3"));
    assert!(events.first().unwrap().message.starts_with("run started"));
    assert!(events.last().unwrap().message.starts_with("run succeeded"));
    let artifacts = svc.store().list_artifacts(&run.id).await.unwrap();
    assert_eq!(artifacts.len(), 1);
    assert!(Path::new(&artifacts[0].path).exists());

    let record = svc.get("shop").await.unwrap();
    assert_eq!(record.last_status, Some(RunStatus::Succeeded));
}

#[tokio::test(flavor = "multi_thread")]
async fn failing_step_fails_the_run_with_screenshot() {
    let (svc, _) = setup();
    svc.add_script(
        r##"config(#{ id: "bad" });
           let page = browser.new_page();
           page.locator("#missing").click();
           log("never");"##,
        None,
        None,
    )
    .await
    .unwrap();
    let run = svc.run_now("bad", RunOptions::default()).await.unwrap();
    assert_eq!(run.status, RunStatus::Failed);
    let err = run.error.unwrap();
    assert!(err.contains("click #missing: element not found"), "{err}");
    assert!(err.contains("line 3"), "{err}");
    let artifacts = svc.store().list_artifacts(&run.id).await.unwrap();
    assert_eq!(artifacts[0].name, "error");
    let events = svc.events(&run.id, 0).await.unwrap();
    assert!(!events.iter().any(|e| e.message == "never"));
}

#[tokio::test(flavor = "multi_thread")]
async fn fail_and_no_browser_needed() {
    let (svc, browser) = setup();
    svc.add_script(
        r##"config(#{ id: "f" }); fail("price missing");"##,
        None,
        None,
    )
    .await
    .unwrap();
    let run = svc.run_now("f", RunOptions::default()).await.unwrap();
    assert_eq!(run.status, RunStatus::Failed);
    assert!(run.error.unwrap().starts_with("price missing"));
    // No page was opened, so no browser and no error screenshot.
    assert!(!*browser.launched.lock().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn timeout_stops_the_script() {
    let (svc, _) = setup();
    svc.add_script(
        r##"config(#{ id: "slow", timeout: "1s" }); sleep(30000); log("never");"##,
        None,
        None,
    )
    .await
    .unwrap();
    let started = std::time::Instant::now();
    let run = svc.run_now("slow", RunOptions::default()).await.unwrap();
    assert_eq!(run.status, RunStatus::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test(flavor = "multi_thread")]
async fn http_request_with_secret_is_redacted() {
    let (svc, _) = setup();
    let base = echo_server().await;
    svc.set_secret("token", "s3cr3t-token").await.unwrap();
    let script = format!(
        r##"config(#{{ id: "api" }});
        let tok = secret("token");
        let r = http_request(#{{
            method: "POST",
            url: `{base}/bot${{tok}}/send`,
            headers: #{{ Authorization: `Bearer ${{tok}}` }},
            json: #{{ text: "hello", n: 2 }},
        }});
        if !r.ok {{ fail("bad status"); }}
        emit("echo", r.json.body);
        log(`token is ${{tok}}`);
        let bad = http_request(#{{ url: `{base}/fail` }});
        emit("bad_status", bad.status);
        "##
    );
    svc.add_script(&script, None, None).await.unwrap();
    let run = svc.run_now("api", RunOptions::default()).await.unwrap();
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    let echo: serde_json::Value =
        serde_json::from_str(run.outputs["echo"].as_str().unwrap()).unwrap();
    assert_eq!(echo, serde_json::json!({"text": "hello", "n": 2}));
    assert_eq!(run.outputs["bad_status"], serde_json::json!(500));

    let events = svc.events(&run.id, 0).await.unwrap();
    let all = serde_json::to_string(&events).unwrap();
    assert!(!all.contains("s3cr3t-token"), "secret leaked: {all}");
    assert!(all.contains("/bot***/send"));
    assert!(events.iter().any(|e| e.message == "token is ***"));
    assert!(events
        .iter()
        .any(|e| e.kind == EventKind::Http && e.message.ends_with("-> 200")));
}

#[tokio::test(flavor = "multi_thread")]
async fn state_survives_between_runs_and_vars_override() {
    let (svc, _) = setup();
    svc.add_script(
        r##"config(#{ id: "counter", vars: #{ step: 1 } });
           let n = state_get("n") ?? 0;
           n += vars.step;
           state_set("n", n);
           n"##,
        None,
        None,
    )
    .await
    .unwrap();
    let first = svc.run_now("counter", RunOptions::default()).await.unwrap();
    assert_eq!(first.result, Some(serde_json::json!(1)));
    let mut opts = RunOptions::default();
    opts.vars.insert("step".into(), serde_json::json!(5));
    let second = svc.run_now("counter", opts).await.unwrap();
    assert_eq!(second.result, Some(serde_json::json!(6)));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_secret_is_a_clear_error() {
    let (svc, _) = setup();
    svc.add_script(r##"config(#{ id: "s" }); secret("nope");"##, None, None)
        .await
        .unwrap();
    let run = svc.run_now("s", RunOptions::default()).await.unwrap();
    assert!(run.error.unwrap().contains("camoufox auto secret set nope"));
}

/// Example name, vars pointed at the echo server, expected error.
type Case = (
    &'static str,
    &'static [(&'static str, &'static str)],
    Option<&'static str>,
);

/// The example automations run end to end against the mock page.
#[tokio::test(flavor = "multi_thread")]
async fn example_automations_run_on_mock() {
    let (svc, _) = setup();
    let base = echo_server().await;
    svc.set_secret("portal_password", "pw").await.unwrap();
    svc.set_secret("api_token", "tok").await.unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/automation");
    let cases: [Case; 6] = [
        ("daily_screenshot", &[], None),
        ("hello_http", &[("url", "")], None),
        ("login_with_secret", &[], None),
        ("cloudflare_check", &[], None),
        ("scrape_to_api", &[("api", "")], None),
        ("price_watch", &[("notify_url", "")], None),
    ];
    for (name, vars, expected_error) in cases {
        let (record, _) = svc
            .add_file(&dir.join(format!("{name}.rhai")))
            .await
            .unwrap();
        let mut opts = RunOptions::default();
        for (k, _) in vars {
            opts.vars
                .insert(k.to_string(), serde_json::Value::String(base.clone()));
        }
        let run = svc.run_now(&record.id, opts).await.unwrap();
        match expected_error {
            None => assert_eq!(run.status, RunStatus::Succeeded, "{name}: {:?}", run.error),
            Some(text) => assert!(
                run.error.as_deref().unwrap_or("").contains(text),
                "{name}: {:?}",
                run.error
            ),
        }
    }
}
