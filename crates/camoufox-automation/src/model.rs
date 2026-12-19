//! Records kept in the automation store: automations, runs and the
//! events and artifacts of each run.

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::config::AutomationConfig;

/// A registered automation (one `.rhai` file).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutomationRecord {
    /// Stable id.
    pub id: String,
    /// The full script, `config()` block included.
    pub script: String,
    /// The parsed `config()` block.
    pub config: AutomationConfig,
    /// File it was added from, if any (`auto serve --watch` keeps it in
    /// sync).
    pub source_path: Option<String>,
    /// Whether the scheduler runs it. Starts as `config.enabled`, then
    /// `auto enable` / `auto disable` decide.
    pub enabled: bool,
    /// Bumped each time the script changes.
    pub version: u32,
    /// When it was first added.
    pub created_at: Timestamp,
    /// When the script last changed.
    pub updated_at: Timestamp,
    /// Next scheduled start (`None` = manual or nothing left).
    pub next_run_at: Option<Timestamp>,
    /// Start of the last run.
    pub last_run_at: Option<Timestamp>,
    /// End of the last run (interval schedules count from it).
    pub last_end_at: Option<Timestamp>,
    /// Status of the last finished run.
    pub last_status: Option<RunStatus>,
}

impl AutomationRecord {
    /// Display name (`config.name`, else the id).
    pub fn name(&self) -> &str {
        self.config.name.as_deref().unwrap_or(&self.id)
    }
}

/// Where a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Waiting for a concurrency slot.
    Queued,
    /// Running now.
    Running,
    /// The script finished without error.
    Succeeded,
    /// The script (or the browser) failed.
    Failed,
    /// The run hit its timeout.
    TimedOut,
    /// Stopped by hand.
    Cancelled,
    /// The process died while it ran.
    Interrupted,
}

impl RunStatus {
    /// Lowercase name (`succeeded`).
    pub fn as_str(&self) -> &'static str {
        match self {
            RunStatus::Queued => "queued",
            RunStatus::Running => "running",
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
            RunStatus::TimedOut => "timed_out",
            RunStatus::Cancelled => "cancelled",
            RunStatus::Interrupted => "interrupted",
        }
    }

    /// Parses [`RunStatus::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "queued" => RunStatus::Queued,
            "running" => RunStatus::Running,
            "succeeded" | "ok" | "success" => RunStatus::Succeeded,
            "failed" | "failure" => RunStatus::Failed,
            "timed_out" | "timeout" => RunStatus::TimedOut,
            "cancelled" => RunStatus::Cancelled,
            "interrupted" => RunStatus::Interrupted,
            _ => return None,
        })
    }

    /// Whether the run has ended.
    pub fn is_finished(&self) -> bool {
        !matches!(self, RunStatus::Queued | RunStatus::Running)
    }

    /// Whether the run ended badly.
    pub fn is_failure(&self) -> bool {
        matches!(
            self,
            RunStatus::Failed | RunStatus::TimedOut | RunStatus::Interrupted
        )
    }
}

/// Why a run started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// Its scheduled time came.
    Schedule,
    /// Started by hand.
    Manual,
    /// Retry of a failed run.
    Retry,
    /// A slot missed while the daemon was down.
    CatchUp,
}

impl Trigger {
    /// Lowercase name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Trigger::Schedule => "schedule",
            Trigger::Manual => "manual",
            Trigger::Retry => "retry",
            Trigger::CatchUp => "catch_up",
        }
    }

    /// Parses [`Trigger::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "schedule" => Trigger::Schedule,
            "manual" => Trigger::Manual,
            "retry" => Trigger::Retry,
            "catch_up" => Trigger::CatchUp,
            _ => return None,
        })
    }
}

/// One execution of an automation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    /// Unique id (`<automation>-<yyyymmddHHMMSS>-<random>`).
    pub id: String,
    /// The automation.
    pub automation_id: String,
    /// Script version that ran.
    pub version: u32,
    /// Why it started.
    pub trigger: Trigger,
    /// Current status.
    pub status: RunStatus,
    /// 1 for the first attempt, 2+ for retries.
    pub attempt: u32,
    /// Slot it was scheduled for.
    pub scheduled_for: Option<Timestamp>,
    /// When it was created.
    pub created_at: Timestamp,
    /// When the script started.
    pub started_at: Option<Timestamp>,
    /// When it ended.
    pub finished_at: Option<Timestamp>,
    /// Persona it browsed as.
    pub persona_id: Option<String>,
    /// Error message (secrets masked).
    pub error: Option<String>,
    /// Values sent with `emit(key, value)`.
    pub outputs: serde_json::Map<String, serde_json::Value>,
    /// Value the script returned (its last expression).
    pub result: Option<serde_json::Value>,
    /// Pinned runs are never pruned.
    pub pinned: bool,
}

