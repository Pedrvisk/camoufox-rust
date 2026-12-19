//! [`AutomationService`]: the entry point used by the CLI and by library
//! users — add/list/remove automations, manage secrets, run and schedule.

use std::path::Path;
use std::sync::Arc;

use camoufox_core::error::{CamoufoxError, Result};
use jiff::{SignedDuration, Timestamp};

use crate::config::{parse_config, validate_id};
use crate::model::{AutomationRecord, Retention, Run, RunEvent, RunFilter, RunStatus};
use crate::runner::{juggler_factory, DriverFactory, RunOptions};
use crate::secrets::SecretBox;
use crate::store::{self, AutomationStore};

/// Outcome of [`AutomationService::add_script`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddOutcome {
    /// A new automation.
    Created,
    /// The script changed; the version was bumped.
    Updated,
    /// Same script as stored.
    Unchanged,
}

/// What [`AutomationService::prune_runs`] deletes.
#[derive(Debug, Clone, Default)]
pub struct PruneOptions {
    /// Only runs of this automation (all automations when `None`).
    pub automation_id: Option<String>,
    /// Instead of each automation's `keep_*` settings, every finished run
    /// created more than this long ago.
    pub older_than: Option<SignedDuration>,
    /// Only runs that ended with this status.
    pub status: Option<RunStatus>,
    /// Report what would go, delete nothing.
    pub dry_run: bool,
}

/// What [`AutomationService::prune_runs`] deleted (or, in a dry run,
/// would delete).
#[derive(Debug, Clone, Default)]
pub struct PruneReport {
    /// The runs, newest first.
    pub runs: Vec<Run>,
    /// Their saved files.
    pub files: usize,
    /// Size of those files.
    pub bytes: u64,
    /// Nothing was deleted.
    pub dry_run: bool,
}

/// Automations, their history and their secrets.
#[derive(Clone)]
pub struct AutomationService {
    pub(crate) store: Arc<dyn AutomationStore>,
    pub(crate) secrets: SecretBox,
    pub(crate) driver_factory: DriverFactory,
}

impl AutomationService {
    /// Opens the store at `spec` (see [`store::open`]) with the default
    /// secret key.
    pub async fn open(spec: &str) -> Result<Self> {
        let store: Arc<dyn AutomationStore> = Arc::from(store::open(spec).await?);
        Ok(Self {
            store,
            secrets: SecretBox::load_default()?,
            driver_factory: juggler_factory(),
        })
    }

    /// Opens [`store::default_spec`].
    pub async fn open_default() -> Result<Self> {
        Self::open(&store::default_spec()).await
    }

    /// Builds from parts (tests, custom stores).
    pub fn with_store(store: Arc<dyn AutomationStore>, secrets: SecretBox) -> Self {
        Self {
            store,
            secrets,
            driver_factory: juggler_factory(),
        }
    }

    /// Replaces how browsers are started (tests, custom drivers).
    pub fn with_driver_factory(mut self, factory: DriverFactory) -> Self {
        self.driver_factory = factory;
        self
    }

    /// Runs an automation now and waits for the result.
    pub async fn run_now(&self, id: &str, opts: RunOptions) -> Result<Run> {
        let record = self.get(id).await?;
        crate::runner::execute(self, &record, opts).await
    }

    /// The underlying store.
    pub fn store(&self) -> &Arc<dyn AutomationStore> {
        &self.store
    }

    /// The secret sealer.
    pub fn secret_box(&self) -> &SecretBox {
        &self.secrets
    }

    /// Adds or updates an automation from a `.rhai` file. The id comes
    /// from `config(#{ id })` or the file name.
    pub async fn add_file(&self, path: &Path) -> Result<(AutomationRecord, AddOutcome)> {
        let script = std::fs::read_to_string(path)
            .map_err(|e| CamoufoxError::Automation(format!("{}: {e}", path.display())))?;
        let fallback = id_from_path(path)?;
        let source = std::fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .display()
            .to_string();
        self.add_script(&script, Some(&fallback), Some(source))
            .await
    }

