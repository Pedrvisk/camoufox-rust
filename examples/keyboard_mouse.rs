//! Fill a form with real keyboard and mouse input.
//!
//! ```bash
//! cargo run --example keyboard_mouse
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::Modifiers;

type Error = Box<dyn std::error::Error + Send + Sync>;

const FORM: &str = r#"<!doctype html>
<form onsubmit="event.preventDefault(); document.querySelector('#out').textContent = new FormData(this).get('q')">
  <input name="q" id="q" value="old text">
  <button id="send">Send</button>
</form>
<p id="out"></p>
<div style="height: 3000px"></div>"#;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto(&data_url(FORM)).await?;

    // Click into the field, select everything and type over it.
    page.locator("#q").click().await?;
    let select_all = if cfg!(target_os = "macos") {
        Modifiers::META
    } else {
        Modifiers::CTRL
    };
    page.press_key_with("a", select_all).await?;
    page.type_text("typed by camoufox").await?;
    page.press_key("Enter").await?;
    println!("submitted: {}", page.locator("#out").inner_text().await?);

    // Scroll with the mouse wheel. Firefox scrolls smoothly, so wait for
    // the scroll to end before reading the position.
    page.wheel_and_wait(200.0, 200.0, 0.0, 800.0).await?;
    println!("scrolled to y = {}", page.evaluate("window.scrollY").await?);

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
