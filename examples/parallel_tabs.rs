//! Advanced: scrape many URLs in parallel from one browser, each page in
//! its own isolated context, with a per-page timeout and retries with
//! exponential backoff.
//!
//! ```bash
//! cargo run --example parallel_tabs -- https://example.com https://example.org https://example.net https://www.iana.org
//! ```

use std::time::{Duration, Instant};

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::JugglerBrowser;
use futures_util::stream::{self, StreamExt};

type Error = Box<dyn std::error::Error + Send + Sync>;

/// Pages open at the same time.
const TABS: usize = 4;
const ATTEMPTS: u32 = 3;
const PAGE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
struct Scraped {
    url: String,
    title: String,
    links: usize,
    attempts: u32,
    took: Duration,
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut urls: Vec<String> = std::env::args().skip(1).collect();
    if urls.is_empty() {
        urls = [
            "https://example.com",
            "https://example.org",
            "https://example.net",
            "https://www.iana.org",
        ]
        .map(String::from)
        .to_vec();
    }
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .block_images(true)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;

    let started = Instant::now();
    // `buffer_unordered` keeps TABS scrapes in flight and yields results as
    // they finish.
    let results: Vec<_> = stream::iter(urls)
        .map(|url| {
            let browser = &browser;
            async move { (url.clone(), scrape_with_retries(browser, &url).await) }
        })
        .buffer_unordered(TABS)
        .collect()
        .await;

    let mut failed = 0;
    for (url, result) in results {
        match result {
            Ok(s) => println!(
                "{:<28} {:>3} links  {:>5} ms  (attempt {}) {}",
                s.url,
                s.links,
                s.took.as_millis(),
                s.attempts,
                s.title
            ),
            Err(error) => {
                failed += 1;
                eprintln!("{url:<28} FAILED: {error}");
            }
        }
    }
    println!("done in {:?}, {failed} failed", started.elapsed());
    browser.close().await?;
    Ok(())
}

async fn scrape_with_retries(browser: &JugglerBrowser, url: &str) -> Result<Scraped, Error> {
    let mut delay = Duration::from_millis(500);
    for attempt in 1..=ATTEMPTS {
        match tokio::time::timeout(PAGE_TIMEOUT, scrape_once(browser, url, attempt)).await {
            Ok(Ok(scraped)) => return Ok(scraped),
            Ok(Err(error)) if attempt < ATTEMPTS => {
                eprintln!("{url}: attempt {attempt} failed ({error}), retrying in {delay:?}")
            }
            Err(_) if attempt < ATTEMPTS => {
                eprintln!("{url}: attempt {attempt} timed out, retrying in {delay:?}")
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(format!("timed out after {ATTEMPTS} attempts").into()),
        }
        tokio::time::sleep(delay).await;
        delay *= 2;
    }
    unreachable!("the last attempt returns")
}

async fn scrape_once(browser: &JugglerBrowser, url: &str, attempt: u32) -> Result<Scraped, Error> {
    let started = Instant::now();
    // Each new page gets a fresh browser context: no shared cookies.
    let page = browser.new_page().await?;
    let result = async {
        page.goto(url).await?;
        let title = page.evaluate("document.title").await?;
        let links = page.locator("a[href]").count().await?;
        Ok::<_, Error>(Scraped {
            url: url.to_string(),
            title: title.as_str().unwrap_or_default().to_string(),
            links,
            attempts: attempt,
            took: started.elapsed(),
        })
    }
    .await;
    let _ = page.close().await; // close it whether the scrape worked or not
    result
}
