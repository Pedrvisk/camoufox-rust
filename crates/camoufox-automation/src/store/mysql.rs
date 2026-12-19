//! MySQL / MariaDB automation store (feature `mysql`).
//!
//! Same tables as the SQLite store; records are kept as JSON text next to
//! the columns used for filtering. Times are RFC 3339 UTC strings with
//! milliseconds, which sort correctly as text.

use async_trait::async_trait;
use camoufox_core::error::{CamoufoxError, Result};
use jiff::{SignedDuration, Timestamp};
use sqlx::mysql::{MySqlPool, MySqlPoolOptions};
use sqlx::Row;

use super::AutomationStore;
use crate::model::{
    Artifact, AutomationRecord, EventKind, Level, Pruned, Retention, Run, RunEvent, RunFilter,
    RunStatus,
};

const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS automations (
        id VARCHAR(191) PRIMARY KEY,
        data LONGTEXT NOT NULL
    ) CHARACTER SET utf8mb4",
    "CREATE TABLE IF NOT EXISTS automation_versions (
        automation_id VARCHAR(191) NOT NULL,
        version INT UNSIGNED NOT NULL,
        script LONGTEXT NOT NULL,
        saved_at VARCHAR(40) NOT NULL,
        PRIMARY KEY (automation_id, version)
    ) CHARACTER SET utf8mb4",
    "CREATE TABLE IF NOT EXISTS runs (
        id VARCHAR(191) PRIMARY KEY,
        automation_id VARCHAR(191) NOT NULL,
        status VARCHAR(20) NOT NULL,
        created_at VARCHAR(40) NOT NULL,
        pinned BOOLEAN NOT NULL DEFAULT FALSE,
        data LONGTEXT NOT NULL,
        INDEX runs_by_automation (automation_id, created_at),
        INDEX runs_by_status (status)
    ) CHARACTER SET utf8mb4",
    "CREATE TABLE IF NOT EXISTS run_events (
        run_id VARCHAR(191) NOT NULL,
        seq INT UNSIGNED NOT NULL,
        at VARCHAR(40) NOT NULL,
        kind VARCHAR(20) NOT NULL,
        level VARCHAR(20) NOT NULL,
        message LONGTEXT NOT NULL,
        duration_ms BIGINT NULL,
        data LONGTEXT NULL,
        PRIMARY KEY (run_id, seq)
    ) CHARACTER SET utf8mb4",
    "CREATE TABLE IF NOT EXISTS artifacts (
        id VARCHAR(191) PRIMARY KEY,
        run_id VARCHAR(191) NOT NULL,
        kind VARCHAR(40) NOT NULL,
        name VARCHAR(255) NOT NULL,
        path TEXT NOT NULL,
        bytes BIGINT NOT NULL,
        created_at VARCHAR(40) NOT NULL,
        INDEX artifacts_by_run (run_id)
    ) CHARACTER SET utf8mb4",
    "CREATE TABLE IF NOT EXISTS script_state (
        automation_id VARCHAR(191) NOT NULL,
        state_key VARCHAR(191) NOT NULL,
        value LONGTEXT NOT NULL,
        PRIMARY KEY (automation_id, state_key)
    ) CHARACTER SET utf8mb4",
    "CREATE TABLE IF NOT EXISTS secrets (
        name VARCHAR(191) PRIMARY KEY,
        value LONGTEXT NOT NULL,
        updated_at VARCHAR(40) NOT NULL
    ) CHARACTER SET utf8mb4",
];

/// MySQL / MariaDB automation store.
pub struct MysqlAutomationStore {
    pool: MySqlPool,
}

impl MysqlAutomationStore {
    /// Connects to `mysql://user:pass@host[:port]/database` and creates
    /// the tables when missing.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = MySqlPoolOptions::new()
            .max_connections(8)
            .connect(url)
            .await
            .map_err(|e| err("connect", e))?;
        for stmt in SCHEMA {
            sqlx::query(stmt)
                .execute(&pool)
                .await
                .map_err(|e| err("create schema", e))?;
        }
        Ok(Self { pool })
    }
}

fn err(context: &str, e: impl std::fmt::Display) -> CamoufoxError {
    CamoufoxError::Storage(format!("automation store (mysql): {context}: {e}"))
}

/// Stored as RFC 3339 UTC with milliseconds (`2026-12-19T09:00:00.000Z`):
/// fixed width, so the text sorts and compares like the instant.
fn ts(t: Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn parse_ts(s: &str) -> Timestamp {
    s.parse().unwrap_or_default()
}

fn from_json<T: serde::de::DeserializeOwned>(s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|e| err("decode", e))
}

