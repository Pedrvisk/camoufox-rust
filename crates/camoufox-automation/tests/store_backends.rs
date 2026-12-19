//! The same end-to-end checks against every store backend. MySQL runs
//! when built with `--features mysql` and `CAMOUFOX_TEST_MYSQL_URL` is set
//! (for example `mysql://user:pass@127.0.0.1/camoufox_test`).

use std::sync::Arc;

use camoufox_automation::model::{RunFilter, RunStatus};
use camoufox_automation::runner::RunOptions;
use camoufox_automation::secrets::SecretBox;
use camoufox_automation::store::AutomationStore;
use camoufox_automation::AutomationService;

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
    assert!(
        store
            .interrupt_unfinished(chrono::Utc::now())
            .await
            .unwrap()
            >= 1
    );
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
