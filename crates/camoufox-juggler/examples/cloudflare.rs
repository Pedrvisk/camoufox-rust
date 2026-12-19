//! Open a Cloudflare-protected page and get through the challenge.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example cloudflare -- https://protected.example
//! ```
//!
//! Headful (or `HeadlessMode::Virtual` on Linux) passes far more often than
//! plain headless.

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::cloudflare::{solve, CloudflareOptions, CloudflareOutcome};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let url = std::env::args().nth(1).ok_or("usage: cloudflare <url>")?;

    let headless = if cfg!(target_os = "linux") {
        HeadlessMode::Virtual
    } else {
        HeadlessMode::Off
    };
    let options = LaunchOptions::builder()
        .headless(headless)
        // A humanized cursor clicks the Turnstile checkbox; disabling COOP
        // lets the click reach the cross-origin challenge iframe.
        .humanize()
        .disable_coop(true)
        .geoip_auto()
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto(&url).await?;

    let solver = CloudflareOptions {
        timeout: Duration::from_secs(45),
        ..Default::default()
    };
    match solve(&page, &solver).await? {
        CloudflareOutcome::NoChallenge => println!("no challenge"),
        CloudflareOutcome::Cleared { kind, clicked } => {
            println!("cleared {kind:?} (clicked: {clicked})")
        }
        CloudflareOutcome::TimedOut { kind } => println!("still blocked by {kind:?}"),
    }
    println!("title: {}", page.evaluate("document.title").await?);

    browser.close().await?;
    Ok(())
}
