//! Work inside an iframe: find its frame, evaluate there and click with a
//! locator scoped to it.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example frames
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};

type Error = Box<dyn std::error::Error + Send + Sync>;

const PAGE: &str = r#"<!doctype html>
<h1>Outer page</h1>
<iframe id="login" srcdoc="<input id=user placeholder=user><button id=go onclick=&quot;document.body.dataset.who=document.querySelector('#user').value&quot;>Sign in</button>"></iframe>"#;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto(&data_url(PAGE)).await?;

    let frame = page
        .frame_for_element("iframe#login")
        .await?
        .ok_or("the iframe has no content frame")?;
    println!("{} frames on the page", page.frames().len());

    frame.locator("#user").fill("camoufox").await?;
    frame.locator("#go").click().await?;
    let who = frame.evaluate("document.body.dataset.who").await?;
    println!("signed in inside the iframe as {who}");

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
