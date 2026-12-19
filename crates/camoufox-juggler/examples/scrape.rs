//! Scrape a page with auto-waiting locators.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example scrape -- https://news.ycombinator.com ".titleline > a"
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::os::SupportedOs;

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let url = args
        .next()
        .unwrap_or_else(|| "https://news.ycombinator.com".into());
    let selector = args.next().unwrap_or_else(|| ".titleline > a".into());

    let options = LaunchOptions::builder()
        .os(SupportedOs::Windows)
        .os(SupportedOs::Macos)
        .headless(HeadlessMode::On)
        .block_images(true)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto(&url).await?;

    // Waits until at least one match is visible (30s by default).
    page.wait_for_selector(&selector).await?;
    let all = page.locator(&selector);
    let count = all.count().await?;
    println!("{count} matches for {selector:?} on {url}");
    for index in 0..count.min(20) {
        let item = all.nth(index as i64);
        let text = item.inner_text().await?;
        let href = item.get_attribute("href").await?;
        println!(
            "{:>2}. {} {}",
            index + 1,
            text.trim(),
            href.unwrap_or_default()
        );
    }

    browser.close().await?;
    Ok(())
}
