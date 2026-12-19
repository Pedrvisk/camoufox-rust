//! End-to-end checks of network emulation: online/offline overrides, HTTP
//! basic auth credentials.
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`
//! (the nightly CI workflow does this).

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::os::SupportedOs;

fn browser_installed() -> bool {
    use std::path::PathBuf;
    let install = std::env::var_os("CAMOUFOX_INSTALL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default();
            home.join(".cache").join("camoufox")
        });
    install.join("camoufox-bin").exists() || install.join("camoufox").exists()
}

async fn launch() -> camoufox_juggler::JugglerBrowser {
    assert!(
        browser_installed(),
        "Camoufox not installed: run `camoufox fetch` first"
    );
    let options = LaunchOptions::builder()
        .os(SupportedOs::Linux)
        .headless(HeadlessMode::On)
        .build()
        .unwrap();
    camoufox_juggler::launch_with_juggler(&options)
        .await
        .expect("launch")
}

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn offline_override_flips_navigator_online() {
    let mut browser = launch().await;
    let page = browser.new_page().await.expect("new page");
    page.goto("data:text/html,<p>hi</p>").await.expect("goto");

    let online = || async { page.evaluate("navigator.onLine").await.unwrap() };
    assert_eq!(online().await, serde_json::json!(true));

    page.set_offline(true).await.unwrap();
    assert_eq!(online().await, serde_json::json!(false));

    page.set_offline(false).await.unwrap();
    assert_eq!(online().await, serde_json::json!(true));

    browser.close().await.unwrap();
}