    /// Adds or updates an automation from script text.
    pub async fn add_script(
        &self,
        script: &str,
        fallback_id: Option<&str>,
        source_path: Option<String>,
    ) -> Result<(AutomationRecord, AddOutcome)> {
        let config = parse_config(script)?;
        let id = config
            .id
            .clone()
            .or_else(|| fallback_id.map(str::to_string))
            .ok_or_else(|| {
                CamoufoxError::Automation("config() has no id and none was given".into())
            })?;
        validate_id(&id)?;
        let now = Timestamp::now();
        let schedule = config.schedule()?;
        let existing = self.store.get_automation(&id).await?;
        let (record, outcome) = match existing {
            Some(mut record) => {
                if record.script == script && record.source_path == source_path {
                    return Ok((record, AddOutcome::Unchanged));
                }
                let changed = record.script != script;
                if changed {
                    record.version += 1;
                    record.updated_at = now;
                    // A changed enabled flag in config() wins.
                    if record.config.enabled != config.enabled {
                        record.enabled = config.is_enabled();
                    }
                }
                record.script = script.to_string();
                record.config = config;
                record.source_path = source_path;
                record.next_run_at = schedule.next_after(now, record.last_end_at);
                (
                    record,
                    if changed {
                        AddOutcome::Updated
                    } else {
                        AddOutcome::Unchanged
                    },
                )
            }
            None => (
                AutomationRecord {
                    enabled: config.is_enabled(),
                    id: id.clone(),
                    script: script.to_string(),
                    next_run_at: schedule.next_after(now, None),
                    config,
                    source_path,
                    version: 1,
                    created_at: now,
                    updated_at: now,
                    last_run_at: None,
                    last_end_at: None,
                    last_status: None,
                },
                AddOutcome::Created,
            ),
        };
        self.store.save_automation(&record).await?;
        Ok((record, outcome))
    }

    /// Every automation.
    pub async fn list(&self) -> Result<Vec<AutomationRecord>> {
        self.store.list_automations().await
    }

    /// One automation, or an error naming the id.
    pub async fn get(&self, id: &str) -> Result<AutomationRecord> {
        self.store.get_automation(id).await?.ok_or_else(|| {
            CamoufoxError::Automation(format!("no automation '{id}' (see `camoufox auto list`)"))
        })
    }

    /// Removes an automation and its history (artifact files included).
    pub async fn remove(&self, id: &str) -> Result<bool> {
        let runs = self
            .store
            .list_runs(&RunFilter {
                automation_id: Some(id.to_string()),
                limit: usize::MAX,
                ..Default::default()
            })
            .await?;
        for run in &runs {
            for a in self.store.list_artifacts(&run.id).await? {
                let _ = std::fs::remove_file(&a.path);
            }
            let _ = std::fs::remove_dir(store::artifacts_dir().join(&run.id));
        }
        self.store.delete_automation(id).await
    }

    /// Deletes old runs (and their files) of one automation, or of all,
    /// following each automation's `keep_*` settings. Returns how many
    /// runs and files were deleted.
    pub async fn prune(&self, id: Option<&str>) -> Result<(usize, usize)> {
        let report = self
            .prune_runs(&PruneOptions {
                automation_id: id.map(str::to_string),
                ..Default::default()
            })
            .await?;
        Ok((report.runs.len(), report.files))
    }

