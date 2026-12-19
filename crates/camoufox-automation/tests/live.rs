//! Live run against a real Camoufox (needs `camoufox fetch`):
//! `cargo test -p camoufox-automation --test live -- --ignored`.

use std::sync::Arc;

use camoufox_automation::model::RunStatus;
use camoufox_automation::runner::RunOptions;
use camoufox_automation::secrets::SecretBox;
use camoufox_automation::store::SqliteAutomationStore;
use camoufox_automation::AutomationService;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "launches Camoufox"]
async fn script_drives_a_real_browser() {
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
