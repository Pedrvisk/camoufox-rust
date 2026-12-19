//! SQLite backend (bundled SQLite, no server).

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use camoufox_core::error::{CamoufoxError, Result};
use jiff::{SignedDuration, Timestamp};
use rusqlite::{params, Connection, OptionalExtension};

use super::{status_str, AutomationStore};
use crate::model::{
    Artifact, AutomationRecord, EventKind, Level, Pruned, Retention, Run, RunEvent, RunFilter,
    RunStatus,
};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS automations (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS automation_versions (
    automation_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    script TEXT NOT NULL,
    saved_at TEXT NOT NULL,
    PRIMARY KEY (automation_id, version)
);
CREATE TABLE IF NOT EXISTS runs (
    id TEXT PRIMARY KEY,
    automation_id TEXT NOT NULL,
    status TEXT NOT NULL,
    created_at TEXT NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS runs_by_automation ON runs (automation_id, created_at);
CREATE TABLE IF NOT EXISTS run_events (
    run_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    at TEXT NOT NULL,
    kind TEXT NOT NULL,
    level TEXT NOT NULL,
    message TEXT NOT NULL,
    duration_ms INTEGER,
    data TEXT,
    PRIMARY KEY (run_id, seq)
);
CREATE TABLE IF NOT EXISTS artifacts (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS artifacts_by_run ON artifacts (run_id);
CREATE TABLE IF NOT EXISTS script_state (
    automation_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (automation_id, key)
);
CREATE TABLE IF NOT EXISTS secrets (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

/// SQLite automation store.
pub struct SqliteAutomationStore {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteAutomationStore {
    /// Opens (creating when needed) the database at `path`. The file is
    /// made readable by its owner only, since it holds the scripts and
    /// the encrypted secrets.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn =
            Connection::open(path).map_err(|e| err(&format!("open {}", path.display()), e))?;
        // The busy timeout first: switching to WAL needs a lock, and another
        // process (`auto serve` next to `auto history`) may be writing.
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| err("busy timeout", e))?;
        set_wal(&conn).map_err(|e| err("set WAL", e))?;
        restrict_permissions(path);
        Self::init(conn)
    }

    /// A throwaway in-memory database (tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| err("open memory", e))?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(SCHEMA)
            .map_err(|e| err("create schema", e))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    async fn with_conn<T, F>(&self, context: &'static str, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|e| CamoufoxError::Storage(format!("sqlite lock: {e}")))?;
            f(&mut conn).map_err(|e| err(context, e))
        })
        .await
        .map_err(|e| CamoufoxError::Storage(format!("sqlite task: {e}")))?
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {}

fn err(context: &str, e: impl std::fmt::Display) -> CamoufoxError {
    CamoufoxError::Storage(format!("automation store: {context}: {e}"))
}

fn json_err(e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(e))
}

/// Stored as RFC 3339 UTC with milliseconds (`2026-12-19T09:00:00.000Z`):
/// fixed width, so the text sorts and compares like the instant.
fn ts(t: Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn parse_ts(s: &str) -> Timestamp {
    s.parse().unwrap_or_default()
}

fn from_json<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

#[async_trait]
impl AutomationStore for SqliteAutomationStore {
    fn name(&self) -> &'static str {
        "sqlite"
    }

    async fn save_automation(&self, record: &AutomationRecord) -> Result<()> {
        let data = serde_json::to_string(record)?;
        let id = record.id.clone();
        let version = record.version;
        let script = record.script.clone();
        let saved = ts(record.updated_at);
        self.with_conn("save automation", move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO automations (id, data) VALUES (?1, ?2) \
                 ON CONFLICT(id) DO UPDATE SET data = ?2",
                params![id, data],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO automation_versions (automation_id, version, script, saved_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![id, version, script, saved],
            )?;
            tx.commit()
        })
        .await
    }

    async fn get_automation(&self, id: &str) -> Result<Option<AutomationRecord>> {
        let id = id.to_string();
        self.with_conn("get automation", move |conn| {
            let data: Option<String> = conn
                .query_row("SELECT data FROM automations WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?;
            data.map(|d| from_json(&d)).transpose()
        })
        .await
    }

    async fn list_automations(&self) -> Result<Vec<AutomationRecord>> {
        self.with_conn("list automations", |conn| {
            let mut stmt = conn.prepare("SELECT data FROM automations ORDER BY id")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.map(|d| from_json(&d?)).collect()
        })
        .await
    }

    async fn delete_automation(&self, id: &str) -> Result<bool> {
        let id = id.to_string();
        self.with_conn("delete automation", move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM run_events WHERE run_id IN (SELECT id FROM runs WHERE automation_id = ?1)",
                [&id],
            )?;
            tx.execute(
                "DELETE FROM artifacts WHERE run_id IN (SELECT id FROM runs WHERE automation_id = ?1)",
                [&id],
            )?;
            tx.execute("DELETE FROM runs WHERE automation_id = ?1", [&id])?;
            tx.execute("DELETE FROM script_state WHERE automation_id = ?1", [&id])?;
            tx.execute("DELETE FROM automation_versions WHERE automation_id = ?1", [&id])?;
            let n = tx.execute("DELETE FROM automations WHERE id = ?1", [&id])?;
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }

    async fn save_run(&self, run: &Run) -> Result<()> {
        let data = serde_json::to_string(run)?;
        let (id, automation_id, status, created, pinned) = (
            run.id.clone(),
            run.automation_id.clone(),
            status_str(run.status),
            ts(run.created_at),
            run.pinned,
        );
        self.with_conn("save run", move |conn| {
            conn.execute(
                "INSERT INTO runs (id, automation_id, status, created_at, pinned, data) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(id) DO UPDATE SET status = ?3, pinned = ?5, data = ?6",
                params![id, automation_id, status, created, pinned, data],
            )
            .map(|_| ())
        })
        .await
    }

    async fn get_run(&self, id: &str) -> Result<Option<Run>> {
        let id = id.to_string();
        self.with_conn("get run", move |conn| {
            let data: Option<String> = conn
                .query_row("SELECT data FROM runs WHERE id = ?1", [id], |r| r.get(0))
                .optional()?;
            data.map(|d| from_json(&d)).transpose()
        })
        .await
    }

    async fn list_runs(&self, filter: &RunFilter) -> Result<Vec<Run>> {
        let automation = filter.automation_id.clone();
        let status = filter.status.map(status_str);
        let since = filter.since.map(ts);
        let until = filter.until.map(ts);
        let limit = if filter.limit == 0 { 50 } else { filter.limit }.min(i64::MAX as usize) as i64;
        self.with_conn("list runs", move |conn| {
            let mut stmt = conn.prepare(
                "SELECT data FROM runs \
                 WHERE (?1 IS NULL OR automation_id = ?1) AND (?2 IS NULL OR status = ?2) \
                   AND (?3 IS NULL OR created_at >= ?3) AND (?4 IS NULL OR created_at < ?4) \
                 ORDER BY created_at DESC, id DESC LIMIT ?5",
            )?;
            let rows = stmt.query_map(params![automation, status, since, until, limit], |r| {
                r.get::<_, String>(0)
            })?;
            rows.map(|d| from_json(&d?)).collect()
        })
        .await
    }

    async fn interrupt_unfinished(&self, now: Timestamp) -> Result<usize> {
        self.with_conn("interrupt runs", move |conn| {
            let tx = conn.transaction()?;
            let runs: Vec<String> = {
                let mut stmt =
                    tx.prepare("SELECT data FROM runs WHERE status IN ('queued', 'running')")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for data in &runs {
                let mut run: Run = from_json(data)?;
                run.status = RunStatus::Interrupted;
                run.finished_at = Some(now);
                run.error
                    .get_or_insert_with(|| "the process stopped while the run was going".into());
                let data = serde_json::to_string(&run).map_err(json_err)?;
                tx.execute(
                    "UPDATE runs SET status = 'interrupted', data = ?2 WHERE id = ?1",
                    params![run.id, data],
                )?;
            }
            tx.commit()?;
            Ok(runs.len())
        })
        .await
    }

    async fn add_event(&self, run_id: &str, event: &RunEvent) -> Result<()> {
        let run_id = run_id.to_string();
        let e = event.clone();
        let data = e.data.as_ref().map(serde_json::to_string).transpose()?;
        self.with_conn("add event", move |conn| {
            conn.execute(
                "INSERT OR REPLACE INTO run_events (run_id, seq, at, kind, level, message, duration_ms, data) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    run_id,
                    e.seq,
                    ts(e.at),
                    e.kind.as_str(),
                    e.level.as_str(),
                    e.message,
                    e.duration_ms.map(|d| d as i64),
                    data
                ],
            )
            .map(|_| ())
        })
        .await
    }

    async fn list_events(&self, run_id: &str, after: u32) -> Result<Vec<RunEvent>> {
        let run_id = run_id.to_string();
        self.with_conn("list events", move |conn| {
            let mut stmt = conn.prepare(
                "SELECT seq, at, kind, level, message, duration_ms, data FROM run_events \
                 WHERE run_id = ?1 AND seq > ?2 ORDER BY seq",
            )?;
            let rows = stmt.query_map(params![run_id, after], |r| {
                let data: Option<String> = r.get(6)?;
                Ok(RunEvent {
                    seq: r.get(0)?,
                    at: parse_ts(&r.get::<_, String>(1)?),
                    kind: EventKind::parse(&r.get::<_, String>(2)?),
                    level: Level::parse(&r.get::<_, String>(3)?),
                    message: r.get(4)?,
                    duration_ms: r.get::<_, Option<i64>>(5)?.map(|d| d as u64),
                    data: data.and_then(|d| serde_json::from_str(&d).ok()),
                })
            })?;
            rows.collect()
        })
        .await
    }

    async fn add_artifact(&self, a: &Artifact) -> Result<()> {
        let a = a.clone();
        self.with_conn("add artifact", move |conn| {
            conn.execute(
                "INSERT OR REPLACE INTO artifacts (id, run_id, kind, name, path, bytes, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![a.id, a.run_id, a.kind, a.name, a.path, a.bytes as i64, ts(a.created_at)],
            )
            .map(|_| ())
        })
        .await
    }

    async fn list_artifacts(&self, run_id: &str) -> Result<Vec<Artifact>> {
        let run_id = run_id.to_string();
        self.with_conn("list artifacts", move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, run_id, kind, name, path, bytes, created_at FROM artifacts \
                 WHERE run_id = ?1 ORDER BY created_at, id",
            )?;
            let rows = stmt.query_map([run_id], row_artifact)?;
            rows.collect()
        })
        .await
    }

    async fn get_state(&self, automation_id: &str, key: &str) -> Result<Option<serde_json::Value>> {
        let (aid, key) = (automation_id.to_string(), key.to_string());
        self.with_conn("get state", move |conn| {
            let v: Option<String> = conn
                .query_row(
                    "SELECT value FROM script_state WHERE automation_id = ?1 AND key = ?2",
                    params![aid, key],
                    |r| r.get(0),
                )
                .optional()?;
            v.map(|v| from_json(&v)).transpose()
        })
        .await
    }

    async fn set_state(
        &self,
        automation_id: &str,
        key: &str,
        value: Option<&serde_json::Value>,
    ) -> Result<()> {
        let (aid, key) = (automation_id.to_string(), key.to_string());
        let value = value.map(serde_json::to_string).transpose()?;
        self.with_conn("set state", move |conn| {
            match value {
                Some(v) => conn.execute(
                    "INSERT INTO script_state (automation_id, key, value) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(automation_id, key) DO UPDATE SET value = ?3",
                    params![aid, key, v],
                ),
                None => conn.execute(
                    "DELETE FROM script_state WHERE automation_id = ?1 AND key = ?2",
                    params![aid, key],
                ),
            }
            .map(|_| ())
        })
        .await
    }

    async fn put_secret(&self, name: &str, ciphertext: &str) -> Result<()> {
        let (name, value, now) = (
            name.to_string(),
            ciphertext.to_string(),
            ts(Timestamp::now()),
        );
        self.with_conn("put secret", move |conn| {
            conn.execute(
                "INSERT INTO secrets (name, value, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(name) DO UPDATE SET value = ?2, updated_at = ?3",
                params![name, value, now],
            )
            .map(|_| ())
        })
        .await
    }

    async fn get_secret(&self, name: &str) -> Result<Option<String>> {
        let name = name.to_string();
        self.with_conn("get secret", move |conn| {
            conn.query_row("SELECT value FROM secrets WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()
        })
        .await
    }

    async fn list_secrets(&self) -> Result<Vec<(String, Timestamp)>> {
        self.with_conn("list secrets", |conn| {
            let mut stmt = conn.prepare("SELECT name, updated_at FROM secrets ORDER BY name")?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, parse_ts(&r.get::<_, String>(1)?)))
            })?;
            rows.collect()
        })
        .await
    }

    async fn delete_secret(&self, name: &str) -> Result<bool> {
        let name = name.to_string();
        self.with_conn("delete secret", move |conn| {
            conn.execute("DELETE FROM secrets WHERE name = ?1", [name])
                .map(|n| n > 0)
        })
        .await
    }

    async fn prunable_runs(
        &self,
        automation_id: &str,
        retention: Retention,
        now: Timestamp,
    ) -> Result<Vec<String>> {
        let aid = automation_id.to_string();
        let ok_cutoff = ts(now - SignedDuration::from_hours(24 * (retention.keep_days as i64)));
        let failed_cutoff =
            ts(now - SignedDuration::from_hours(24 * (retention.keep_failed_days as i64)));
        let keep = retention.keep_runs as i64;
        self.with_conn("prune runs", move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM runs WHERE automation_id = ?1 AND pinned = 0 \
                   AND status NOT IN ('queued', 'running') AND ( \
                     (status = 'succeeded' AND created_at < ?2) \
                  OR (status <> 'succeeded' AND created_at < ?3) \
                  OR id NOT IN (SELECT id FROM runs WHERE automation_id = ?1 \
                                ORDER BY created_at DESC, id DESC LIMIT ?4)) \
                 ORDER BY created_at DESC, id DESC",
            )?;
            let rows = stmt.query_map(params![aid, ok_cutoff, failed_cutoff, keep], |r| {
                r.get::<_, String>(0)
            })?;
            rows.collect::<rusqlite::Result<_>>()
        })
        .await
    }

    async fn delete_runs(&self, run_ids: &[String]) -> Result<Pruned> {
        let ids = run_ids.to_vec();
        self.with_conn("delete runs", move |conn| {
            let tx = conn.transaction()?;
            let mut deleted = Vec::new();
            let mut artifacts = Vec::new();
            for id in &ids {
                // Pinned and unfinished runs are never deleted.
                let deletable: bool = tx
                    .query_row(
                        "SELECT pinned = 0 AND status NOT IN ('queued', 'running') \
                         FROM runs WHERE id = ?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(false);
                if !deletable {
                    continue;
                }
                {
                    let mut stmt = tx.prepare(
                        "SELECT id, run_id, kind, name, path, bytes, created_at FROM artifacts WHERE run_id = ?1",
                    )?;
                    let rows = stmt.query_map([id], row_artifact)?;
                    for a in rows {
                        artifacts.push(a?);
                    }
                }
                tx.execute("DELETE FROM artifacts WHERE run_id = ?1", [id])?;
                tx.execute("DELETE FROM run_events WHERE run_id = ?1", [id])?;
                tx.execute("DELETE FROM runs WHERE id = ?1", [id])?;
                deleted.push(id.clone());
            }
            tx.commit()?;
            Ok(Pruned {
                run_ids: deleted,
                artifacts,
            })
        })
        .await
    }
}

