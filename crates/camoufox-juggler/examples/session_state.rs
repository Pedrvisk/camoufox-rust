//! Save cookies and local storage from one browser and restore them in
//! another (log in once, reuse the session).
//!
//! ```bash
//! cargo run -p camoufox-juggler --example session_state -- https://example.com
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

    // First browser: create some state.
    let mut first = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = first.new_page().await?;
    page.goto(&url).await?;
    page.evaluate(
        "document.cookie = 'session=abc123; path=/; max-age=3600'; \
         localStorage.setItem('theme', 'dark'); true",
    )
    .await?;
    let cookies = page.cookies().await?;
    let storage = page.local_storage().await?;
    first.close().await?;
    println!(
        "saved {} cookie(s) and local storage {storage:?}",
        cookies.len()
    );

    // Second browser: restore it before visiting the site.
    let mut second = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = second.new_page().await?;
    page.set_cookies(&cookies).await?;
    page.goto(&url).await?;
    if let Some((_origin, entries)) = &storage {
        page.set_local_storage(entries).await?;
    }
    println!(
        "restored: cookie = {}, theme = {}",
        page.evaluate("document.cookie").await?,
        page.evaluate("localStorage.getItem('theme')").await?
    );
    second.close().await?;
    Ok(())
}
