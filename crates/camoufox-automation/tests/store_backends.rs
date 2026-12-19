//! The same end-to-end checks against every store backend. MySQL runs
//! when built with `--features mysql` and `CAMOUFOX_TEST_MYSQL_URL` is set
//! (for example `mysql://user:pass@127.0.0.1/camoufox_test`).

use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};

use camoufox_automation::model::{Artifact, RunFilter, RunStatus};
use camoufox_automation::runner::RunOptions;
use camoufox_automation::secrets::SecretBox;
use camoufox_automation::store::AutomationStore;
use camoufox_automation::{AutomationService, PruneOptions};

async fn exercise(store: Arc<dyn AutomationStore>) {
    let dir =
        std::env::temp_dir().join(format!("camoufox-automation-stores-{}", std::process::id()));
    std::env::set_var("CAMOUFOX_AUTOMATION_DIR", dir);
    let svc =
        AutomationService::with_store(store.clone(), SecretBox::from_key(&[8u8; 32]).unwrap());
    let id = format!("backend_{}", store.name());
    let _ = svc.remove(&id).await;

    // Automations and versions.
    let script = format!(
        r#"config(#{{ id: "{id}", keep_runs: 2, every: "1h" }});
           let n = state_get("n") ?? 0;
           state_set("n", n + 1);
           log(`token ${{secret("tok")}}`);
           emit("n", n + 1);
           n + 1"#
    );
    svc.set_secret("tok", "very-secret").await.unwrap();
    let (rec, _) = svc.add_script(&script, None, None).await.unwrap();
    assert_eq!(rec.version, 1);
    assert!(svc.list().await.unwrap().iter().any(|a| a.id == id));

    // Runs, state, events and redaction.
    let mut last = None;
    for _ in 0..3 {
        let run = svc.run_now(&id, RunOptions::default()).await.unwrap();
        assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.error);
        last = Some(run);
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let last = last.unwrap();
    assert_eq!(last.outputs["n"], serde_json::json!(3));
    assert_eq!(
        store.get_state(&id, "n").await.unwrap(),
        Some(serde_json::json!(3))
    );
    let events = svc.events(&last.id, 0).await.unwrap();
    assert!(events.iter().any(|e| e.message.contains("token ***")));
    assert!(!events.iter().any(|e| e.message.contains("very-secret")));
    assert_eq!(
        svc.events(&last.id, events[0].seq).await.unwrap().len(),
        events.len() - 1
    );
    let fetched = svc.run_details(&last.id).await.unwrap();
    assert_eq!(fetched.status, RunStatus::Succeeded);

    // Secrets.
    assert!(svc
        .list_secrets()
        .await
        .unwrap()
        .iter()
        .any(|(n, _)| n == "tok"));
    assert_eq!(
        svc.get_secret("tok").await.unwrap().as_deref(),
        Some("very-secret")
    );

    // Export, date filters and prune by age, on runs made 40 days old.
    let days_ago = |d: i64| Timestamp::now() - SignedDuration::from_hours(24 * d);
    let mut old = Vec::new();
    for (suffix, status, pinned) in [
        ("old-ok", RunStatus::Succeeded, false),
        ("old-failed", RunStatus::Failed, false),
        ("old-pinned", RunStatus::Succeeded, true),
    ] {
        let mut r = last.clone();
        r.id = format!("{id}-{suffix}");
        r.status = status;
        r.pinned = pinned;
        r.created_at = days_ago(40);
        r.started_at = Some(days_ago(40));
        r.finished_at = Some(days_ago(40) + SignedDuration::from_secs(2));
        r.error = (status == RunStatus::Failed).then(|| "boom, \"quoted\"\nline 2".into());
        store.save_run(&r).await.unwrap();
        old.push(r);
    }
    let file = std::env::temp_dir().join(format!("{id}-{}-shot.png", std::process::id()));
    std::fs::write(&file, b"12345").unwrap();
    store
        .add_artifact(&Artifact {
            id: format!("{id}-art"),
            run_id: old[0].id.clone(),
            kind: "screenshot".into(),
            name: "shot".into(),
            path: file.display().to_string(),
            bytes: 5,
            created_at: days_ago(40),
        })
        .await
        .unwrap();
    let filter = |since: Option<Timestamp>, until: Option<Timestamp>| RunFilter {
        automation_id: Some(id.clone()),
        since,
        until,
        limit: usize::MAX,
        ..Default::default()
    };
    let recent = svc.history(&filter(Some(days_ago(1)), None)).await.unwrap();
    assert_eq!(recent.len(), 3);
    let older = svc.history(&filter(None, Some(days_ago(1)))).await.unwrap();
    assert_eq!(older.len(), 3);
    assert!(older.iter().all(|r| r.id.contains("-old-")));
    let all = svc.history(&filter(None, None)).await.unwrap();
    assert_eq!(all.len(), 6);
    let csv = camoufox_automation::export::runs_csv(&all);
    assert!(csv.starts_with("id,automation_id,status,trigger,"));
    assert!(csv.contains("\"boom, \"\"quoted\"\"\nline 2\""));
    let json: Vec<serde_json::Value> =
        serde_json::from_str(&serde_json::to_string(&all).unwrap()).unwrap();
    assert_eq!(json.len(), 6);
    let events_csv = camoufox_automation::export::events_csv(&last.id, &events);
    assert_eq!(events_csv.lines().count(), events.len() + 1);

    let by_age = |status: Option<RunStatus>, dry_run: bool| PruneOptions {
        automation_id: Some(id.clone()),
        older_than: Some(SignedDuration::from_hours(24 * 30)),
        status,
        dry_run,
    };
    let preview = svc.prune_runs(&by_age(None, true)).await.unwrap();
    assert_eq!(preview.runs.len(), 2, "pinned runs stay");
    assert_eq!((preview.files, preview.bytes), (1, 5));
    assert_eq!(svc.history(&filter(None, None)).await.unwrap().len(), 6);
    assert!(file.exists());
    let failed = svc
        .prune_runs(&by_age(Some(RunStatus::Failed), false))
        .await
        .unwrap();
    assert_eq!(failed.runs.len(), 1);
    assert_eq!(failed.runs[0].id, old[1].id);
    let rest = svc.prune_runs(&by_age(None, false)).await.unwrap();
    assert_eq!(rest.runs.len(), 1);
    assert_eq!((rest.files, rest.bytes), (1, 5));
    assert!(!file.exists());
    assert!(store.get_run(&old[0].id).await.unwrap().is_none());
    assert!(store.list_artifacts(&old[0].id).await.unwrap().is_empty());
    assert!(store.get_run(&old[2].id).await.unwrap().is_some());
    // delete_runs skips pinned runs even when asked directly.
    let skipped = store.delete_runs(&[old[2].id.clone()]).await.unwrap();
    assert!(skipped.run_ids.is_empty());
    svc.set_pinned(&old[2].id, false).await.unwrap();
    assert_eq!(
        svc.prune_runs(&by_age(None, false))
            .await
            .unwrap()
            .runs
            .len(),
        1
    );

    // Retention dry run lists without deleting.
    let preview = svc
        .prune_runs(&PruneOptions {
            automation_id: Some(id.clone()),
            dry_run: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(preview.runs.len(), 1);
    assert_eq!(svc.history(&filter(None, None)).await.unwrap().len(), 3);

    // Retention keeps the 2 newest.
    let (pruned, _) = svc.prune(Some(&id)).await.unwrap();
    assert_eq!(pruned, 1);
    let left = svc
        .history(&RunFilter {
            automation_id: Some(id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(left.len(), 2);
    assert_eq!(left[0].id, last.id);

    // Interrupted runs.
    let mut stuck = last.clone();
    stuck.id = format!("{}-stuck", last.id);
    stuck.status = RunStatus::Running;
    store.save_run(&stuck).await.unwrap();
    assert!(store.interrupt_unfinished(Timestamp::now()).await.unwrap() >= 1);
    assert_eq!(
        store.get_run(&stuck.id).await.unwrap().unwrap().status,
        RunStatus::Interrupted
    );

    // Removal takes runs and state with it.
    assert!(svc.remove(&id).await.unwrap());
    assert!(store.get_state(&id, "n").await.unwrap().is_none());
    assert!(svc.remove_secret("tok").await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_backend() {
    let dir = tempfile::tempdir().unwrap();
    let store = camoufox_automation::store::open(&format!(
        "sqlite:{}",
        dir.path().join("a.sqlite").display()
    ))
    .await
    .unwrap();
    exercise(Arc::from(store)).await;
}

#[cfg(feature = "mysql")]
#[tokio::test(flavor = "multi_thread")]
async fn mysql_backend() {
    let Ok(url) = std::env::var("CAMOUFOX_TEST_MYSQL_URL") else {
        eprintln!("CAMOUFOX_TEST_MYSQL_URL not set; skipping");
        return;
    };
    let store = camoufox_automation::store::open(&url).await.unwrap();
    assert_eq!(store.name(), "mysql");
    exercise(Arc::from(store)).await;
}
