//! End-to-end check of keyboard input (`press_key`, modifiers, typing).
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`.

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::Modifiers;

mod common;
use common::browser_installed;

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn keys_modifiers_and_typing_reach_the_page() {
    assert!(
        browser_installed(),
        "Camoufox not installed: run `camoufox fetch` first"
    );
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()
        .unwrap();
    let mut browser = camoufox_juggler::launch_with_juggler(&options)
        .await
        .expect("launch");
    let page = browser.new_page().await.expect("new page");
    page.goto(
        "data:text/html,<input id=q value=old><p id=log></p><script>\
         q.addEventListener('keydown', e => log.textContent += e.key + (e.ctrlKey || e.metaKey ? '+mod' : '') + ' ');\
         </script>",
    )
    .await
    .expect("goto");

    page.locator("#q").click().await.unwrap();
    // Select all: Cmd+A on macOS, Ctrl+A elsewhere.
    let select_all = if cfg!(target_os = "macos") {
        Modifiers::META
    } else {
        Modifiers::CTRL
    };
    page.press_key_with("a", select_all).await.unwrap();
    page.type_text("new").await.unwrap();
    page.press_key("Enter").await.unwrap();

    assert_eq!(page.locator("#q").input_value().await.unwrap(), "new");
    let log = page.locator("#log").inner_text().await.unwrap();
    assert!(log.contains("a+mod"), "{log}");
    assert!(log.contains("Enter"), "{log}");

    browser.close().await.unwrap();
}
