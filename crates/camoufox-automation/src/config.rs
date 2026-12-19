//! The `config(#{ ... })` block at the top of every automation script.
//!
//! An automation is a single Rhai file. Its first statement is a call to
//! `config` with a map literal holding the schedule, retries, persona and
//! the rest of the settings; the code after it is the script that drives
//! the browser:
//!
//! ```rhai
//! config(#{
//!     id: "prices",
//!     schedule: "0 0 9,18 * * *",
//!     timezone: "America/Sao_Paulo",
//!     retries: 1,
//! });
//!
//! let page = browser.new_page();
//! page.navigate("https://example.com");
//! ```
//!
//! [`parse_config`] reads the block without running the script: it
//! evaluates the file in an engine that has no browser, HTTP or secrets
//! and stops as soon as `config` is called.

use std::collections::BTreeMap;
use std::time::Duration;

use camoufox_core::error::{CamoufoxError, Result};
use serde::{Deserialize, Serialize};

use crate::duration::parse_duration;
use crate::schedule::Schedule;

/// What to do with runs the daemon missed while it was down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    /// Ignore them and wait for the next slot (default).
    #[default]
    Skip,
    /// Run once at startup if the latest missed slot is recent enough
    /// (`missed_max_age`, default 6h).
    RunOnce,
    /// Run every missed slot, up to `missed_max` (default 10).
    CatchUp,
}

/// What to do when a run is due while the previous one still runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    /// Don't start it (default).
    #[default]
    Skip,
    /// Start it as soon as the running one ends (at most one waits).
    Queue,
    /// Start it anyway.
    Allow,
}

/// A webhook called when a run ends a certain way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookConfig {
    /// URL that receives a JSON POST.
    pub webhook: String,
    /// Name of a stored secret used to sign the body (HMAC-SHA256 in the
    /// `X-Camoufox-Signature` header).
    #[serde(default)]
    pub hmac_secret: Option<String>,
}

/// Settings of one automation, as written in its `config()` block.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AutomationConfig {
    /// Stable id (defaults to the file name without `.rhai`).
    pub id: Option<String>,
    /// Human-readable name.
    pub name: Option<String>,
    /// Free text shown in listings.
    pub description: Option<String>,
    /// Whether the scheduler runs it (default `true`).
    pub enabled: Option<bool>,

    /// Cron expression, seconds optional (`"0 */30 8-20 * * MON-FRI"`).
    pub schedule: Option<String>,
    /// Fixed interval between runs (`"45m"`), counted from the end of the
    /// previous run.
    pub every: Option<String>,
    /// A single run at this local time (`"2027-01-10T09:00"`).
    pub once: Option<String>,
    /// IANA time zone for `schedule` and `once` (default: UTC).
    pub timezone: Option<String>,
    /// Random delay added to each scheduled start (`"5m"`).
    pub jitter: Option<String>,
    /// Missed-run policy.
    pub missed: MissedPolicy,
    /// `run_once`: ignore missed slots older than this (default `"6h"`).
    pub missed_max_age: Option<String>,
    /// `catch_up`: run at most this many missed slots (default 10).
    pub missed_max: Option<u32>,
    /// Overlap policy.
    pub overlap: OverlapPolicy,
    /// Run time limit (default `"10m"`).
    pub timeout: Option<String>,
    /// Extra attempts after a failed run (default 0).
    pub retries: u32,
    /// Delay before the first retry, doubled each time (default `"1m"`).
    pub retry_backoff: Option<String>,

    /// Stored persona id to browse as.
    pub persona: Option<String>,
    /// Persona store spec (default `file`, same as the CLI).
    pub store: Option<String>,
    /// Fingerprint OS when no persona is given (`windows`, `macos`, `linux`).
    pub os: Option<String>,
    /// Headless browser (default `true`).
    pub headless: Option<bool>,
    /// Proxy URL (`http://user:pass@host:port`, `socks5://…`).
    pub proxy: Option<String>,
    /// Enable humanized cursor + COOP off so `page.solve_cloudflare()`
    /// gets the best pass rate.
    pub solve_cloudflare: bool,

    /// Values the script reads as `vars.<name>`.
    pub vars: BTreeMap<String, serde_json::Value>,

    /// Called when a run fails or times out.
    pub on_failure: Option<WebhookConfig>,
    /// Called when a run succeeds.
    pub on_success: Option<WebhookConfig>,
    /// Called when a run succeeds right after a failed one.
    pub on_recovered: Option<WebhookConfig>,

    /// Keep at most this many runs of this automation (default 200).
    pub keep_runs: Option<u32>,
    /// Delete successful runs older than this many days (default 30).
    pub keep_days: Option<u32>,
    /// Delete failed runs older than this many days (default 90).
    pub keep_failed_days: Option<u32>,
    /// Take a screenshot when the script fails (default `true`).
    pub screenshot_on_error: Option<bool>,
    /// Rhai operation budget (default 0 = unlimited, the timeout applies).
    pub max_operations: Option<u64>,
}

