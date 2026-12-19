//! Health checks for browsers and pages.
//!
//! A browser can hang (the pipe stays open but nothing answers) or die
//! (crash, OOM kill). [`JugglerBrowser::health_check`] tells the cases
//! apart with a cheap `Browser.getInfo` round trip, and
//! [`JugglerPage::health_check`] does the same for one page with a trivial
//! evaluation. Orchestrated sessions restart unhealthy browsers with
//! [`crate::orchestrator::OrchestratedSession::ensure_healthy`].
//!
//! ```no_run
//! # async fn demo(mut browser: camoufox_juggler::JugglerBrowser) {
//! use std::time::Duration;
//!
//! let health = browser.health_check(Duration::from_secs(5)).await;
//! if !health.is_healthy() {
//!     eprintln!("browser is {health}; restarting");
//! }
//! # }
//! ```

use std::time::{Duration, Instant};

use crate::browser::JugglerBrowser;
use crate::connection::DEFAULT_COMMAND_TIMEOUT;
use crate::page::JugglerPage;
use crate::protocol::commands::GetInfo;

/// Result of a health check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// Answered within the timeout.
    Healthy {
        /// Round-trip time of the probe.
        latency: Duration,
    },
    /// Alive but did not answer in time (or answered with an error).
    Unresponsive {
        /// What went wrong.
        reason: String,
    },
    /// The process exited, the page crashed or the connection is gone.
    Dead {
        /// What went wrong.
        reason: String,
    },
}

impl Health {
    /// Whether the probe succeeded.
    pub fn is_healthy(&self) -> bool {
        matches!(self, Health::Healthy { .. })
    }

    /// Classifies a probe's error.
    fn from_error(error: crate::JugglerError) -> Self {
        if error.is_disconnected() {
            Health::Dead {
                reason: "connection closed".into(),
            }
        } else {
            Health::Unresponsive {
                reason: error.to_string(),
            }
        }
    }
}

impl std::fmt::Display for Health {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Health::Healthy { latency } => write!(f, "healthy ({latency:?})"),
            Health::Unresponsive { reason } => write!(f, "unresponsive: {reason}"),
            Health::Dead { reason } => write!(f, "dead: {reason}"),
        }
    }
}

impl JugglerBrowser {
    /// Checks the process is alive and the protocol answers within
    /// `timeout`.
    pub async fn health_check(&mut self, timeout: Duration) -> Health {
        if let Ok(Some(status)) = self.child.try_wait() {
            return Health::Dead {
                reason: format!("browser exited ({status})"),
            };
        }
        if self.connection().is_closed() {
            return Health::Dead {
                reason: "connection closed".into(),
            };
        }
        let started = Instant::now();
        match self.connection().call(None, &GetInfo {}, timeout).await {
            Ok(_) => Health::Healthy {
                latency: started.elapsed(),
            },
            Err(error) => Health::from_error(error),
        }
    }
}

impl JugglerPage {
    /// Checks the page's main frame still runs JavaScript within `timeout`
    /// (a busy loop or a dead content process fails this).
    pub async fn health_check(&self, timeout: Duration) -> Health {
        if self.is_crashed() {
            return Health::Dead {
                reason: "page crashed".into(),
            };
        }
        if self.is_detached() {
            return Health::Dead {
                reason: "page detached".into(),
            };
        }
        let started = Instant::now();
        let probe = self.evaluate_with_timeout("1", timeout.min(DEFAULT_COMMAND_TIMEOUT));
        match tokio::time::timeout(timeout, probe).await {
            Ok(Ok(_)) => Health::Healthy {
                latency: started.elapsed(),
            },
            Ok(Err(error)) => Health::from_error(error),
            Err(_) => Health::Unresponsive {
                reason: format!("no answer within {timeout:?}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_errors() {
        assert!(matches!(
            Health::from_error(crate::JugglerError::Disconnected),
            Health::Dead { .. }
        ));
        let timeout = Health::from_error(crate::JugglerError::timeout(
            "Browser.getInfo",
            Duration::from_secs(1),
        ));
        assert!(matches!(timeout, Health::Unresponsive { .. }));
        assert!(!timeout.is_healthy());
        assert_eq!(
            Health::Healthy {
                latency: Duration::from_millis(3)
            }
            .to_string(),
            "healthy (3ms)"
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn crashed_pages_are_dead() {
        let (page, tx, _feeder) = crate::page::tests::test_page();
        tx.send(crate::protocol::Event {
            method: "Page.crashed".into(),
            params: serde_json::json!({}),
            session_id: "session-1".into(),
        })
        .unwrap();
        page.wait_for_crash(Duration::from_secs(2)).await.unwrap();
        assert!(matches!(
            page.health_check(Duration::from_secs(1)).await,
            Health::Dead { .. }
        ));
    }
}
