//! Advanced: audit several stored personas. For each one, launch it, check
//! that what the page sees (user agent, platform, screen, languages,
//! timezone, WebGL…) matches the generated fingerprint, and print a
//! summary table. Exits non-zero when any persona leaks.
//!
//! ```bash
//! cargo run --example fingerprint_audit -- 3   # audit 3 personas (seeds 1..=3)
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::fingerprint::FingerprintRequest;
use camoufox_store::{open, PersonaStore};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let count: u64 = std::env::args()
        .nth(1)
        .map(|n| n.parse())
        .transpose()?
        .unwrap_or(3);
    // Personas live in the default SQLite store, so the same seeds give
    // the same identities next time.
    let store = PersonaStore::new(open("sqlite").await?);

    let mut leaks = 0;
    println!(
        "{:<14} {:<8} {:>6} {:<}",
        "PERSONA", "RESULT", "CHECKS", "USER AGENT"
    );
    for seed in 1..=count {
        let persona = store
            .get_or_generate(
                &format!("audit-{seed}"),
                None::<String>,
                FingerprintRequest {
                    seed: Some(seed),
                    ..Default::default()
                },
            )
            .await?;
        let user_agent = persona.fingerprint.fingerprint.navigator.user_agent.clone();
        let options = LaunchOptions::builder()
            .headless(HeadlessMode::On)
            .persona(persona.clone())
            .build()?;
        let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
        let page = browser.new_page().await?;
        page.goto("about:blank").await?;
        let report = camoufox_juggler::verify_fingerprint(&page, &browser.prepared.config).await?;
        let failed: Vec<_> = report.checks.iter().filter(|c| !c.passed).collect();
        println!(
            "{:<14} {:<8} {:>6} {}",
            persona.id,
            if failed.is_empty() { "ok" } else { "LEAK" },
            report.checks.len(),
            user_agent
        );
        for check in &failed {
            leaks += 1;
            println!(
                "    {}: expected {}, page saw {}",
                check.surface, check.expected, check.actual
            );
        }
        browser.close().await?;
    }
    if leaks > 0 {
        return Err(format!("{leaks} surface(s) leaked").into());
    }
    println!("all personas consistent");
    Ok(())
}