impl AutomationConfig {
    /// Whether the scheduler should run it.
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// The schedule (manual when none of `schedule`/`every`/`once` is set).
    pub fn schedule(&self) -> Result<Schedule> {
        Schedule::from_config(self)
    }

    /// Run time limit.
    pub fn timeout(&self) -> Duration {
        self.duration_or(&self.timeout, Duration::from_secs(600))
    }

    /// Jitter window (zero when unset).
    pub fn jitter(&self) -> Duration {
        self.duration_or(&self.jitter, Duration::ZERO)
    }

    /// First retry delay.
    pub fn retry_backoff(&self) -> Duration {
        self.duration_or(&self.retry_backoff, Duration::from_secs(60))
    }

    /// Oldest missed slot `run_once` still honours.
    pub fn missed_max_age(&self) -> Duration {
        self.duration_or(&self.missed_max_age, Duration::from_secs(6 * 3600))
    }

    /// Headless unless set to `false`.
    pub fn headless(&self) -> bool {
        self.headless.unwrap_or(true)
    }

    /// Screenshot on error unless set to `false`.
    pub fn screenshot_on_error(&self) -> bool {
        self.screenshot_on_error.unwrap_or(true)
    }

    fn duration_or(&self, value: &Option<String>, default: Duration) -> Duration {
        value
            .as_deref()
            .and_then(|v| parse_duration(v).ok())
            .unwrap_or(default)
    }

    /// Checks every field that has a format (durations, cron, time zone,
    /// OS, ids) and returns the first problem.
    pub fn validate(&self) -> Result<()> {
        for (key, value) in [
            ("timeout", &self.timeout),
            ("jitter", &self.jitter),
            ("retry_backoff", &self.retry_backoff),
            ("missed_max_age", &self.missed_max_age),
            ("every", &self.every),
        ] {
            if let Some(v) = value {
                parse_duration(v).map_err(|e| invalid(&format!("{key}: {e}")))?;
            }
        }
        if let Some(id) = &self.id {
            validate_id(id)?;
        }
        if let Some(os) = &self.os {
            if !["windows", "macos", "linux"].contains(&os.as_str()) {
                return Err(invalid(&format!(
                    "os: '{os}' (expected windows, macos or linux)"
                )));
            }
        }
        for (key, hook) in [
            ("on_failure", &self.on_failure),
            ("on_success", &self.on_success),
            ("on_recovered", &self.on_recovered),
        ] {
            if let Some(hook) = hook {
                if !(hook.webhook.starts_with("http://") || hook.webhook.starts_with("https://")) {
                    return Err(invalid(&format!("{key}.webhook must be an http(s) URL")));
                }
            }
        }
        self.schedule()?;
        Ok(())
    }
}

/// Ids are used in file names and URLs: letters, digits, `-`, `_`, `.`.
pub fn validate_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 100
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !id.starts_with('.');
    if ok {
        Ok(())
    } else {
        Err(invalid(&format!(
            "id '{id}': use letters, digits, '-', '_' or '.' (max 100)"
        )))
    }
}

/// Signal used to stop the script once `config()` has been read.
const STOP: &str = "__camoufox_config_read__";

