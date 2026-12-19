//! End-to-end check of browser reuse in the orchestrator.
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`.

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::rotation::RotationPolicy;
use camoufox_juggler::orchestrator::{BrowserPoolOptions, Orchestrator, OrchestratorOptions};

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn orchestrator_reuses_browsers_of_the_same_persona() {
    let options = OrchestratorOptions {
        base_options: LaunchOptions::builder()
            .headless(HeadlessMode::On)
            .build()
            .unwrap(),
        store_spec: "memory".into(),
        policy: RotationPolicy::None,
        concurrency: 1,
    };
    let orchestrator = Orchestrator::with_browser_pool(
        options,
        BrowserPoolOptions {
            max_uses: 2,
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let first = orchestrator.launch().await.unwrap();
    assert!(!first.reused_browser());
    let pid = first.browser.id();
    let page = first.browser.new_page().await.unwrap();
    page.goto("data:text/html,<title>one</title>")
        .await
        .unwrap();
    drop(page);
    first.close().await.unwrap();
    assert_eq!(orchestrator.idle_browsers().await, 1);

    // Same persona: the idle browser comes back, without the old pages.
    let second = orchestrator.launch().await.unwrap();
    assert!(second.reused_browser());
    assert_eq!(second.browser_uses(), 2);
    assert_eq!(second.browser.id(), pid);
    assert!(second.browser.open_pages().is_empty());
    let page = second.browser.new_page().await.unwrap();
    page.goto("data:text/html,<title>two</title>")
        .await
        .unwrap();
    drop(page);
    second.close().await.unwrap();

    // max_uses reached: the browser was closed instead of pooled.
    assert_eq!(orchestrator.idle_browsers().await, 0);
    let third = orchestrator.launch().await.unwrap();
    assert!(!third.reused_browser());
    third.close().await.unwrap();
    orchestrator.close_idle().await;
    assert_eq!(orchestrator.idle_browsers().await, 0);
}
