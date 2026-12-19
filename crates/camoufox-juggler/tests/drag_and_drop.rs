//! End-to-end check of HTML5 drag and drop (`Locator::drag_to`).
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

const PAGE: &str = r#"<!doctype html>
<style>div { width: 120px; height: 80px; margin: 20px; border: 1px solid; }</style>
<div id="src" draggable="true">drag me</div>
<div id="dst">drop here</div>
<p id="log"></p>
<script>
  const log = e => document.querySelector('#log').textContent += e.type + ' ';
  const src = document.querySelector('#src');
  const dst = document.querySelector('#dst');
  src.addEventListener('dragstart', e => { log(e); e.dataTransfer.setData('text/plain', 'payload'); });
  src.addEventListener('dragend', log);
  dst.addEventListener('dragover', e => e.preventDefault());
  dst.addEventListener('drop', e => {
    e.preventDefault();
    log(e);
    dst.textContent = e.dataTransfer.getData('text/plain');
  });
</script>"#;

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
async fn drag_to_fires_html5_drag_events() {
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
    page.goto(&data_url(PAGE)).await.expect("goto");

    page.locator("#src")
        .drag_to(&page.locator("#dst"))
        .await
        .unwrap();

    assert_eq!(page.locator("#dst").inner_text().await.unwrap(), "payload");
    let log = page.locator("#log").inner_text().await.unwrap();
    assert_eq!(log.trim(), "dragstart drop dragend");

    browser.close().await.unwrap();
}
