//! Block images and trackers, and answer one URL with a canned response.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example intercept -- https://example.com
//! ```

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::network::FulfillResponse;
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

    // Route requests in the background while the page loads.
    let router = page.clone();
    let routing = tokio::spawn(async move {
        let (mut blocked, mut passed) = (0, 0);
        while let Ok(Some(event)) = events.next().await {
            let NetworkEvent::RequestWillBeSent(request) = event else {
                continue;
            };
            if !request.is_intercepted {
                continue;
            }
            let route = router.take_intercepted_request(&request);
            if request.url.ends_with("/robots.txt") {
                route
                    .fulfill(FulfillResponse::text(200, "text/plain", "User-agent: *\n"))
                    .await?;
            } else if [".png", ".jpg", ".gif", "analytics", "tracker"]
                .iter()
                .any(|needle| request.url.contains(needle))
            {
                blocked += 1;
                route.abort().await?;
            } else {
                passed += 1;
                route.continue_request(Default::default()).await?;
            }
        }
        Ok::<_, Error>((blocked, passed))
    });

    page.goto(&url).await?;
    let robots = page
        .evaluate("fetch('/robots.txt').then(r => r.text())")
        .await?;
    println!("robots.txt (fulfilled locally): {robots}");

    tokio::time::sleep(Duration::from_millis(500)).await;
    browser.close().await?;
    if let Ok(Ok((blocked, passed))) = routing.await {
        println!("{blocked} requests blocked, {passed} passed through");
    }
    Ok(())
}
