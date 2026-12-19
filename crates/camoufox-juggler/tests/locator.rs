//! End-to-end checks of the selector API (`page.locator`).
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`
//! (the nightly CI workflow does this).

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::os::SupportedOs;
use camoufox_juggler::ElementState;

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

const PAGE: &str = r#"<!doctype html>
<input id="q" value="old">
<button id="go" disabled onclick="document.querySelector('#out').textContent = document.querySelector('#q').value">Go</button>
<p id="out"></p>
<ul><li>one</li><li>two</li><li>three</li></ul>
<script>setTimeout(() => document.querySelector('#go').disabled = false, 300);</script>
<script>setTimeout(() => { const d = document.createElement('div'); d.id = 'late'; d.textContent = 'late'; document.body.appendChild(d); }, 500);</script>"#;

fn data_url(html: &str) -> String {
    let mut encoded = String::from("data:text/html,");
    for byte in html.bytes() {
        if byte.is_ascii_alphanumeric() {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn locators_wait_fill_click_and_read() {
    assert!(
        browser_installed(),
        "Camoufox not installed: run `camoufox fetch` first"
    );
    let options = LaunchOptions {
        os: vec![SupportedOs::Linux],
        headless: HeadlessMode::On,
        ..Default::default()
    };
    let mut browser = camoufox_juggler::launch_with_juggler(&options)
        .await
        .expect("launch");
    let page = browser.new_page().await.expect("new page");
    page.goto(&data_url(PAGE)).await.expect("goto");

    let input = page.locator("#q");
    assert_eq!(input.input_value().await.unwrap(), "old");
    input.fill("camoufox").await.unwrap();
    assert_eq!(input.input_value().await.unwrap(), "camoufox");

    // The button starts disabled: click() waits until it is enabled.
    page.locator("#go").click().await.unwrap();
    assert_eq!(
        page.locator("#out")
            .text_content()
            .await
            .unwrap()
            .as_deref(),
        Some("camoufox")
    );

    let items = page.locator("li");
    assert_eq!(items.count().await.unwrap(), 3);
    assert_eq!(items.last().inner_text().await.unwrap(), "three");
    assert_eq!(items.nth(1).inner_text().await.unwrap(), "two");

    // Elements added later are awaited.
    let late = page.wait_for_selector("#late").await.unwrap();
    assert_eq!(late.text_content().await.unwrap().as_deref(), Some("late"));

    // Missing elements time out with a clear message.
    let err = page
        .locator("#missing")
        .with_timeout(Duration::from_millis(300))
        .click()
        .await
        .unwrap_err();
    assert!(err.to_string().contains("no matching element"), "{err}");
    page.locator("#missing")
        .wait_for(ElementState::Detached)
        .await
        .unwrap();

    browser.close().await.unwrap();
}

const FRAMED: &str = r#"<!doctype html>
<h1>outer</h1>
<iframe id="inner" srcdoc="<input id=name><button id=ok onclick=&quot;document.body.dataset.done=document.querySelector('#name').value&quot;>OK</button>"></iframe>"#;

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn frames_evaluate_and_click_inside_iframes() {
    assert!(
        browser_installed(),
        "Camoufox not installed: run `camoufox fetch` first"
    );
    let options = LaunchOptions::builder()
        .os(SupportedOs::Linux)
        .headless(HeadlessMode::On)
        .build()
        .unwrap();
    let mut browser = camoufox_juggler::launch_with_juggler(&options)
        .await
        .expect("launch");
    let page = browser.new_page().await.expect("new page");
    page.goto(&data_url(FRAMED)).await.expect("goto");

    let frame = page
        .frame_for_element("iframe#inner")
        .await
        .unwrap()
        .expect("iframe has a content frame");
    assert!(!frame.is_main());
    assert_eq!(page.frames().len(), 2);
    assert_eq!(
        frame
            .evaluate("document.querySelector('h1')")
            .await
            .unwrap(),
        serde_json::Value::Null
    );

    frame.locator("#name").fill("inside").await.unwrap();
    frame.locator("#ok").click().await.unwrap();
    assert_eq!(
        frame.evaluate("document.body.dataset.done").await.unwrap(),
        "inside"
    );
    // The main frame is untouched.
    assert_eq!(page.locator("#name").count().await.unwrap(), 0);

    browser.close().await.ok();
}
