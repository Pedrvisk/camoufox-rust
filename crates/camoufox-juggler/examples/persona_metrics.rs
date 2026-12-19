//! Track how each persona does and bench the ones that get blocked.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example persona_metrics -- shop.example news.example
//! camoufox persona metrics --store sqlite   # the same numbers from the CLI
//! ```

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
        concurrency: 2,
    })
    .await?;
    // Rest a persona for 6 hours once it is blocked on more than 30% of
    // at least 20 visits.
    orchestrator.set_retirement_policy(Some(RetirementPolicy {
        max_block_rate: 0.3,
        min_visits: 20,
        action: RetireAction::Rest(Duration::from_secs(6 * 3600)),
    }));

    for domain in &domains {
        let mut session = orchestrator.launch_for_domain(domain).await?;
        let page = session.browser.new_page().await?;
        page.goto(&format!("https://{domain}/")).await?;
        // A Cloudflare outcome counts challenges; plain pages count as Ok.
        let outcome = solve(&page, &CloudflareOptions::default()).await?;
        session.record(VisitOutcome::from(outcome));
        session.close().await?; // merged into the store
    }

    for (persona, m) in orchestrator.metrics().await {
        println!(
            "{persona}: {} visits, {:.0}% blocked, {:.0}% challenges passed",
            m.visits,
            m.block_rate() * 100.0,
            m.challenge_pass_rate() * 100.0
        );
    }
    println!("resting: {:?}", orchestrator.resting().await);
    println!("retired: {:?}", orchestrator.retired().await);
    Ok(())
}
