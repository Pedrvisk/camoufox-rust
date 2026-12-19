//! Pin each persona to its own proxy and bench proxies that get blocked.
//!
//! `proxies.txt` holds one proxy per line (`#` comments allowed):
//!
//! ```text
//! http://user:pass@203.0.113.10:8000
//! socks5://203.0.113.11:1080
//! ```
//!
//! ```bash
//! cargo run --example persona_proxies -- proxies.txt shop.example news.example
//! ```
//!
//! Each domain gets its own persona (per-domain rotation), each persona is
//! pinned to the least used proxy and keeps it across runs. A proxy blocked
//! on more than half of its visits rests for an hour and its personas move
//! to another proxy.

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::rotation::RotationPolicy;
use camoufox_juggler::cloudflare::{solve, CloudflareOptions};
use camoufox_juggler::metrics::VisitOutcome;
use camoufox_juggler::orchestrator::{
    Orchestrator, OrchestratorOptions, RetireAction, RetirementPolicy,
};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let list = args.next().unwrap_or_else(|| "proxies.txt".into());
    let mut domains: Vec<String> = args.collect();
    if domains.is_empty() {
        domains = vec!["example.com".into(), "example.org".into()];
    }

    let orchestrator = Orchestrator::new(OrchestratorOptions {
        base_options: LaunchOptions::builder()
            .headless(HeadlessMode::On)
            // Timezone, locale and geolocation follow each proxy's exit IP.
            .geoip_auto()
            .build()?,
        store_spec: "sqlite".into(),
        policy: RotationPolicy::PerDomain,
        concurrency: 2,
    })
    .await?;
    orchestrator.set_proxy_list(&std::fs::read_to_string(&list)?)?;
    orchestrator.set_proxy_retirement_policy(Some(RetirementPolicy {
        max_block_rate: 0.5,
        min_visits: 4,
        action: RetireAction::Rest(Duration::from_secs(3600)),
    }));

    for domain in &domains {
        let mut session = orchestrator.launch_for_domain(domain).await?;
        let proxy = session
            .proxy
            .as_ref()
            .map(camoufox_juggler::orchestrator::proxy_key);
        println!(
            "{domain}: persona {} via {}",
            session.persona.id,
            proxy.unwrap_or_default()
        );
        let page = session.browser.new_page().await?;
        let outcome = match page.goto(&format!("https://{domain}/")).await {
            Ok(_) => VisitOutcome::from(solve(&page, &CloudflareOptions::default()).await?),
            Err(_) => VisitOutcome::Blocked,
        };
        session.record(outcome);
        // Counts for the persona and for its proxy.
        session.close().await?;
    }

    println!("\npins:");
    for (persona, proxy) in orchestrator.proxy_assignments().await {
        println!("  {persona} -> {proxy}");
    }
    println!("proxies:");
    for (proxy, m) in orchestrator.proxy_metrics().await {
        println!(
            "  {proxy}: {} visits, {:.0}% blocked",
            m.visits,
            m.block_rate() * 100.0
        );
    }
    for (proxy, until) in orchestrator.resting_proxies().await {
        println!("  resting: {proxy} until {until}");
    }
    Ok(())
}
