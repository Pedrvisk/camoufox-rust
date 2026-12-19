//! Persistence for automations and their run history.
//!
//! SQLite is the default backend ([`SqliteAutomationStore`]); MySQL is
//! available behind the `mysql` feature. Open one with [`open`] and a spec:
//! `sqlite` (default file), `sqlite:<path>`, `memory` or
//! `mysql://user:pass@host/db`.

use std::path::PathBuf;

use async_trait::async_trait;
use camoufox_core::error::{CamoufoxError, Result};
use jiff::Timestamp;

use crate::model::{
    Artifact, AutomationRecord, Pruned, Retention, Run, RunEvent, RunFilter, RunStatus,
};

#[cfg(feature = "mysql")]
mod mysql;
#[cfg(feature = "mysql")]
pub use mysql::MysqlAutomationStore;
#[cfg(feature = "sqlite")]
mod sqlite;
#[cfg(feature = "sqlite")]
pub use sqlite::SqliteAutomationStore;

/// Env var overriding the data directory (database, artifacts, key).
pub const DATA_DIR_ENV: &str = "CAMOUFOX_AUTOMATION_DIR";
/// Env var with the default store spec.
pub const STORE_ENV: &str = "CAMOUFOX_AUTOMATION_STORE";

/// Data directory: `$CAMOUFOX_AUTOMATION_DIR`, else
/// `~/.cache/camoufox/automation`.
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var(DATA_DIR_ENV) {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("camoufox")
        .join("automation")
}

/// Where run artifacts (screenshots, HTML, HAR) are written.
pub fn artifacts_dir() -> PathBuf {
    data_dir().join("artifacts")
}

/// Default store spec: `$CAMOUFOX_AUTOMATION_STORE`, else `sqlite`.
pub fn default_spec() -> String {
    std::env::var(STORE_ENV)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "sqlite".into())
}

/// Storage of automations, runs, events, artifacts, script state and
/// encrypted secrets.
#[async_trait]
pub trait AutomationStore: Send + Sync {
    /// Backend name (diagnostics).
    fn name(&self) -> &'static str;

    /// Inserts or replaces an automation.
    async fn save_automation(&self, record: &AutomationRecord) -> Result<()>;
    /// Loads one automation.
    async fn get_automation(&self, id: &str) -> Result<Option<AutomationRecord>>;
    /// Every automation, by id.
    async fn list_automations(&self) -> Result<Vec<AutomationRecord>>;
    /// Deletes an automation with its runs, events, artifacts records and
    /// state; returns whether it existed.
    async fn delete_automation(&self, id: &str) -> Result<bool>;

    /// Inserts or replaces a run.
    async fn save_run(&self, run: &Run) -> Result<()>;
    /// Loads one run.
    async fn get_run(&self, id: &str) -> Result<Option<Run>>;
    /// Runs matching the filter, newest first.
    async fn list_runs(&self, filter: &RunFilter) -> Result<Vec<Run>>;
    /// Marks runs left `queued`/`running` by a dead process as
    /// `interrupted`; returns how many.
    async fn interrupt_unfinished(&self, now: Timestamp) -> Result<usize>;

    /// Appends an event to a run's timeline.
    async fn add_event(&self, run_id: &str, event: &RunEvent) -> Result<()>;
    /// Events of a run with `seq > after`, in order.
    async fn list_events(&self, run_id: &str, after: u32) -> Result<Vec<RunEvent>>;

    /// Records a saved file.
    async fn add_artifact(&self, artifact: &Artifact) -> Result<()>;
    /// Files saved by a run.
    async fn list_artifacts(&self, run_id: &str) -> Result<Vec<Artifact>>;

    /// Reads a value saved with `state_set` (persists across runs).
    async fn get_state(&self, automation_id: &str, key: &str) -> Result<Option<serde_json::Value>>;
    /// Saves a value for later runs (`None` removes it).
    async fn set_state(
        &self,
        automation_id: &str,
        key: &str,
        value: Option<&serde_json::Value>,
    ) -> Result<()>;

    /// Stores an encrypted secret (`ciphertext` is base64).
    async fn put_secret(&self, name: &str, ciphertext: &str) -> Result<()>;
    /// Loads an encrypted secret.
    async fn get_secret(&self, name: &str) -> Result<Option<String>>;
    /// Secret names with when they were last set.
    async fn list_secrets(&self) -> Result<Vec<(String, Timestamp)>>;
    /// Deletes a secret; returns whether it existed.
    async fn delete_secret(&self, name: &str) -> Result<bool>;

    /// Ids of the runs of `automation_id` beyond `retention`, newest
    /// first (pinned and unfinished runs are never listed). Deletes
    /// nothing: `auto prune --dry-run` shows these.
    async fn prunable_runs(
        &self,
        automation_id: &str,
        retention: Retention,
        now: Timestamp,
    ) -> Result<Vec<String>>;

    /// Deletes these runs with their events and artifact records, in one
    /// transaction. Pinned, unfinished and unknown runs are skipped.
    /// Returns the deleted ids and their artifacts so the caller can
    /// remove the files.
    async fn delete_runs(&self, run_ids: &[String]) -> Result<Pruned>;

    /// Deletes runs of `automation_id` beyond `retention` (pinned and
    /// unfinished runs stay). Returns the deleted run ids and their
    /// artifacts so the caller can remove the files.
    async fn prune_runs(
        &self,
        automation_id: &str,
        retention: Retention,
        now: Timestamp,
    ) -> Result<Pruned> {
        let ids = self.prunable_runs(automation_id, retention, now).await?;
        if ids.is_empty() {
            return Ok(Pruned::default());
        }
        self.delete_runs(&ids).await
    }
}

/// Opens a store from a spec (see the module docs).
pub async fn open(spec: &str) -> Result<Box<dyn AutomationStore>> {
    let spec = spec.trim();
    if spec == "memory" {
        #[cfg(feature = "sqlite")]
        return Ok(Box::new(SqliteAutomationStore::open_in_memory()?));
    }
    if let Some(rest) = spec.strip_prefix("sqlite") {
        #[cfg(feature = "sqlite")]
        {
            let path = match rest.strip_prefix(':') {
                Some(p) if !p.is_empty() => PathBuf::from(p),
                _ => data_dir().join("automation.sqlite"),
            };
            return Ok(Box::new(SqliteAutomationStore::open(&path)?));
        }
        #[cfg(not(feature = "sqlite"))]
        {
            let _ = rest;
            return Err(CamoufoxError::Storage(
                "the sqlite automation store needs the `sqlite` feature".into(),
            ));
        }
    }
    if spec.starts_with("mysql:") || spec.starts_with("mariadb:") {
        #[cfg(feature = "mysql")]
        {
            let url = spec.replacen("mariadb:", "mysql:", 1);
            return Ok(Box::new(MysqlAutomationStore::connect(&url).await?));
        }
        #[cfg(not(feature = "mysql"))]
        return Err(CamoufoxError::Storage(
            "the mysql automation store needs the `mysql` feature \
             (cargo install camoufox-cli --features automation-mysql)"
                .into(),
        ));
    }
    Err(CamoufoxError::Storage(format!(
        "unknown automation store '{spec}': expected sqlite[:<path>], memory or mysql://…"
    )))
}

pub(crate) fn status_str(status: RunStatus) -> &'static str {
    status.as_str()
}
