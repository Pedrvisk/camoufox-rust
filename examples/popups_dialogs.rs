//! Advanced: pages that fight back with popups, dialogs and shadow DOM.
//!
//! - accepts `confirm()` / answers `prompt()` dialogs as they appear;
//! - catches a `window.open` popup and reads it;
//! - fills an input that lives inside an open shadow root.
//!
//! ```bash
//! cargo run --example popups_dialogs
//! ```

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};

type Error = Box<dyn std::error::Error + Send + Sync>;

const PAGE: &str = r#"<!doctype html>
<button id="ask" onclick="document.querySelector('#answer').textContent = prompt('Your name?', '') + (confirm('Sure?') ? ' (sure)' : ' (unsure)')">Ask</button>
<p id="answer"></p>
<button id="open" onclick="window.open('about:blank').document.write('<title>popup</title><p>hi from the popup</p>')">Open popup</button>
<login-box></login-box>
<script>
  customElements.define('login-box', class extends HTMLElement {
    connectedCallback() {
      this.attachShadow({mode: 'open'}).innerHTML = '<input id="user" placeholder="user">';
    }
  });
</script>"#;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let mut popups = browser.popup_events();
    let page = browser.new_page().await?;
    page.goto(&data_url(PAGE)).await?;

    // Dialogs block the page: click without waiting, then answer each
    // dialog as it shows up.
    let clicker = page.clone();
    let click = tokio::spawn(async move { clicker.locator("#ask").click().await });
    for _ in 0..2 {
        let dialog = loop {
            if let Some(dialog) = page.dialogs().into_iter().next() {
                break dialog;
            }
            page.pump(Duration::from_millis(100)).await;
        };
        println!("{} dialog: {:?}", dialog.kind, dialog.message);
        let answer = (dialog.kind == "prompt").then_some("camoufox");
        page.handle_dialog(&dialog.id, true, answer).await?;
    }
    click.await??;
    println!("page says: {}", page.locator("#answer").inner_text().await?);

    // Popups arrive as ready pages.
    page.locator("#open").click().await?;
    let popup = tokio::time::timeout(Duration::from_secs(10), popups.next())
        .await?
        .ok_or("no popup")?;
    popup.pump(Duration::from_millis(500)).await;
    println!(
        "popup says: {}",
        popup.evaluate("document.body.innerText").await?
    );

    // Shadow DOM: reach through the open shadow root with JS.
    page.evaluate(
        "(() => { const input = document.querySelector('login-box').shadowRoot.querySelector('#user'); \
         input.value = 'shadow-user'; input.dispatchEvent(new Event('input', {bubbles: true})); return true; })()",
    )
    .await?;
    let value = page
        .evaluate("document.querySelector('login-box').shadowRoot.querySelector('#user').value")
        .await?;
    println!("shadow input now holds {value}");

    browser.close().await?;
    Ok(())
}

fn data_url(html: &str) -> String {
    let mut url = String::from("data:text/html,");
    for byte in html.bytes() {
        if byte.is_ascii_alphanumeric() {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}
