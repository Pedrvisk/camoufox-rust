//! on_failure / on_success / on_recovered webhooks and retention.

use std::sync::{Arc, Mutex};

use camoufox_automation::model::{RunFilter, RunStatus, Trigger};
use camoufox_automation::runner::RunOptions;
use camoufox_automation::secrets::SecretBox;
use camoufox_automation::store::SqliteAutomationStore;
use camoufox_automation::AutomationService;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn service() -> AutomationService {
    let dir =
        std::env::temp_dir().join(format!("camoufox-automation-hooks-{}", std::process::id()));
    std::env::set_var("CAMOUFOX_AUTOMATION_DIR", dir);
    AutomationService::with_store(
        Arc::new(SqliteAutomationStore::open_in_memory().unwrap()),
        SecretBox::from_key(&[4u8; 32]).unwrap(),
    )
}

/// Answers 200 to everything and keeps (path, headers, body) of each request.
async fn capture_server() -> (String, Arc<Mutex<Vec<(String, String, String)>>>) {
    let seen: Arc<Mutex<Vec<(String, String, String)>>> = Arc::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let s = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let s = s.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some(idx) = text.find("\r\n\r\n") else {
                        continue;
                    };
                    let head = text[..idx].to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() < idx + 4 + len {
                        continue;
                    }
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let body = text[idx + 4..idx + 4 + len].to_string();
                    s.lock().unwrap().push((path, head, body));
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok",
                        )
                        .await;
                    return;
                }
            });
        }
    });
    (format!("http://{addr}"), seen)
}

fn run_opts(fail: bool, trigger: Trigger, attempt: u32) -> RunOptions {
    let mut o = RunOptions {
        trigger,
        attempt,
        ..Default::default()
    };
    o.vars.insert("fail".into(), serde_json::json!(fail));
    o
}

#[tokio::test(flavor = "multi_thread")]
async fn failure_recovery_and_success_hooks() {
    let svc = service();
    let (base, seen) = capture_server().await;
    svc.set_secret("hook_key", "k3y").await.unwrap();
    let script = format!(
        r#"config(#{{
            id: "hooked",
            retries: 1,
            vars: #{{ fail: false }},
            on_failure: #{{ webhook: "{base}/failed", hmac_secret: "hook_key" }},
            on_recovered: #{{ webhook: "{base}/recovered" }},
            on_success: #{{ webhook: "{base}/ok" }},
        }});
        if vars.fail {{ page_step(); }}
        emit("n", 1);"#
    );
    // page_step() does not exist: the run fails with a script error.
    svc.add_script(&script, None, None).await.unwrap();

    // Scheduled first attempt with a retry left: no failure hook yet.
    let run = svc
        .run_now("hooked", run_opts(true, Trigger::Schedule, 1))
        .await
        .unwrap();
    assert_eq!(run.status, RunStatus::Failed);
    assert!(seen.lock().unwrap().is_empty());

    // Last attempt fails: on_failure, signed.
    let run = svc
        .run_now("hooked", run_opts(true, Trigger::Retry, 2))
        .await
        .unwrap();
    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "{seen:?}");
        let (path, head, body) = &seen[0];
        assert_eq!(path, "/failed");
        let expected = camoufox_automation::webhook::sign("k3y", body.as_bytes());
        assert!(
            head.contains(&format!("x-camoufox-signature: {expected}")),
            "{head}"
        );
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["event"], "failure");
        assert_eq!(v["automation"]["id"], "hooked");
        assert_eq!(v["run"]["id"], run.id.as_str());
        assert_eq!(v["run"]["attempt"], 2);
        assert!(v["run"]["error"].as_str().unwrap().contains("page_step"));
        assert_eq!(v["view"], format!("camoufox auto show-run {}", run.id));
    }

    // Next run succeeds: on_recovered then on_success.
    svc.run_now("hooked", run_opts(false, Trigger::Manual, 1))
        .await
        .unwrap();
    let paths: Vec<String> = seen.lock().unwrap().iter().map(|r| r.0.clone()).collect();
    assert_eq!(paths, ["/failed", "/recovered", "/ok"]);

    // Another success: only on_success.
    svc.run_now("hooked", run_opts(false, Trigger::Manual, 1))
        .await
        .unwrap();
    let paths: Vec<String> = seen.lock().unwrap().iter().map(|r| r.0.clone()).collect();
    assert_eq!(paths, ["/failed", "/recovered", "/ok", "/ok"]);

    // The delivery is in the run's timeline.
    let events = svc.events(&run.id, 0).await.unwrap();
    assert!(events
        .iter()
        .any(|e| e.message.starts_with("failure webhook sent to")));
}

