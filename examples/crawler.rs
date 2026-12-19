//! Advanced: a polite multi-domain crawler on top of the orchestrator.
//!
//! - one sticky persona per domain (`RotationPolicy::PerDomain`), stored in
//!   SQLite so identities survive restarts;
//! - whole browsers reused between sessions of the same persona
//!   (browser pool) and a few pages reused inside each session (page pool);
//! - at most `CONCURRENCY` domains crawled at once;
//! - every visit judged and recorded, personas that keep getting blocked
//!   rested automatically;
//! - hung or crashed browsers restarted with the same persona.
//!
//! ```bash
//! cargo run --example crawler -- https://example.com/ https://example.org/ https://www.iana.org/domains
//! camoufox persona metrics --store sqlite   # what happened, per persona
//! ```

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::rotation::RotationPolicy;
use camoufox_juggler::cloudflare::{solve, CloudflareOptions};
use camoufox_juggler::metrics::VisitOutcome;
use camoufox_juggler::orchestrator::{
    BrowserPoolOptions, Orchestrator, OrchestratorOptions, RetireAction, RetirementPolicy,
};
use camoufox_juggler::pool::PoolOptions;
use tokio::sync::Semaphore;

type Error = Box<dyn std::error::Error + Send + Sync>;

const CONCURRENCY: usize = 3;
const PAGES_PER_DOMAIN: usize = 2;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut urls: Vec<String> = std::env::args().skip(1).collect();
    if urls.is_empty() {
        urls = vec![
            "https://example.com/".into(),
            "https://example.org/".into(),
            "https://www.iana.org/domains".into(),
            "https://www.iana.org/about".into(),
        ];
    }

    // Group the URLs by host: one orchestrated session per domain.
    let mut by_domain: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for url in urls {
        let host = url
            .split("://")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .ok_or_else(|| format!("not a URL: {url}"))?
            .to_string();
        by_domain.entry(host).or_default().push(url);
    }

    let orchestrator = Orchestrator::with_browser_pool(
        OrchestratorOptions {
            base_options: LaunchOptions::builder()
                .headless(HeadlessMode::On)
                .block_images(true)
                .build()?,
            store_spec: "sqlite".into(),
            policy: RotationPolicy::PerDomain,
            concurrency: CONCURRENCY,
        },
        BrowserPoolOptions::default(),
    )
    .await?;
    orchestrator.set_retirement_policy(Some(RetirementPolicy {
        max_block_rate: 0.5,
        min_visits: 10,
        action: RetireAction::Rest(Duration::from_secs(3600)),
    }));

    let slots = Arc::new(Semaphore::new(CONCURRENCY));
    let mut tasks = Vec::new();
    for (domain, urls) in by_domain {
        let orchestrator = orchestrator.clone();
        let slots = slots.clone();
        tasks.push(tokio::spawn(async move {
            let _slot = slots.acquire_owned().await?;
            crawl_domain(&orchestrator, &domain, &urls).await
        }));
    }
    for task in tasks {
        if let Err(error) = task.await? {
            eprintln!("domain failed: {error}");
        }
    }

    for (persona, m) in orchestrator.metrics().await {
        println!(
            "{persona:<32} {:>3} visits {:>4.0}% blocked",
            m.visits,
            m.block_rate() * 100.0
        );
    }
    orchestrator.close_idle().await;
    Ok(())
}

async fn crawl_domain(
    orchestrator: &Orchestrator,
    domain: &str,
    urls: &[String],
) -> Result<(), Error> {
    let mut session = orchestrator.launch_for_domain(domain).await?;
    if session.ensure_healthy(Duration::from_secs(5)).await? {
        eprintln!("{domain}: browser restarted");
    }
    println!(
        "{domain}: persona {} (browser reused: {})",
        session.persona.id,
        session.reused_browser()
    );

    let mut outcomes = Vec::new();
    {
        let pool = session.page_pool(PoolOptions {
            max_pages: PAGES_PER_DOMAIN,
            ..Default::default()
        });
        let visits = urls.iter().map(|url| {
            let pool = &pool;
            async move {
                let page = pool.acquire().await?;
                page.goto(url).await?;
                // Clears Cloudflare when there is a challenge; tells us
                // whether there was one either way.
                let cloudflare = solve(
                    &page,
                    &CloudflareOptions {
                        timeout: Duration::from_secs(30),
                        ..Default::default()
                    },
                )
                .await?;
                let outcome = match page.evaluate("document.title").await? {
                    serde_json::Value::String(title) if looks_blocked(&title) => {
                        VisitOutcome::Blocked
                    }
                    title => {
                        println!("  {url} → {title}");
                        VisitOutcome::from(cloudflare)
                    }
                };
                Ok::<_, Error>(outcome)
            }
        });
        for result in futures_util::future::join_all(visits).await {
            match result {
                Ok(outcome) => outcomes.push(outcome),
                Err(error) => {
                    eprintln!("  visit failed: {error}");
                    outcomes.push(VisitOutcome::Blocked);
                }
            }
        }
        pool.drain().await;
    }
    for outcome in outcomes {
        session.record(outcome);
    }
    session.close().await?; // metrics persisted, browser back to the pool
    Ok(())
}

fn looks_blocked(title: &str) -> bool {
    let title = title.to_ascii_lowercase();
    ["access denied", "forbidden", "blocked", "captcha"]
        .iter()
        .any(|needle| title.contains(needle))
}
