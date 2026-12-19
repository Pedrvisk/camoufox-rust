//! `on_failure` / `on_success` / `on_recovered`: a JSON POST to any URL
//! when a run ends, optionally signed with HMAC-SHA256.
//!
//! Body:
//!
//! ```json
//! {
//!   "event": "failure",
//!   "automation": { "id": "prices", "name": "Prices" },
//!   "run": { "id": "...", "status": "failed", "trigger": "schedule", "attempt": 2,
//!            "started_at": "...", "finished_at": "...", "duration_ms": 1234,
//!            "error": "...", "failed_step": "click #buy", "outputs": {} },
//!   "view": "camoufox auto show-run <run id>"
//! }
//! ```
//!
//! With `hmac_secret: "name"`, the header `X-Camoufox-Signature:
//! sha256=<hex>` holds HMAC-SHA256 of the body keyed with that stored
//! secret. Failed deliveries are tried 3 times (after 1 s and 3 s).

use std::time::Duration;

use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;

use crate::config::WebhookConfig;
use crate::model::{AutomationRecord, EventKind, Level, Run, RunEvent, RunStatus};

/// Which hook a finished run fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    /// The run failed or timed out, and no retry follows.
    Failure,
    /// The run succeeded.
    Success,
    /// The run succeeded and the previous one had failed.
    Recovered,
}

impl HookEvent {
    /// Name used in the body.
    pub fn as_str(self) -> &'static str {
        match self {
            HookEvent::Failure => "failure",
            HookEvent::Success => "success",
            HookEvent::Recovered => "recovered",
        }
    }
}

/// The hooks to call for `run`, given the automation's status before it
/// and whether a retry will follow.
pub fn hooks_for<'a>(
    automation: &'a AutomationRecord,
    run: &Run,
    previous: Option<RunStatus>,
    will_retry: bool,
) -> Vec<(HookEvent, &'a WebhookConfig)> {
    let c = &automation.config;
    let mut out = Vec::new();
    if run.status.is_failure() {
        if !will_retry {
            if let Some(h) = &c.on_failure {
                out.push((HookEvent::Failure, h));
            }
        }
    } else if run.status == RunStatus::Succeeded {
        if previous.is_some_and(|p| p.is_failure()) {
            if let Some(h) = &c.on_recovered {
                out.push((HookEvent::Recovered, h));
            }
        }
        if let Some(h) = &c.on_success {
            out.push((HookEvent::Success, h));
        }
    }
    out
}

/// The JSON body for one hook.
pub fn payload(
    event: HookEvent,
    automation: &AutomationRecord,
    run: &Run,
    events: &[RunEvent],
) -> Value {
    let failed_step = events
        .iter()
        .rev()
        .find(|e| e.kind == EventKind::Step && e.level == Level::Error)
        .map(|e| e.message.clone());
    json!({
        "event": event.as_str(),
        "automation": {
            "id": automation.id,
            "name": automation.config.name,
            "version": automation.version,
        },
        "run": {
            "id": run.id,
            "status": run.status.as_str(),
            "trigger": run.trigger.as_str(),
            "attempt": run.attempt,
            "scheduled_for": run.scheduled_for,
            "started_at": run.started_at,
            "finished_at": run.finished_at,
            "duration_ms": run.duration().map(|d| d.as_millis() as i64),
            "error": run.error,
            "failed_step": failed_step,
            "outputs": run.outputs,
        },
        "view": format!("camoufox auto show-run {}", run.id),
    })
}

/// `sha256=<hex>` of the body keyed with `key`.
pub fn sign(key: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any key length");
    mac.update(body);
    let bytes = mac.finalize().into_bytes();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

/// Sends one hook; returns the final HTTP status or the error text.
pub async fn deliver(
    client: &reqwest::Client,
    url: &str,
    body: &Value,
    signing_key: Option<&str>,
) -> std::result::Result<u16, String> {
    let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let signature = signing_key.map(|k| sign(k, &bytes));
    let mut last = String::new();
    for (i, wait) in [0u64, 1, 3].into_iter().enumerate() {
        if wait > 0 {
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
        let mut req = client
            .post(url)
            .header("content-type", "application/json")
            .header("user-agent", "camoufox-automation")
            .timeout(Duration::from_secs(15))
            .body(bytes.clone());
        if let Some(sig) = &signature {
            req = req.header("x-camoufox-signature", sig);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => return Ok(resp.status().as_u16()),
            Ok(resp) => {
                last = format!("HTTP {} (attempt {})", resp.status().as_u16(), i + 1);
                // A 4xx other than 408/429 will not get better.
                let s = resp.status().as_u16();
                if (400..500).contains(&s) && s != 408 && s != 429 {
                    break;
                }
            }
            Err(e) => last = format!("{e} (attempt {})", i + 1),
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_known_value() {
        // RFC 4231 test case 2.
        assert_eq!(
            sign("Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
