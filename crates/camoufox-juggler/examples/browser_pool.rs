//! Reuse whole browsers across orchestrated sessions of the same persona.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example browser_pool
//! ```

use std::time::{Duration, Instant};

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::rotation::RotationPolicy;
use camoufox_juggler::orchestrator::{BrowserPoolOptions, Orchestrator, OrchestratorOptions};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let orchestrator = Orchestrator::with_browser_pool(
        OrchestratorOptions {
            base_options: LaunchOptions::builder()
                .headless(HeadlessMode::On)
                .build()?,
            store_spec: "memory".into(),
            // One persona for everything, so every session can reuse it.
            policy: RotationPolicy::None,
            concurrency: 1,
        },
        BrowserPoolOptions {
            max_idle: 2,
            max_uses: 10,
            idle_timeout: Some(Duration::from_secs(120)),
            ..Default::default()
        },
    )
    .await?;

    for round in 1..=3 {
        let started = Instant::now();
        let session = orchestrator.launch().await?;
        let ready = started.elapsed();
        let page = session.browser.new_page().await?;
        page.goto("https://example.com").await?;
        println!(
            "session {round}: browser ready in {ready:?} (reused: {}, uses: {})",
            session.reused_browser(),
            session.browser_uses()
        );
        session.close().await?; // the browser goes back to the pool
    }

    println!(
        "{} idle browser(s) in the pool",
        orchestrator.idle_browsers().await
    );
    orchestrator.close_idle().await;
    Ok(())
}