fn row_artifact(r: &sqlx::mysql::MySqlRow) -> Result<Artifact> {
    Ok(Artifact {
        id: r.try_get("id").map_err(|e| err("artifact", e))?,
        run_id: r.try_get("run_id").map_err(|e| err("artifact", e))?,
        kind: r.try_get("kind").map_err(|e| err("artifact", e))?,
        name: r.try_get("name").map_err(|e| err("artifact", e))?,
        path: r.try_get("path").map_err(|e| err("artifact", e))?,
        bytes: r
            .try_get::<i64, _>("bytes")
            .map_err(|e| err("artifact", e))? as u64,
        created_at: parse_ts(
            &r.try_get::<String, _>("created_at")
                .map_err(|e| err("artifact", e))?,
        ),
    })
}

#[async_trait]
impl AutomationStore for MysqlAutomationStore {
    fn name(&self) -> &'static str {
        "mysql"
    }

    async fn save_automation(&self, record: &AutomationRecord) -> Result<()> {
        let data = serde_json::to_string(record)?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| err("save automation", e))?;
        sqlx::query(
            "INSERT INTO automations (id, data) VALUES (?, ?) \
             ON DUPLICATE KEY UPDATE data = VALUES(data)",
        )
        .bind(&record.id)
        .bind(&data)
        .execute(&mut *tx)
        .await
        .map_err(|e| err("save automation", e))?;
        sqlx::query(
            "INSERT IGNORE INTO automation_versions (automation_id, version, script, saved_at) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(&record.id)
        .bind(record.version)
        .bind(&record.script)
        .bind(ts(record.updated_at))
        .execute(&mut *tx)
        .await
        .map_err(|e| err("save automation", e))?;
        tx.commit().await.map_err(|e| err("save automation", e))
    }

    async fn get_automation(&self, id: &str) -> Result<Option<AutomationRecord>> {
        let data: Option<String> = sqlx::query_scalar("SELECT data FROM automations WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| err("get automation", e))?;
        data.map(|d| from_json(&d)).transpose()
    }

    async fn list_automations(&self) -> Result<Vec<AutomationRecord>> {
        let rows: Vec<String> = sqlx::query_scalar("SELECT data FROM automations ORDER BY id")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| err("list automations", e))?;
        rows.iter().map(|d| from_json(d)).collect()
    }

    async fn delete_automation(&self, id: &str) -> Result<bool> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| err("delete automation", e))?;
        for stmt in [
            "DELETE FROM run_events WHERE run_id IN (SELECT id FROM runs WHERE automation_id = ?)",
            "DELETE FROM artifacts WHERE run_id IN (SELECT id FROM runs WHERE automation_id = ?)",
            "DELETE FROM runs WHERE automation_id = ?",
            "DELETE FROM script_state WHERE automation_id = ?",
            "DELETE FROM automation_versions WHERE automation_id = ?",
        ] {
            sqlx::query(stmt)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(|e| err("delete automation", e))?;
        }
        let n = sqlx::query("DELETE FROM automations WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| err("delete automation", e))?
            .rows_affected();
        tx.commit().await.map_err(|e| err("delete automation", e))?;
        Ok(n > 0)
    }

    async fn save_run(&self, run: &Run) -> Result<()> {
        let data = serde_json::to_string(run)?;
        sqlx::query(
            "INSERT INTO runs (id, automation_id, status, created_at, pinned, data) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON DUPLICATE KEY UPDATE status = VALUES(status), pinned = VALUES(pinned), \
             data = VALUES(data)",
        )
        .bind(&run.id)
        .bind(&run.automation_id)
        .bind(run.status.as_str())
        .bind(ts(run.created_at))
        .bind(run.pinned)
        .bind(&data)
        .execute(&self.pool)
        .await
        .map_err(|e| err("save run", e))?;
        Ok(())
    }

    async fn get_run(&self, id: &str) -> Result<Option<Run>> {
        let data: Option<String> = sqlx::query_scalar("SELECT data FROM runs WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| err("get run", e))?;
        data.map(|d| from_json(&d)).transpose()
    }

    async fn list_runs(&self, filter: &RunFilter) -> Result<Vec<Run>> {
        let limit = if filter.limit == 0 { 50 } else { filter.limit }.min(i64::MAX as usize) as i64;
        let since = filter.since.map(ts);
        let until = filter.until.map(ts);
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM runs \
             WHERE (? IS NULL OR automation_id = ?) AND (? IS NULL OR status = ?) \
               AND (? IS NULL OR created_at >= ?) AND (? IS NULL OR created_at < ?) \
             ORDER BY created_at DESC, id DESC LIMIT ?",
        )
        .bind(&filter.automation_id)
        .bind(&filter.automation_id)
        .bind(filter.status.map(|s| s.as_str()))
        .bind(filter.status.map(|s| s.as_str()))
        .bind(&since)
        .bind(&since)
        .bind(&until)
        .bind(&until)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| err("list runs", e))?;
        rows.iter().map(|d| from_json(d)).collect()
    }

    async fn interrupt_unfinished(&self, now: Timestamp) -> Result<usize> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT data FROM runs WHERE status IN ('queued', 'running')")
                .fetch_all(&self.pool)
                .await
                .map_err(|e| err("interrupt runs", e))?;
        for data in &rows {
            let mut run: Run = from_json(data)?;
            run.status = RunStatus::Interrupted;
            run.finished_at = Some(now);
            run.error
                .get_or_insert_with(|| "the process stopped while the run was going".into());
            sqlx::query("UPDATE runs SET status = 'interrupted', data = ? WHERE id = ?")
                .bind(serde_json::to_string(&run)?)
                .bind(&run.id)
                .execute(&self.pool)
                .await
                .map_err(|e| err("interrupt runs", e))?;
        }
        Ok(rows.len())
    }

    async fn add_event(&self, run_id: &str, e: &RunEvent) -> Result<()> {
        let data = e.data.as_ref().map(serde_json::to_string).transpose()?;
        sqlx::query(
            "REPLACE INTO run_events (run_id, seq, at, kind, level, message, duration_ms, data) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(run_id)
        .bind(e.seq)
        .bind(ts(e.at))
        .bind(e.kind.as_str())
        .bind(e.level.as_str())
        .bind(&e.message)
        .bind(e.duration_ms.map(|d| d as i64))
        .bind(data)
        .execute(&self.pool)
        .await
        .map_err(|e| err("add event", e))?;
        Ok(())
    }

    async fn list_events(&self, run_id: &str, after: u32) -> Result<Vec<RunEvent>> {
        let rows = sqlx::query(
            "SELECT seq, at, kind, level, message, duration_ms, data FROM run_events \
             WHERE run_id = ? AND seq > ? ORDER BY seq",
        )
        .bind(run_id)
        .bind(after)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| err("list events", e))?;
        rows.iter()
            .map(|r| {
                let get_s = |c: &str| r.try_get::<String, _>(c).map_err(|e| err("event", e));
                let data: Option<String> = r.try_get("data").map_err(|e| err("event", e))?;
                Ok(RunEvent {
                    seq: r.try_get("seq").map_err(|e| err("event", e))?,
                    at: parse_ts(&get_s("at")?),
                    kind: EventKind::parse(&get_s("kind")?),
                    level: Level::parse(&get_s("level")?),
                    message: get_s("message")?,
                    duration_ms: r
                        .try_get::<Option<i64>, _>("duration_ms")
                        .map_err(|e| err("event", e))?
                        .map(|d| d as u64),
                    data: data.and_then(|d| serde_json::from_str(&d).ok()),
                })
            })
            .collect()
    }

    async fn add_artifact(&self, a: &Artifact) -> Result<()> {
        sqlx::query(
            "REPLACE INTO artifacts (id, run_id, kind, name, path, bytes, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&a.id)
        .bind(&a.run_id)
        .bind(&a.kind)
        .bind(&a.name)
        .bind(&a.path)
        .bind(a.bytes as i64)
        .bind(ts(a.created_at))
        .execute(&self.pool)
        .await
        .map_err(|e| err("add artifact", e))?;
        Ok(())
    }

    async fn list_artifacts(&self, run_id: &str) -> Result<Vec<Artifact>> {
        let rows = sqlx::query(
            "SELECT id, run_id, kind, name, path, bytes, created_at FROM artifacts \
             WHERE run_id = ? ORDER BY created_at, id",
        )
        .bind(run_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| err("list artifacts", e))?;
        rows.iter().map(row_artifact).collect()
    }

    async fn get_state(&self, automation_id: &str, key: &str) -> Result<Option<serde_json::Value>> {
        let v: Option<String> = sqlx::query_scalar(
            "SELECT value FROM script_state WHERE automation_id = ? AND state_key = ?",
        )
        .bind(automation_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| err("get state", e))?;
        v.map(|v| from_json(&v)).transpose()
    }

    async fn set_state(
        &self,
        automation_id: &str,
        key: &str,
        value: Option<&serde_json::Value>,
    ) -> Result<()> {
        match value {
            Some(v) => sqlx::query(
                "INSERT INTO script_state (automation_id, state_key, value) VALUES (?, ?, ?) \
                 ON DUPLICATE KEY UPDATE value = VALUES(value)",
            )
            .bind(automation_id)
            .bind(key)
            .bind(serde_json::to_string(v)?),
            None => {
                sqlx::query("DELETE FROM script_state WHERE automation_id = ? AND state_key = ?")
                    .bind(automation_id)
                    .bind(key)
            }
        }
        .execute(&self.pool)
        .await
        .map_err(|e| err("set state", e))?;
        Ok(())
    }

    async fn put_secret(&self, name: &str, ciphertext: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO secrets (name, value, updated_at) VALUES (?, ?, ?) \
             ON DUPLICATE KEY UPDATE value = VALUES(value), updated_at = VALUES(updated_at)",
        )
        .bind(name)
        .bind(ciphertext)
        .bind(ts(Timestamp::now()))
        .execute(&self.pool)
        .await
        .map_err(|e| err("put secret", e))?;
        Ok(())
    }

    async fn get_secret(&self, name: &str) -> Result<Option<String>> {
        sqlx::query_scalar("SELECT value FROM secrets WHERE name = ?")
            .bind(name)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| err("get secret", e))
    }

    async fn list_secrets(&self) -> Result<Vec<(String, Timestamp)>> {
        let rows = sqlx::query("SELECT name, updated_at FROM secrets ORDER BY name")
            .fetch_all(&self.pool)
            .await
            .map_err(|e| err("list secrets", e))?;
        rows.iter()
            .map(|r| {
                let name: String = r.try_get("name").map_err(|e| err("secret", e))?;
                let at: String = r.try_get("updated_at").map_err(|e| err("secret", e))?;
                Ok((name, parse_ts(&at)))
            })
            .collect()
    }

    async fn delete_secret(&self, name: &str) -> Result<bool> {
        let n = sqlx::query("DELETE FROM secrets WHERE name = ?")
            .bind(name)
            .execute(&self.pool)
            .await
            .map_err(|e| err("delete secret", e))?
            .rows_affected();
        Ok(n > 0)
    }

    async fn prunable_runs(
        &self,
        automation_id: &str,
        retention: Retention,
        now: Timestamp,
    ) -> Result<Vec<String>> {
        // MySQL has no LIMIT inside IN (subquery): pick the runs here.
        let ok_cutoff = ts(now - SignedDuration::from_hours(24 * (retention.keep_days as i64)));
        let failed_cutoff =
            ts(now - SignedDuration::from_hours(24 * (retention.keep_failed_days as i64)));
        let rows = sqlx::query(
            "SELECT id, status, created_at, pinned FROM runs WHERE automation_id = ? \
             ORDER BY created_at DESC, id DESC",
        )
        .bind(automation_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| err("prune runs", e))?;
        let mut doomed = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let id: String = r.try_get("id").map_err(|e| err("prune runs", e))?;
            let status: String = r.try_get("status").map_err(|e| err("prune runs", e))?;
            let created: String = r.try_get("created_at").map_err(|e| err("prune runs", e))?;
            let pinned: bool = r.try_get("pinned").map_err(|e| err("prune runs", e))?;
            if pinned || status == "queued" || status == "running" {
                continue;
            }
            let too_old = if status == "succeeded" {
                created < ok_cutoff
            } else {
                created < failed_cutoff
            };
            if too_old || i >= retention.keep_runs as usize {
                doomed.push(id);
            }
        }
        Ok(doomed)
    }

    async fn delete_runs(&self, run_ids: &[String]) -> Result<Pruned> {
        let mut deleted = Vec::new();
        let mut artifacts = Vec::new();
        let mut tx = self.pool.begin().await.map_err(|e| err("delete runs", e))?;
        for id in run_ids {
            // Pinned and unfinished runs are never deleted.
            let row = sqlx::query("SELECT status, pinned FROM runs WHERE id = ? FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| err("delete runs", e))?;
            let Some(row) = row else { continue };
            let status: String = row.try_get("status").map_err(|e| err("delete runs", e))?;
            let pinned: bool = row.try_get("pinned").map_err(|e| err("delete runs", e))?;
            if pinned || status == "queued" || status == "running" {
                continue;
            }
            let rows = sqlx::query(
                "SELECT id, run_id, kind, name, path, bytes, created_at FROM artifacts WHERE run_id = ?",
            )
            .bind(id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| err("delete runs", e))?;
            for r in &rows {
                artifacts.push(row_artifact(r)?);
            }
            for stmt in [
                "DELETE FROM artifacts WHERE run_id = ?",
                "DELETE FROM run_events WHERE run_id = ?",
                "DELETE FROM runs WHERE id = ?",
            ] {
                sqlx::query(stmt)
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| err("delete runs", e))?;
            }
            deleted.push(id.clone());
        }
        tx.commit().await.map_err(|e| err("delete runs", e))?;
        Ok(Pruned {
            run_ids: deleted,
            artifacts,
        })
    }
}
