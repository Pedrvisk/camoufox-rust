//! Advanced: rewrite traffic on the fly and record it to a HAR file.
//!
//! - adds a header to every request and rewrites one URL to another;
//! - mocks a JSON API with a canned response;
//! - fails a whole class of requests (fonts) with a network error;
//! - records everything, mocked responses included, to `rewrite.har`.
//!
//! ```bash
//! cargo run --example rewrite_requests -- https://example.com
//! ```

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::har::HarLog;
use camoufox_juggler::network::{FulfillResponse, RouteOverrides};
use camoufox_juggler::NetworkEvent;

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

    let mut events = page.network_events();
    page.set_request_interception(true).await?;

    let mut har = HarLog::new();
    har.set_title(url.clone());
    har.start_page(&url);

    let router = page.clone();
    let traffic = tokio::spawn(async move {
        let mut har = har;
        // Stop once the network has been quiet for three seconds.
        while let Ok(Ok(Some(event))) =
            tokio::time::timeout(Duration::from_secs(3), events.next()).await
        {
            har.record(&event);
            let NetworkEvent::RequestWillBeSent(request) = &event else {
                continue;
            };
            if !request.is_intercepted {
                continue;
            }
            let route = router.take_intercepted_request(request);
            let result = if request.url.contains("/api/profile") {
                route
                    .fulfill(FulfillResponse {
                        status: 200,
                        body: br#"{"name":"camoufox","plan":"pro"}"#.to_vec(),
                        headers: vec![("Cache-Control".into(), "no-store".into())],
                        content_type: Some("application/json".into()),
                    })
                    .await
            } else if [".woff", ".woff2", ".ttf"]
                .iter()
                .any(|ext| request.url.ends_with(ext))
            {
                route.abort_with("failed").await
            } else {
                let mut headers: Vec<(String, String)> = request
                    .headers
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                headers.push(("X-Crawler".into(), "camoufox-rust".into()));
                let url = request.url.replace("/old-path", "/new-path");
                route
                    .continue_request(RouteOverrides {
                        url: (url != request.url).then_some(url),
                        headers,
                        ..Default::default()
                    })
                    .await
            };
            if let Err(error) = result {
                eprintln!("routing {} failed: {error}", request.url);
            }
        }
        har
    });

    page.goto(&url).await?;
    let profile = page
        .evaluate("fetch('/api/profile').then(r => r.json())")
        .await?;
    println!("mocked API answered: {profile}");

    let har = traffic.await?;
    std::fs::write("rewrite.har", har.to_string()?)?;
    println!("recorded {} entries to rewrite.har", har.len());
    browser.close().await?;
    Ok(())
}
