//! Cut the network for a page's context and bring it back.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example offline -- https://example.com
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://example.com".into());
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto(&url).await?;

    let probe = format!(
        "fetch({url:?}, {{cache: 'no-store'}}).then(() => 'reachable', () => 'unreachable')"
    );
    println!(
        "online:  navigator.onLine = {}",
        page.evaluate("navigator.onLine").await?
    );

    page.set_offline(true).await?;
    println!(
        "offline: navigator.onLine = {}, fetch is {}",
        page.evaluate("navigator.onLine").await?,
        page.evaluate(&probe).await?
    );

    page.set_offline(false).await?;
    println!("back:    fetch is {}", page.evaluate(&probe).await?);

    browser.close().await?;
    Ok(())
}
