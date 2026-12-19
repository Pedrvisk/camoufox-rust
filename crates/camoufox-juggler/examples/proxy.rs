//! Browse through an authenticated proxy and print the exit IP.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example proxy -- "http://user:pass@proxy.example:3128"
//! ```
//!
//! `geoip_auto()` looks up the proxy's exit IP and aligns the timezone,
//! locale and geolocation with it.

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox::ProxyConfig;

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let server = std::env::args()
        .nth(1)
        .ok_or("usage: proxy <scheme://user:pass@host:port>")?;
    // Credentials embedded in the URL are lifted out; Juggler answers the
    // proxy's auth challenge natively.
    let proxy = ProxyConfig::parse(&server)?.with_bypass("localhost,127.0.0.1");

    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .proxy(proxy)
        .geoip_auto()
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto("https://api.ipify.org/?format=json").await?;
    let ip = page.evaluate("document.body.innerText").await?;
    let timezone = page
        .evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone")
        .await?;
    println!("exit IP: {ip}, browser timezone: {timezone}");

    browser.close().await?;
    Ok(())
}