#[tokio::test(flavor = "multi_thread")]
async fn prune_keeps_the_newest_runs() {
    let svc = service();
    svc.add_script(r#"config(#{ id: "keep2", keep_runs: 2 }); 1"#, None, None)
        .await
        .unwrap();
    for _ in 0..4 {
        svc.run_now("keep2", RunOptions::default()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let (runs, _) = svc.prune(None).await.unwrap();
    assert_eq!(runs, 2);
    let left = svc
        .history(&RunFilter {
            automation_id: Some("keep2".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(left.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn dry_run_sends_nothing_and_records_what_it_would_send() {
    let svc = service();
    let (base, seen) = capture_server().await;
    svc.set_secret("api_token", "t0ken").await.unwrap();
    let script = format!(
        r#"config(#{{
            id: "dry",
            on_success: #{{ webhook: "{base}/ok" }},
        }});
        let r = http_request(#{{
            method: "POST",
            url: "{base}/api",
            headers: #{{ authorization: `Bearer ${{secret("api_token")}}` }},
            json: #{{ price: 42 }},
        }});
        if !r.ok {{ fail("not ok"); }}
        emit("dry", dry_run());
        emit("stand_in", r.dry_run);
        let before = state_get("count");
        state_set("count", 7);
        emit("seen_in_run", state_get("count"));
        emit("before", before);"#
    );
    svc.add_script(&script, None, None).await.unwrap();

    let run = svc
        .run_now(
            "dry",
            RunOptions {
                dry_run: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    assert!(
        seen.lock().unwrap().is_empty(),
        "{:?}",
        seen.lock().unwrap()
    );
    assert_eq!(run.outputs["dry"], true);
    assert_eq!(run.outputs["stand_in"], true);
    assert_eq!(run.outputs["seen_in_run"], 7);

    let events = svc.events(&run.id, 0).await.unwrap();
    assert!(
        events[0].message.starts_with("dry run started"),
        "{events:?}"
    );
    let http = events
        .iter()
        .find(|e| e.message == format!("dry run: would send POST {base}/api"))
        .unwrap_or_else(|| panic!("{events:?}"));
    let data = http.data.as_ref().unwrap();
    assert_eq!(data["dry_run"], true);
    assert_eq!(data["body"], r#"{"price":42}"#);
    assert_eq!(data["headers"]["authorization"], "Bearer ***");
    assert!(events
        .iter()
        .any(|e| e.message == format!("dry run: would send success webhook to {base}/ok")));

    // Nothing of the dry run lasts: no state, no last status.
    assert_eq!(svc.store().get_state("dry", "count").await.unwrap(), None);
    assert_eq!(svc.get("dry").await.unwrap().last_status, None);

    // A real run sends both and keeps the state.
    let run = svc.run_now("dry", RunOptions::default()).await.unwrap();
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
    assert_eq!(run.outputs["dry"], false);
    let paths: Vec<String> = seen.lock().unwrap().iter().map(|r| r.0.clone()).collect();
    assert_eq!(paths, ["/api", "/ok"]);
    assert_eq!(
        svc.store().get_state("dry", "count").await.unwrap(),
        Some(serde_json::json!(7))
    );
}