/// Reads the `config(#{ ... })` block of a script without running the
/// rest. Also compiles the whole script, so syntax errors anywhere are
/// reported.
pub fn parse_config(script: &str) -> Result<AutomationConfig> {
    use std::sync::{Arc, Mutex};

    let mut engine = rhai::Engine::new();
    engine.set_max_operations(100_000);
    engine.set_max_expr_depths(64, 64);
    engine.on_print(|_| {});
    engine.on_debug(|_, _, _| {});
    let captured: Arc<Mutex<Option<rhai::Map>>> = Arc::default();
    let sink = captured.clone();
    engine.register_fn(
        "config",
        move |map: rhai::Map| -> std::result::Result<(), Box<rhai::EvalAltResult>> {
            *sink.lock().unwrap() = Some(map);
            Err(STOP.into())
        },
    );

    let ast = engine.compile(script).map_err(|e| {
        let pos = e.1;
        invalid(&format!("syntax error{}: {}", position(pos), e.0))
    })?;

    let outcome = engine.run_ast(&ast);
    let map = captured.lock().unwrap().take();
    let Some(map) = map else {
        return Err(match outcome {
            Ok(()) => invalid("the script has no config(#{ ... }) block"),
            Err(e) => invalid(&format!(
                "config(#{{ ... }}) must be the first statement and use only literal values ({e})"
            )),
        });
    };
    let config: AutomationConfig = rhai::serde::from_dynamic(&rhai::Dynamic::from_map(map))
        .map_err(|e| {
            invalid(&format!(
                "config: {}",
                e.to_string().replace(" (line 0, position 0)", "")
            ))
        })?;
    config.validate()?;
    Ok(config)
}

fn position(pos: rhai::Position) -> String {
    match (pos.line(), pos.position()) {
        (Some(line), Some(col)) => format!(" at line {line}, column {col}"),
        (Some(line), None) => format!(" at line {line}"),
        _ => String::new(),
    }
}

fn invalid(message: &str) -> CamoufoxError {
    CamoufoxError::Automation(message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_config_without_running_the_script() {
        let script = r#"
            config(#{
                id: "prices",
                schedule: "0 0 9,18 * * *",
                timezone: "America/Sao_Paulo",
                retries: 2,
                timeout: "5m",
                vars: #{ product: "123", limit: 5 },
                on_failure: #{ webhook: "https://example.com/hook" },
            });
            let page = browser.new_page(); // never runs
            page.navigate("https://example.com");
        "#;
        let config = parse_config(script).unwrap();
        assert_eq!(config.id.as_deref(), Some("prices"));
        assert_eq!(config.retries, 2);
        assert_eq!(config.timeout(), Duration::from_secs(300));
        assert_eq!(config.vars["product"], serde_json::json!("123"));
        assert_eq!(config.vars["limit"], serde_json::json!(5));
        assert_eq!(
            config.on_failure.as_ref().unwrap().webhook,
            "https://example.com/hook"
        );
        assert!(config.is_enabled());
    }

    #[test]
    fn rejects_missing_config() {
        let err = parse_config("let x = 1;").unwrap_err().to_string();
        assert!(err.contains("no config"), "{err}");
    }

    #[test]
    fn rejects_code_before_config() {
        let err = parse_config("browser.new_page(); config(#{});")
            .unwrap_err()
            .to_string();
        assert!(err.contains("first statement"), "{err}");
    }

    #[test]
    fn rejects_unknown_keys() {
        let err = parse_config(r#"config(#{ shedule: "* * * * *" });"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("shedule"), "{err}");
    }

    #[test]
    fn reports_syntax_errors_with_line() {
        let err = parse_config("config(#{});\nlet x = ;")
            .unwrap_err()
            .to_string();
        assert!(err.contains("line 2"), "{err}");
    }

    #[test]
    fn validates_formats() {
        for bad in [
            r#"config(#{ timeout: "5x" });"#,
            r#"config(#{ schedule: "not a cron" });"#,
            r#"config(#{ schedule: "* * * * *", timezone: "Mars/Base" });"#,
            r#"config(#{ id: "../etc" });"#,
            r#"config(#{ os: "beos" });"#,
            r#"config(#{ on_failure: #{ webhook: "ftp://x" } });"#,
            r#"config(#{ schedule: "* * * * *", every: "5m" });"#,
        ] {
            assert!(parse_config(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn manual_when_no_schedule() {
        let config = parse_config("config(#{});").unwrap();
        assert!(matches!(config.schedule().unwrap(), Schedule::Manual));
    }
}
