//! Record a page load to a HAR file (open it in browser dev tools).
//!
//! ```bash
//! cargo run -p camoufox-juggler --example har -- https://example.com session.har
//! ```

use std::path::PathBuf;
use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::har::HarLog;
use camoufox_juggler::NetworkEvent;

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let url = args.next().unwrap_or_else(|| "https://example.com".into());
    let output = PathBuf::from(args.next().unwrap_or_else(|| "session.har".into()));

    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;

    // Subscribe before navigating so no request is missed.
    let mut events = page.network_events();
    let mut har = HarLog::new();
    har.set_title(url.clone());
    har.start_page(&url);
    page.goto(&url).await?;

    // Drain events until the network has been quiet for two seconds.
    while let Ok(event) = tokio::time::timeout(Duration::from_secs(2), events.next()).await {
        let Some(event) = event? else { break };
        if let NetworkEvent::ResponseReceived(response) = &event {
            if let Ok(body) = page.response_body(&response.request_id).await {
                har.attach_body(&response.request_id, body);
            }
        }
        har.record(&event);
    }

    har.write_to(&output).await?;
    println!("{} entries written to {}", har.len(), output.display());
    browser.close().await?;
    Ok(())
}
