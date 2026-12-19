//! The scheduler against an in-memory store, with scripts that use no browser.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use camoufox_automation::model::{RunFilter, RunStatus, Trigger};
use camoufox_automation::scheduler::{serve, SchedulerOptions};
use camoufox_automation::secrets::SecretBox;
use camoufox_automation::store::SqliteAutomationStore;
use camoufox_automation::AutomationService;

fn service() -> AutomationService {
    AutomationService::with_store(
        Arc::new(SqliteAutomationStore::open_in_memory().unwrap()),
        SecretBox::from_key(&[3u8; 32]).unwrap(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_on_interval_retries_and_watches_dir() {
    let svc = service();
    let dir = tempfile::tempdir().unwrap();
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let l = lines.clone();

    // Every second; counts its runs in state.
    svc.add_script(
        r#"config(#{ every: "1s" });
           let n = state_get("n") ?? 0;
           state_set("n", n + 1);"#,
        Some("tick"),
        None,
    )
    .await
    .unwrap();
    // Added through the watch directory; always fails, one retry.
    let at = (Timestamp::now() + SignedDuration::from_secs(1))
        .to_zoned_datetime(TimeZone::UTC)
        .strftime("%Y-%m-%dT%H:%M:%S");
    std::fs::write(
        dir.path().join("flaky.rhai"),
        format!(
            r#"config(#{{ once: "{at}", timezone: "UTC", retries: 1, retry_backoff: "1s" }}); fail("boom");"#
        ),
    )
    .unwrap();

    let opts = SchedulerOptions {
        watch_dir: Some(dir.path().to_path_buf()),
        poll_interval: Duration::from_millis(200),
        lock_path: Some(dir.path().join("daemon.lock")),
        notice: Some(Arc::new(move |s: &str| {
            l.lock().unwrap().push(s.to_string())
        })),
        ..Default::default()
    };
    let svc2 = svc.clone();
    serve(svc2, opts, tokio::time::sleep(Duration::from_millis(3500)))
        .await
        .unwrap();

    let ticks = svc
        .history(&RunFilter {
            automation_id: Some("tick".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(ticks.len() >= 2, "tick ran {} times", ticks.len());
    assert!(ticks.iter().all(|r| r.status == RunStatus::Succeeded));

    let flaky = svc
        .history(&RunFilter {
            automation_id: Some("flaky".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        flaky.len(),
        2,
        "first run + one retry: {:?}",
        lines.lock().unwrap()
    );
    assert!(flaky
        .iter()
        .any(|r| r.trigger == Trigger::Retry && r.attempt == 2));
    assert!(flaky.iter().all(|r| r.status == RunStatus::Failed));

    let log = lines.lock().unwrap().join("\n");
    assert!(log.contains("flaky: added"), "{log}");
    assert!(log.contains("scheduler stopped"), "{log}");
    assert!(!dir.path().join("daemon.lock").exists());
}