impl Run {
    /// Run time, when it has started.
    pub fn duration(&self) -> Option<SignedDuration> {
        let start = self.started_at?;
        let end = self.finished_at.unwrap_or_else(Timestamp::now);
        Some(end - start)
    }
}

/// Kind of a run event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// `log()` / `warn()` from the script.
    Log,
    /// A browser action (`navigate`, `click`, `fill`, …).
    Step,
    /// An `http_request` call.
    Http,
    /// Lifecycle lines written by the runner (start, end, retries).
    System,
}

impl EventKind {
    /// Lowercase name.
    pub fn as_str(&self) -> &'static str {
        match self {
            EventKind::Log => "log",
            EventKind::Step => "step",
            EventKind::Http => "http",
            EventKind::System => "system",
        }
    }

    /// Parses [`EventKind::as_str`].
    pub fn parse(text: &str) -> Self {
        match text {
            "log" => EventKind::Log,
            "step" => EventKind::Step,
            "http" => EventKind::Http,
            _ => EventKind::System,
        }
    }
}

/// Severity of a run event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Normal.
    Info,
    /// Something to look at.
    Warn,
    /// Failed.
    Error,
}

impl Level {
    /// Lowercase name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    /// Parses [`Level::as_str`].
    pub fn parse(text: &str) -> Self {
        match text {
            "warn" => Level::Warn,
            "error" => Level::Error,
            _ => Level::Info,
        }
    }
}

/// One line of a run's timeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunEvent {
    /// Position in the run (1, 2, 3…).
    pub seq: u32,
    /// When it happened.
    pub at: Timestamp,
    /// What it is.
    pub kind: EventKind,
    /// Severity.
    pub level: Level,
    /// Text (secrets masked).
    pub message: String,
    /// How long the action took.
    pub duration_ms: Option<u64>,
    /// Extra data (HTTP status, response excerpt…), secrets masked.
    pub data: Option<serde_json::Value>,
}

/// A file saved by a run (screenshot, HTML, HAR).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    /// Unique id.
    pub id: String,
    /// The run.
    pub run_id: String,
    /// `screenshot`, `html` or `har`.
    pub kind: String,
    /// Name given by the script (`page.screenshot("prices")`).
    pub name: String,
    /// Absolute path on disk.
    pub path: String,
    /// Size in bytes.
    pub bytes: u64,
    /// When it was saved.
    pub created_at: Timestamp,
}

/// Filter for [`crate::store::AutomationStore::list_runs`].
#[derive(Debug, Clone, Default)]
pub struct RunFilter {
    /// Only this automation.
    pub automation_id: Option<String>,
    /// Only this status.
    pub status: Option<RunStatus>,
    /// Only runs created at or after this instant.
    pub since: Option<Timestamp>,
    /// Only runs created before this instant.
    pub until: Option<Timestamp>,
    /// At most this many (newest first); 0 = 50, `usize::MAX` = all.
    pub limit: usize,
}

/// Retention settings applied by `prune`.
#[derive(Debug, Clone, Copy)]
pub struct Retention {
    /// Keep at most this many runs per automation.
    pub keep_runs: u32,
    /// Drop successful runs older than this many days.
    pub keep_days: u32,
    /// Drop failed runs older than this many days.
    pub keep_failed_days: u32,
}

impl Default for Retention {
    fn default() -> Self {
        Self {
            keep_runs: 200,
            keep_days: 30,
            keep_failed_days: 90,
        }
    }
}

/// What `prune_runs` deleted.
#[derive(Debug, Clone, Default)]
pub struct Pruned {
    /// Ids of the deleted runs.
    pub run_ids: Vec<String>,
    /// Files recorded by those runs (the caller deletes them).
    pub artifacts: Vec<Artifact>,
}

impl Retention {
    /// Retention of one automation (its `config()` overrides).
    pub fn for_config(config: &AutomationConfig) -> Self {
        let d = Self::default();
        Self {
            keep_runs: config.keep_runs.unwrap_or(d.keep_runs),
            keep_days: config.keep_days.unwrap_or(d.keep_days),
            keep_failed_days: config.keep_failed_days.unwrap_or(d.keep_failed_days),
        }
    }
}

/// New run id: `<automation>-<yyyymmddHHMMSS>-<4 hex>`.
pub fn new_run_id(automation_id: &str, now: Timestamp) -> String {
    use rand::Rng;
    let suffix: u16 = rand::thread_rng().gen();
    format!(
        "{automation_id}-{}-{suffix:04x}",
        now.strftime("%Y%m%d%H%M%S")
    )
}
