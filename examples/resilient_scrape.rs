//! Advanced: error handling for long-running scrapes.
//!
//! Shows how to tell `JugglerError` cases apart and react to each:
//! timeouts are retried, a dead browser is relaunched, script errors are
//! reported and skipped. A health check runs between URLs so a hung
//! browser never stalls the whole job.
//!
//! ```bash
//! cargo run --example resilient_scrape -- https://example.com https://example.invalid https://example.org
//! ```

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::{JugglerBrowser, JugglerError};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut urls: Vec<String> = std::env::args().skip(1).collect();
    if urls.is_empty() {
        urls = vec![
            "https://example.com".into(),
            "https://example.invalid".into(), // fails to resolve
            "https://example.org".into(),
        ];
    }
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;

    for url in &urls {
        // Relaunch when the browser stopped answering or died.
        let health = browser.health_check(Duration::from_secs(5)).await;
        if !health.is_healthy() {
            eprintln!("browser unhealthy ({health}), relaunching");
            let _ = browser.kill().await;
            browser = camoufox_juggler::launch_with_juggler(&options).await?;
        }

        match title_with_retry(&browser, url, 3).await {
            Ok(title) => println!("{url}: {title}"),
            Err(JugglerError::Disconnected) => {
                eprintln!("{url}: browser connection lost; it will be relaunched");
            }
            Err(error @ JugglerError::Evaluation { .. }) => {
                eprintln!("{url}: page script failed, skipping ({error})");
            }
            Err(error) => eprintln!("{url}: giving up ({error})"),
        }
    }
    browser.close().await?;
    Ok(())
}

/// Loads `url` and returns its title, retrying timeouts and stale
/// execution contexts (the page navigated while we evaluated) with a
/// growing pause.
async fn title_with_retry(
    browser: &JugglerBrowser,
    url: &str,
    attempts: u32,
) -> Result<String, JugglerError> {
    let page = browser.new_page().await?;
    let mut last = None;
    for attempt in 1..=attempts {
        let result = async {
            page.goto_with_timeout(url, Duration::from_secs(20)).await?;
            page.evaluate("document.title").await
        }
        .await;
        match result {
            Ok(title) => {
                let _ = page.close().await;
                return Ok(title.as_str().unwrap_or_default().to_string());
            }
            Err(error) if error.is_timeout() || error.is_stale_context() => {
                eprintln!("{url}: attempt {attempt} hit {error}; retrying");
                tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
                last = Some(error);
            }
            Err(error) => {
                let _ = page.close().await;
                return Err(error);
            }
        }
    }
    let _ = page.close().await;
    Err(last.expect("at least one attempt"))
}
