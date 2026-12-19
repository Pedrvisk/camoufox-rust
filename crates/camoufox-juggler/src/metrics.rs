//! Per-persona outcome metrics.
//!
//! Orchestrated sessions count what happened while a persona browsed:
//! page visits, blocks, Cloudflare challenges and browser restarts. The
//! counters are merged into the orchestrator's persisted bookkeeping when
//! the session closes, so block rates survive restarts and can steer which
//! personas to retire.
//!
//! ```no_run
//! # async fn demo(orchestrator: camoufox_juggler::Orchestrator) -> camoufox_core::Result<()> {
//! use camoufox_juggler::metrics::VisitOutcome;
//!
//! let mut session = orchestrator.launch_for_domain("shop.example").await?;
//! session.record(VisitOutcome::Ok);
//! session.record(VisitOutcome::Blocked);
//! session.close().await?; // merged into the store
//!
//! for (persona, metrics) in orchestrator.metrics().await {
//!     println!("{persona}: {:.0}% blocked", metrics.block_rate() * 100.0);
//! }
//! # Ok(())
//! # }
//! ```

use serde::{Deserialize, Serialize};

use crate::cloudflare::CloudflareOutcome;

/// How one page visit went, as judged by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisitOutcome {
    /// The content was reachable.
    Ok,
    /// The site refused the visit (403 page, captcha wall, ban notice…).
    Blocked,
    /// A Cloudflare challenge was met; counts as blocked when it did not
    /// clear.
    Cloudflare(CloudflareOutcome),
}

impl From<CloudflareOutcome> for VisitOutcome {
    fn from(outcome: CloudflareOutcome) -> Self {
        VisitOutcome::Cloudflare(outcome)
    }
}

/// Counters for one persona.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersonaMetrics {
    /// Closed (tracked) sessions.
    pub sessions: u64,
    /// Recorded page visits.
    pub visits: u64,
    /// Visits that were blocked (including uncleared challenges).
    pub blocked: u64,
    /// Cloudflare challenges met.
    pub challenges: u64,
    /// Challenges that cleared.
    pub challenges_cleared: u64,
    /// Browser restarts after failed health checks.
    pub restarts: u64,
    /// Unix time (seconds) of the last closed session.
    pub last_used: Option<u64>,
}

impl PersonaMetrics {
    /// Counts one visit.
    pub fn record(&mut self, outcome: VisitOutcome) {
        self.visits += 1;
        match outcome {
            VisitOutcome::Ok => {}
            VisitOutcome::Blocked => self.blocked += 1,
            VisitOutcome::Cloudflare(CloudflareOutcome::NoChallenge) => {}
            VisitOutcome::Cloudflare(CloudflareOutcome::Cleared { .. }) => {
                self.challenges += 1;
                self.challenges_cleared += 1;
            }
            VisitOutcome::Cloudflare(CloudflareOutcome::TimedOut { .. }) => {
                self.challenges += 1;
                self.blocked += 1;
            }
        }
    }

    /// Share of visits that were blocked (`0.0` without visits).
    pub fn block_rate(&self) -> f64 {
        ratio(self.blocked, self.visits)
    }

    /// Share of visits that met a Cloudflare challenge.
    pub fn challenge_rate(&self) -> f64 {
        ratio(self.challenges, self.visits)
    }

    /// Share of challenges that cleared (`1.0` without challenges).
    pub fn challenge_pass_rate(&self) -> f64 {
        if self.challenges == 0 {
            1.0
        } else {
            ratio(self.challenges_cleared, self.challenges)
        }
    }

    /// Adds another set of counters (keeps the latest `last_used`).
    pub fn merge(&mut self, other: &PersonaMetrics) {
        self.sessions += other.sessions;
        self.visits += other.visits;
        self.blocked += other.blocked;
        self.challenges += other.challenges;
        self.challenges_cleared += other.challenges_cleared;
        self.restarts += other.restarts;
        self.last_used = self.last_used.max(other.last_used);
    }
}

fn ratio(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        part as f64 / total as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloudflare::ChallengeKind;

    #[test]
    fn counts_outcomes_and_rates() {
        let mut metrics = PersonaMetrics::default();
        metrics.record(VisitOutcome::Ok);
        metrics.record(VisitOutcome::Blocked);
        metrics.record(CloudflareOutcome::NoChallenge.into());
        metrics.record(
            CloudflareOutcome::Cleared {
                kind: ChallengeKind::Interstitial,
                clicked: false,
            }
            .into(),
        );
        metrics.record(
            CloudflareOutcome::TimedOut {
                kind: ChallengeKind::Interstitial,
            }
            .into(),
        );
        assert_eq!(metrics.visits, 5);
        assert_eq!(metrics.blocked, 2);
        assert_eq!(metrics.challenges, 2);
        assert_eq!(metrics.challenges_cleared, 1);
        assert!((metrics.block_rate() - 0.4).abs() < 1e-9);
        assert!((metrics.challenge_pass_rate() - 0.5).abs() < 1e-9);
        assert_eq!(PersonaMetrics::default().block_rate(), 0.0);
        assert_eq!(PersonaMetrics::default().challenge_pass_rate(), 1.0);

        let mut total = PersonaMetrics {
            last_used: Some(10),
            ..Default::default()
        };
        total.merge(&PersonaMetrics {
            sessions: 1,
            last_used: Some(20),
            ..metrics
        });
        assert_eq!(total.sessions, 1);
        assert_eq!(total.visits, 5);
        assert_eq!(total.last_used, Some(20));
    }
}