fn row_artifact(r: &rusqlite::Row<'_>) -> rusqlite::Result<Artifact> {
    Ok(Artifact {
        id: r.get(0)?,
        run_id: r.get(1)?,
        kind: r.get(2)?,
        name: r.get(3)?,
        path: r.get(4)?,
        bytes: r.get::<_, i64>(5)? as u64,
        created_at: parse_ts(&r.get::<_, String>(6)?),
    })
}

/// Turns on WAL unless it is on already. Changing the journal mode can
/// answer "busy" at once, without waiting for the busy timeout, when another
/// process holds the file, so that case is retried for a while.
fn set_wal(conn: &Connection) -> rusqlite::Result<()> {
    let mut tries = 0;
    loop {
        let result = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .and_then(|mode| {
                if mode.eq_ignore_ascii_case("wal") {
                    Ok(())
                } else {
                    conn.pragma_update(None, "journal_mode", "WAL")
                }
            });
        match result {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && tries < 200 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AutomationConfig;
    use crate::model::Trigger;

    #[test]
    fn opens_while_another_connection_writes() {
        // `auto history` next to a running `auto serve`: opening the store
        // waits for the writer instead of failing with "database is locked".
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automation.db");
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = std::thread::spawn({
            let (path, stop) = (path.clone(), stop.clone());
            move || {
                let store = SqliteAutomationStore::open(&path).unwrap();
                let mut n = 0;
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let conn = store.conn.lock().unwrap();
                    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                    conn.execute(
                        "INSERT OR REPLACE INTO script_state (automation_id, key, value) VALUES ('a', 'k', ?1)",
                        [n.to_string()],
                    )
                    .unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    conn.execute_batch("COMMIT").unwrap();
                    drop(conn);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    n += 1;
                }
            }
        });
        for _ in 0..50 {
            SqliteAutomationStore::open(&path).unwrap();
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        writer.join().unwrap();
    }

    #[test]
    fn timestamps_keep_the_stored_text_format() {
        // Same text the chrono-based store wrote, so old rows still compare.
        let t: Timestamp = "2026-12-19T09:05:03.12Z".parse().unwrap();
        assert_eq!(ts(t), "2026-12-19T09:05:03.120Z");
        let whole: Timestamp = "2026-12-19T09:05:03Z".parse().unwrap();
        assert_eq!(ts(whole), "2026-12-19T09:05:03.000Z");
        let sub_ms: Timestamp = "2026-12-19T09:05:03.123999Z".parse().unwrap();
        assert_eq!(ts(sub_ms), "2026-12-19T09:05:03.123Z");
        assert_eq!(parse_ts("2026-12-19T09:05:03.120Z"), t);
        assert_eq!(parse_ts("2026-12-19T09:05:03.120+00:00"), t);
    }

    fn automation(id: &str) -> AutomationRecord {
        let now = Timestamp::now();
        AutomationRecord {
            id: id.into(),
            script: "config(#{});".into(),
            config: AutomationConfig::default(),
            source_path: None,
            enabled: true,
            version: 1,
            created_at: now,
            updated_at: now,
            next_run_at: None,
            last_run_at: None,
            last_end_at: None,
            last_status: None,
        }
    }

    fn run(id: &str, aid: &str, status: RunStatus, created: Timestamp) -> Run {
        Run {
            id: id.into(),
            automation_id: aid.into(),
            version: 1,
            trigger: Trigger::Manual,
            status,
            attempt: 1,
            scheduled_for: None,
            created_at: created,
            started_at: Some(created),
            finished_at: None,
            persona_id: None,
            error: None,
            outputs: Default::default(),
            result: None,
            pinned: false,
        }
    }

    #[tokio::test]
    async fn automations_round_trip() {
        let store = SqliteAutomationStore::open_in_memory().unwrap();
        store.save_automation(&automation("b")).await.unwrap();
        store.save_automation(&automation("a")).await.unwrap();
        let all = store.list_automations().await.unwrap();
        assert_eq!(
            all.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert!(store.get_automation("a").await.unwrap().is_some());
        assert!(store.delete_automation("a").await.unwrap());
        assert!(!store.delete_automation("a").await.unwrap());
    }

    #[tokio::test]
    async fn runs_events_and_interrupts() {
        let store = SqliteAutomationStore::open_in_memory().unwrap();
        let now = Timestamp::now();
        store
            .save_run(&run(
                "r1",
                "a",
                RunStatus::Succeeded,
                now - SignedDuration::from_secs(5),
            ))
            .await
            .unwrap();
        store
            .save_run(&run("r2", "a", RunStatus::Running, now))
            .await
            .unwrap();
        let runs = store.list_runs(&RunFilter::default()).await.unwrap();
        assert_eq!(runs[0].id, "r2");
        let failed = store
            .list_runs(&RunFilter {
                status: Some(RunStatus::Succeeded),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(failed.len(), 1);

        for seq in 1..=3 {
            store
                .add_event(
                    "r2",
                    &RunEvent {
                        seq,
                        at: now,
                        kind: EventKind::Step,
                        level: Level::Info,
                        message: format!("step {seq}"),
                        duration_ms: Some(10),
                        data: Some(serde_json::json!({"n": seq})),
                    },
                )
                .await
                .unwrap();
        }
        let events = store.list_events("r2", 1).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].message, "step 2");

        assert_eq!(store.interrupt_unfinished(now).await.unwrap(), 1);
        let r2 = store.get_run("r2").await.unwrap().unwrap();
        assert_eq!(r2.status, RunStatus::Interrupted);
    }

    #[tokio::test]
    async fn state_and_secrets() {
        let store = SqliteAutomationStore::open_in_memory().unwrap();
        let v = serde_json::json!({"total": 3});
        store.set_state("a", "last", Some(&v)).await.unwrap();
        assert_eq!(store.get_state("a", "last").await.unwrap(), Some(v));
        store.set_state("a", "last", None).await.unwrap();
        assert_eq!(store.get_state("a", "last").await.unwrap(), None);

        store.put_secret("tok", "abc").await.unwrap();
        assert_eq!(
            store.get_secret("tok").await.unwrap().as_deref(),
            Some("abc")
        );
        assert_eq!(store.list_secrets().await.unwrap().len(), 1);
        assert!(store.delete_secret("tok").await.unwrap());
    }

    #[tokio::test]
    async fn prune_keeps_pinned_recent_and_limit() {
        let store = SqliteAutomationStore::open_in_memory().unwrap();
        let now = Timestamp::now();
        // 5 recent successes, 1 old success, 1 old failure (within 90 days),
        // 1 very old pinned run.
        for i in 0..5 {
            store
                .save_run(&run(
                    &format!("ok{i}"),
                    "a",
                    RunStatus::Succeeded,
                    now - SignedDuration::from_mins(i),
                ))
                .await
                .unwrap();
        }
        store
            .save_run(&run(
                "old-ok",
                "a",
                RunStatus::Succeeded,
                now - SignedDuration::from_hours(24 * (40)),
            ))
            .await
            .unwrap();
        store
            .save_run(&run(
                "old-fail",
                "a",
                RunStatus::Failed,
                now - SignedDuration::from_hours(24 * (40)),
            ))
            .await
            .unwrap();
        let mut pinned = run(
            "pinned",
            "a",
            RunStatus::Succeeded,
            now - SignedDuration::from_hours(24 * (400)),
        );
        pinned.pinned = true;
        store.save_run(&pinned).await.unwrap();

        store
            .prune_runs(
                "a",
                Retention {
                    keep_runs: 4,
                    keep_days: 30,
                    keep_failed_days: 90,
                },
                now,
            )
            .await
            .unwrap();
        let mut left: Vec<String> = store
            .list_runs(&RunFilter {
                limit: 100,
                ..Default::default()
            })
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        left.sort();
        assert_eq!(left, ["ok0", "ok1", "ok2", "ok3", "pinned"]);
    }
}