    /// Deletes old runs and their files: by each automation's `keep_*`
    /// settings, or by age with [`PruneOptions::older_than`]. Pinned and
    /// unfinished runs always stay. With [`PruneOptions::dry_run`] it
    /// only reports what would go.
    pub async fn prune_runs(&self, opts: &PruneOptions) -> Result<PruneReport> {
        if let Some(id) = &opts.automation_id {
            self.get(id).await?;
        }
        let now = Timestamp::now();
        let mut candidates: Vec<Run> = match opts.older_than {
            Some(age) => {
                if age.is_negative() {
                    return Err(CamoufoxError::Automation(
                        "prune: the age must not be negative".into(),
                    ));
                }
                self.store
                    .list_runs(&RunFilter {
                        automation_id: opts.automation_id.clone(),
                        status: opts.status,
                        until: Some(now - age),
                        limit: usize::MAX,
                        ..Default::default()
                    })
                    .await?
            }
            None => {
                let automations = match &opts.automation_id {
                    Some(id) => vec![self.get(id).await?],
                    None => self.list().await?,
                };
                let mut runs = Vec::new();
                for a in automations {
                    let ids = self
                        .store
                        .prunable_runs(&a.id, Retention::for_config(&a.config), now)
                        .await?;
                    for id in ids {
                        if let Some(run) = self.store.get_run(&id).await? {
                            runs.push(run);
                        }
                    }
                }
                runs
            }
        };
        candidates.retain(|r| {
            !r.pinned && r.status.is_finished() && opts.status.is_none_or(|s| s == r.status)
        });
        candidates.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));

        let mut report = PruneReport {
            dry_run: opts.dry_run,
            ..Default::default()
        };
        if opts.dry_run {
            for run in &candidates {
                for a in self.store.list_artifacts(&run.id).await? {
                    report.files += 1;
                    report.bytes += a.bytes;
                }
            }
            report.runs = candidates;
            return Ok(report);
        }
        if candidates.is_empty() {
            return Ok(report);
        }
        let ids: Vec<String> = candidates.iter().map(|r| r.id.clone()).collect();
        let pruned = self.store.delete_runs(&ids).await?;
        for f in &pruned.artifacts {
            if std::fs::remove_file(&f.path).is_ok() {
                report.files += 1;
                report.bytes += f.bytes;
            }
        }
        for run_id in &pruned.run_ids {
            let _ = std::fs::remove_dir(store::artifacts_dir().join(run_id));
        }
        candidates.retain(|r| pruned.run_ids.contains(&r.id));
        report.runs = candidates;
        Ok(report)
    }

    /// Turns scheduling on or off.
    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<AutomationRecord> {
        let mut record = self.get(id).await?;
        record.enabled = enabled;
        if enabled {
            record.next_run_at = record
                .config
                .schedule()?
                .next_after(Timestamp::now(), record.last_end_at);
        }
        self.store.save_automation(&record).await?;
        Ok(record)
    }

    /// Runs, newest first.
    pub async fn history(&self, filter: &RunFilter) -> Result<Vec<Run>> {
        self.store.list_runs(filter).await
    }

    /// One run, or an error naming the id.
    pub async fn run_details(&self, run_id: &str) -> Result<Run> {
        self.store.get_run(run_id).await?.ok_or_else(|| {
            CamoufoxError::Automation(format!("no run '{run_id}' (see `camoufox auto history`)"))
        })
    }

    /// A run's timeline after `after`.
    pub async fn events(&self, run_id: &str, after: u32) -> Result<Vec<RunEvent>> {
        self.store.list_events(run_id, after).await
    }

    /// Pins or unpins a run (pinned runs are never pruned).
    pub async fn set_pinned(&self, run_id: &str, pinned: bool) -> Result<()> {
        let mut run = self.run_details(run_id).await?;
        run.pinned = pinned;
        self.store.save_run(&run).await
    }

    /// Saves a secret.
    pub async fn set_secret(&self, name: &str, value: &str) -> Result<()> {
        crate::secrets::set_secret(self.store.as_ref(), &self.secrets, name, value).await
    }

    /// Reads a secret.
    pub async fn get_secret(&self, name: &str) -> Result<Option<String>> {
        crate::secrets::get_secret(self.store.as_ref(), &self.secrets, name).await
    }

    /// Secret names and when they were set (never the values).
    pub async fn list_secrets(&self) -> Result<Vec<(String, Timestamp)>> {
        self.store.list_secrets().await
    }

    /// Deletes a secret.
    pub async fn remove_secret(&self, name: &str) -> Result<bool> {
        self.store.delete_secret(name).await
    }
}

/// `prices.rhai` → `prices`.
pub fn id_from_path(path: &Path) -> Result<String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| CamoufoxError::Automation(format!("bad file name {}", path.display())))?;
    let id = stem.strip_suffix(".auto").unwrap_or(stem).to_string();
    validate_id(&id)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SqliteAutomationStore;

    fn service() -> AutomationService {
        AutomationService::with_store(
            Arc::new(SqliteAutomationStore::open_in_memory().unwrap()),
            SecretBox::from_key(&[3u8; 32]).unwrap(),
        )
    }

    #[tokio::test]
    async fn add_update_and_versions() {
        let svc = service();
        let script = r#"config(#{ id: "p", every: "10m" }); log("hi");"#;
        let (rec, out) = svc.add_script(script, None, None).await.unwrap();
        assert_eq!(out, AddOutcome::Created);
        assert_eq!(rec.version, 1);
        assert!(rec.next_run_at.is_some());

        let (_, out) = svc.add_script(script, None, None).await.unwrap();
        assert_eq!(out, AddOutcome::Unchanged);

        let changed = r#"config(#{ id: "p", every: "10m" }); log("bye");"#;
        let (rec, out) = svc.add_script(changed, None, None).await.unwrap();
        assert_eq!(out, AddOutcome::Updated);
        assert_eq!(rec.version, 2);
    }

    #[tokio::test]
    async fn id_from_file_name_and_enable() {
        let svc = service();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daily-check.rhai");
        std::fs::write(
            &path,
            "config(#{ schedule: \"0 9 * * *\", enabled: false });",
        )
        .unwrap();
        let (rec, _) = svc.add_file(&path).await.unwrap();
        assert_eq!(rec.id, "daily-check");
        assert!(!rec.enabled);
        let rec = svc.set_enabled("daily-check", true).await.unwrap();
        assert!(rec.enabled);
        assert!(svc.remove("daily-check").await.unwrap());
        assert!(svc.get("daily-check").await.is_err());
    }

    #[tokio::test]
    async fn rejects_invalid_scripts() {
        let svc = service();
        assert!(svc.add_script("log(1);", Some("x"), None).await.is_err());
        assert!(svc.add_script("config(#{});", None, None).await.is_err());
    }
}
