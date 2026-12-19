//! Run several browsers, one persona per domain, with persistent rotation.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example orchestrator -- example.com example.org
//! ```
//!
//! Personas and the rotation state live in a SQLite store, so running the
//! example twice reuses the same persona for each domain.

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::rotation::RotationPolicy;
use camoufox_juggler::orchestrator::{Orchestrator, OrchestratorOptions};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut domains: Vec<String> = std::env::args().skip(1).collect();
    if domains.is_empty() {
        domains = vec!["example.com".into(), "example.org".into()];
    }

    let orchestrator = Orchestrator::new(OrchestratorOptions {
        base_options: LaunchOptions::builder()
            .headless(HeadlessMode::On)
            .build()?,
        store_spec: "sqlite".into(),
        policy: RotationPolicy::PerDomain,
        // At most two browsers at once; extra launches wait for a slot.
        concurrency: 2,
    })
    .await?;

    let mut tasks = Vec::new();
    for domain in domains {
        let orchestrator = orchestrator.clone();
        tasks.push(tokio::spawn(async move {
            let session = orchestrator.launch_for_domain(&domain).await?;
            let page = session.browser.new_page().await?;
            page.goto(&format!("https://{domain}/")).await?;
            let title = page.evaluate("document.title").await?;
            let user_agent = page.evaluate("navigator.userAgent").await?;
            println!(
                "{domain}: persona {} → {title} ({user_agent})",
                session.persona.id
            );
            session.close().await?;
            Ok::<_, Error>(())
        }));
    }
    for task in tasks {
        task.await??;
    }
    Ok(())
}
