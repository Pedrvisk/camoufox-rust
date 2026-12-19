//! Screenshots: full page as PNG, a mobile-sized viewport and dark mode.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example screenshot -- https://example.com
//! ```

use std::path::Path;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::EmulatedMedia;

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

    page.screenshot(Path::new("desktop.png")).await?;

    page.set_viewport_size(390, 844).await?;
    page.screenshot(Path::new("mobile.png")).await?;

    page.emulate_media(&EmulatedMedia::dark_mode()).await?;
    page.screenshot_with_mime(Path::new("dark.jpg"), "image/jpeg")
        .await?;

    println!("saved desktop.png, mobile.png and dark.jpg");
    browser.close().await?;
    Ok(())
}
