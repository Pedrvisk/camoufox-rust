//! Visit many URLs with a few reused pages.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example page_pool -- https://example.com https://example.org https://example.net
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::pool::{PagePool, PoolOptions};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut urls: Vec<String> = std::env::args().skip(1).collect();
    if urls.is_empty() {
        urls = [
            "https://example.com",
            "https://example.org",
            "https://example.net",
        ]
        .map(String::from)
        .to_vec();
    }
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    {
        let pool = PagePool::new(
            &browser,
            PoolOptions {
                max_pages: 2, // at most two pages at once
                max_uses: 50, // recycle a page after 50 visits
                ..Default::default()
            },
        );
        let visits = urls.iter().map(|url| {
            let pool = &pool;
            async move {
                let page = pool.acquire().await?;
                page.goto(url).await?;
                let title = page.evaluate("document.title").await?;
                println!("{url} → {title} (page used {} times)", page.uses());
                Ok::<_, Error>(())
            } // the page returns to the pool here
        });
        for result in futures_util::future::join_all(visits).await {
            result?;
        }
        println!("{} idle pages left", pool.idle_count());
        pool.drain().await;
    }
    browser.close().await?;
    Ok(())
}
