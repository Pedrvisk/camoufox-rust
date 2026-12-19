//! The daemon behind `camoufox auto serve`: starts automations on their
//! schedule, handles missed slots, overlap, retries and concurrency.
//!
//! Only one daemon may use a data directory at a time (`daemon.lock`).
//! Automations added or edited from another process (`camoufox auto add`)
//! are picked up within a few seconds; with a watch directory, `.rhai`
//! files there are added and kept in sync automatically.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use camoufox_core::error::{CamoufoxError, Result};
use jiff::{SignedDuration, Timestamp};
use rand::Rng;

use crate::config::{AutomationConfig, MissedPolicy, OverlapPolicy};
use crate::model::{AutomationRecord, Run, RunStatus, Trigger};
use crate::runner::RunOptions;
use crate::schedule::Schedule;
use crate::service::{AddOutcome, AutomationService};
use crate::store::data_dir;

/// How often old runs are pruned while the daemon runs.
const PRUNE_EVERY: Duration = Duration::from_secs(6 * 3600);

/// Called with one human-readable line per daemon event.
pub type Notice = Arc<dyn Fn(&str) + Send + Sync>;

/// Daemon settings.
#[derive(Clone)]
pub struct SchedulerOptions {
    /// Runs allowed at the same time (default 2).
    pub concurrency: usize,
    /// Directory of `.rhai` files to add and keep in sync.
    pub watch_dir: Option<PathBuf>,
    /// How often the store and the watch directory are re-read.
    pub poll_interval: Duration,
    /// Where daemon events go (default: `tracing` info).
    pub notice: Option<Notice>,
    /// Lock file (default `<data dir>/daemon.lock`).
    pub lock_path: Option<PathBuf>,
}

impl Default for SchedulerOptions {
    fn default() -> Self {
        Self {
            concurrency: 2,
            watch_dir: None,
            poll_interval: Duration::from_secs(5),
            notice: None,
            lock_path: None,
        }
    }
}

/// What to run for an automation whose `next_run_at` is in the past
/// when the daemon starts: the catch-up slots and the next slot.
pub fn plan_missed(
    config: &AutomationConfig,
    schedule: &Schedule,
    missed_from: Timestamp,
    last_end: Option<Timestamp>,
    now: Timestamp,
) -> (Vec<Timestamp>, Option<Timestamp>) {
    // Every slot in [missed_from, now].
    let just_before = missed_from - SignedDuration::from_millis(1);
    let next = schedule.next_after(now, last_end);
    let catch_up = match config.missed {
        MissedPolicy::Skip => Vec::new(),
        MissedPolicy::RunOnce => {
            let slots = schedule.slots_between(just_before, now, 100_000);
            match slots.last() {
                Some(last)
                    if Duration::try_from(now - *last).unwrap_or_default()
                        <= config.missed_max_age() =>
                {
                    vec![*last]
                }
                _ => Vec::new(),
            }
        }
        MissedPolicy::CatchUp => {
            let max = config.missed_max.unwrap_or(10) as usize;
            let mut slots = schedule.slots_between(just_before, now, 100_000);
            if slots.len() > max {
                slots.drain(..slots.len() - max);
            }
            slots
        }
    };
    (catch_up, next)
}

/// Delay before retry number `attempt` (2 = first retry).
pub fn retry_delay(config: &AutomationConfig, attempt: u32) -> Duration {
    let base = config.retry_backoff();
    let factor = 2u32.saturating_pow(attempt.saturating_sub(2)).min(64);
    base * factor
}

/// The next start with jitter applied.
fn next_with_jitter(
    schedule: &Schedule,
    config: &AutomationConfig,
    after: Timestamp,
    last_end: Option<Timestamp>,
) -> Option<Timestamp> {
    let next = schedule.next_after(after, last_end)?;
    let jitter = config.jitter();
    if jitter.is_zero() {
        return Some(next);
    }
    let ms = rand::thread_rng().gen_range(0..=jitter.as_millis() as i64);
    Some(next + SignedDuration::from_millis(ms))
}

/// Retries waiting for their time.
type RetryQueue = Arc<Mutex<Vec<(Timestamp, Job)>>>;

struct Job {
    id: String,
    trigger: Trigger,
    attempt: u32,
    slot: Option<Timestamp>,
}

#[derive(Default)]
struct Running {
    /// automation id → running count.
    active: HashMap<String, usize>,
    /// Automations with one run waiting (overlap = queue).
    queued: HashSet<String>,
}

struct Daemon {
    svc: AutomationService,
    opts: SchedulerOptions,
    slots: Arc<tokio::sync::Semaphore>,
    running: Arc<Mutex<Running>>,
    retries: RetryQueue,
    tasks: tokio::task::JoinSet<()>,
    seen_files: HashMap<PathBuf, SystemTime>,
}

impl Daemon {
    fn notice(&self, line: &str) {
        notice(&self.opts.notice, line);
    }
}

fn notice(n: &Option<Notice>, line: &str) {
    match n {
        Some(f) => f(line),
        None => tracing::info!("{line}"),
    }
}

/// Runs the scheduler until `shutdown` resolves; running automations
/// are allowed to finish.
pub async fn serve(
    svc: AutomationService,
    opts: SchedulerOptions,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let lock_path = opts
        .lock_path
        .clone()
        .unwrap_or_else(|| data_dir().join("daemon.lock"));
    let _lock = DaemonLock::acquire(&lock_path)?;

    let mut d = Daemon {
        slots: Arc::new(tokio::sync::Semaphore::new(opts.concurrency.max(1))),
        svc,
        opts,
        running: Arc::default(),
        retries: Arc::default(),
        tasks: tokio::task::JoinSet::new(),
        seen_files: HashMap::new(),
    };

    let interrupted = d.svc.store.interrupt_unfinished(Timestamp::now()).await?;
    if interrupted > 0 {
        d.notice(&format!(
            "{interrupted} run(s) left unfinished by the last daemon marked interrupted"
        ));
    }
    d.sync_watch_dir().await;
    d.handle_missed().await?;

    let automations = d.svc.list().await?;
    let enabled = automations.iter().filter(|a| a.enabled).count();
    d.notice(&format!(
        "scheduler started: {} automation(s), {enabled} enabled, concurrency {}",
        automations.len(),
        d.opts.concurrency.max(1)
    ));

    tokio::pin!(shutdown);
    let mut last_prune: Option<std::time::Instant> = None;
    loop {
        if last_prune.is_none_or(|t| t.elapsed() >= PRUNE_EVERY) {
            last_prune = Some(std::time::Instant::now());
            match d.svc.prune(None).await {
                Ok((0, _)) => {}
                Ok((runs, files)) => d.notice(&format!(
                    "retention: deleted {runs} old run(s) and {files} file(s)"
                )),
                Err(e) => d.notice(&format!("retention failed: {e}")),
            }
        }
        d.sync_watch_dir().await;
        let wake = d.dispatch_due().await?;
        let sleep_for = wake
            .map(|t| Duration::try_from(t - Timestamp::now()).unwrap_or_default())
            .unwrap_or(d.opts.poll_interval)
            .min(d.opts.poll_interval);
        tokio::select! {
            _ = &mut shutdown => break,
            _ = tokio::time::sleep(sleep_for) => {}
            Some(_) = d.tasks.join_next(), if !d.tasks.is_empty() => {}
        }
    }

    let left = d.tasks.len();
    if left > 0 {
        d.notice(&format!(
            "stopping: waiting for {left} running automation(s)"
        ));
    }
    while d.tasks.join_next().await.is_some() {}
    d.notice("scheduler stopped");
    Ok(())
}

impl Daemon {
    /// Adds new or changed `.rhai` files from the watch directory.
    async fn sync_watch_dir(&mut self) {
        let Some(dir) = self.opts.watch_dir.clone() else {
            return;
        };
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                self.notice(&format!("cannot read {}: {e}", dir.display()));
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("rhai") {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if self.seen_files.get(&path) == Some(&modified) {
                continue;
            }
            self.seen_files.insert(path.clone(), modified);
            match self.svc.add_file(&path).await {
                Ok((record, AddOutcome::Created)) => {
                    self.notice(&format!("{}: added from {}", record.id, path.display()))
                }
                Ok((record, AddOutcome::Updated)) => self.notice(&format!(
                    "{}: updated from {} (v{})",
                    record.id,
                    path.display(),
                    record.version
                )),
                Ok(_) => {}
                Err(e) => self.notice(&format!("{}: not loaded: {e}", path.display())),
            }
        }
    }

    /// Applies each automation's missed-run policy at startup.
    async fn handle_missed(&mut self) -> Result<()> {
        let now = Timestamp::now();
        for mut a in self.svc.list().await? {
            let Some(missed_from) = a.next_run_at.filter(|t| *t <= now && a.enabled) else {
                continue;
            };
            let Ok(schedule) = a.config.schedule() else {
                continue;
            };
            let (catch_up, _) = plan_missed(&a.config, &schedule, missed_from, a.last_end_at, now);
            if catch_up.is_empty() {
                self.notice(&format!(
                    "{}: skipped runs missed since {missed_from}",
                    a.id
                ));
            }
            for slot in catch_up {
                self.notice(&format!("{}: catching up the run due at {slot}", a.id));
                self.start(
                    &a,
                    Job {
                        id: a.id.clone(),
                        trigger: Trigger::CatchUp,
                        attempt: 1,
                        slot: Some(slot),
                    },
                );
            }
            a.next_run_at = next_with_jitter(&schedule, &a.config, now, a.last_end_at);
            self.svc.store.save_automation(&a).await?;
        }
        Ok(())
    }

    /// Starts every due run; returns the earliest future wake-up.
    async fn dispatch_due(&mut self) -> Result<Option<Timestamp>> {
        let now = Timestamp::now();
        let mut earliest: Option<Timestamp> = None;
        let mut consider = |t: Timestamp| {
            earliest = Some(earliest.map_or(t, |e: Timestamp| e.min(t)));
        };

        // Retries first.
        let due_retries: Vec<Job> = {
            let mut retries = self.retries.lock().unwrap();
            let (due, later): (Vec<_>, Vec<_>) = retries.drain(..).partition(|(t, _)| *t <= now);
            *retries = later;
            for (t, _) in retries.iter() {
                consider(*t);
            }
            due.into_iter().map(|(_, j)| j).collect()
        };
        for job in due_retries {
            if let Ok(a) = self.svc.get(&job.id).await {
                self.start(&a, job);
            }
        }

        for mut a in self.svc.list().await? {
            if !a.enabled {
                continue;
            }
            let Some(next) = a.next_run_at else { continue };
            if next > now {
                consider(next);
                continue;
            }
            let Ok(schedule) = a.config.schedule() else {
                continue;
            };
            self.start(
                &a,
                Job {
                    id: a.id.clone(),
                    trigger: Trigger::Schedule,
                    attempt: 1,
                    slot: Some(next),
                },
            );
            // Interval schedules are re-planned when the run ends.
            a.next_run_at = match schedule {
                Schedule::Every(_) => None,
                _ => next_with_jitter(&schedule, &a.config, now.max(next), a.last_end_at),
            };
            if let Some(t) = a.next_run_at {
                consider(t);
            }
            self.svc.store.save_automation(&a).await?;
        }
        Ok(earliest)
    }

    /// Starts a run in the background, honouring overlap and concurrency.
    fn start(&mut self, a: &AutomationRecord, job: Job) {
        {
            let mut running = self.running.lock().unwrap();
            let active = running.active.get(&a.id).copied().unwrap_or(0);
            if active > 0 && job.trigger != Trigger::Retry {
                match a.config.overlap {
                    OverlapPolicy::Skip => {
                        drop(running);
                        self.notice(&format!("{}: still running, skipped this start", a.id));
                        return;
                    }
                    OverlapPolicy::Queue => {
                        running.queued.insert(a.id.clone());
                        drop(running);
                        self.notice(&format!("{}: still running, queued", a.id));
                        return;
                    }
                    OverlapPolicy::Allow => {}
                }
            }
            *running.active.entry(a.id.clone()).or_default() += 1;
        }

        let svc = self.svc.clone();
        let slots = self.slots.clone();
        let running = self.running.clone();
        let retries = self.retries.clone();
        let notice_fn = self.opts.notice.clone();
        let record = a.clone();
        self.tasks.spawn(async move {
            let mut job = job;
            loop {
                let _permit = slots.acquire().await.expect("semaphore open");
                notice(
                    &notice_fn,
                    &format!(
                        "{}: started ({}, attempt {})",
                        record.id,
                        job.trigger.as_str(),
                        job.attempt
                    ),
                );
                // Re-read so edits since scheduling apply.
                let current = svc.get(&record.id).await.unwrap_or_else(|_| record.clone());
                let result = crate::runner::execute(
                    &svc,
                    &current,
                    RunOptions {
                        trigger: job.trigger,
                        attempt: job.attempt,
                        scheduled_for: job.slot,
                        ..Default::default()
                    },
                )
                .await;
                drop(_permit);
                after_run(&svc, &current, &job, &result, &retries, &notice_fn).await;

                // overlap = queue: run once more if a start came in meanwhile.
                let again = {
                    let mut r = running.lock().unwrap();
                    if r.queued.remove(&record.id) {
                        true
                    } else {
                        if let Some(n) = r.active.get_mut(&record.id) {
                            *n -= 1;
                            if *n == 0 {
                                r.active.remove(&record.id);
                            }
                        }
                        false
                    }
                };
                if !again {
                    break;
                }
                job = Job {
                    id: record.id.clone(),
                    trigger: Trigger::Schedule,
                    attempt: 1,
                    slot: Some(Timestamp::now()),
                };
            }
        });
    }
}

async fn after_run(
    svc: &AutomationService,
    a: &AutomationRecord,
    job: &Job,
    result: &Result<Run>,
    retries: &RetryQueue,
    notice_fn: &Option<Notice>,
) {
    match result {
        Ok(run) => {
            let took = run
                .duration()
                .map(|d| format!(" in {:.1}s", d.as_secs_f64()))
                .unwrap_or_default();
            let err = run
                .error
                .as_deref()
                .map(|e| format!(": {}", e.lines().next().unwrap_or("")))
                .unwrap_or_default();
            notice(
                notice_fn,
                &format!(
                    "{}: {}{took}{err} (run {})",
                    a.id,
                    run.status.as_str(),
                    run.id
                ),
            );
            let retryable = matches!(run.status, RunStatus::Failed | RunStatus::TimedOut);
            if retryable && job.attempt <= a.config.retries {
                let attempt = job.attempt + 1;
                let delay = retry_delay(&a.config, attempt);
                let at = Timestamp::now() + SignedDuration::try_from(delay).unwrap_or_default();
                notice(
                    notice_fn,
                    &format!(
                        "{}: retry {}/{} in {}",
                        a.id,
                        attempt - 1,
                        a.config.retries,
                        crate::duration::format_duration(delay)
                    ),
                );
                retries.lock().unwrap().push((
                    at,
                    Job {
                        id: a.id.clone(),
                        trigger: Trigger::Retry,
                        attempt,
                        slot: job.slot,
                    },
                ));
            }
        }
        Err(e) => notice(notice_fn, &format!("{}: could not run: {e}", a.id)),
    }

    // Interval schedules count from the end of the run.
    if let Ok(mut current) = svc.get(&a.id).await {
        if let Ok(schedule @ Schedule::Every(_)) = current.config.schedule() {
            if current.next_run_at.is_none() {
                current.next_run_at = next_with_jitter(
                    &schedule,
                    &current.config,
                    Timestamp::now(),
                    current.last_end_at,
                );
                let _ = svc.store.save_automation(&current).await;
            }
        }
    }
}

/// `daemon.lock`: holds the daemon's pid; removed on drop.
struct DaemonLock {
    path: PathBuf,
}

impl DaemonLock {
    fn acquire(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                if pid != std::process::id() && process_alive(pid) {
                    return Err(CamoufoxError::Automation(format!(
                        "another `camoufox auto serve` is running (pid {pid}, lock {})",
                        path.display()
                    )));
                }
            }
        }
        std::fs::write(path, std::process::id().to_string())?;
        Ok(Self {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for DaemonLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    match kill(Pid::from_raw(pid as i32), None) {
        Ok(()) => true,
        Err(nix::errno::Errno::EPERM) => true,
        Err(_) => false,
    }
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    // `tasklist` prints the process row only when it exists.
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
        .unwrap_or(true)
}

#[cfg(not(any(unix, windows)))]
fn process_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn hourly(missed: MissedPolicy) -> (AutomationConfig, Schedule) {
        let config = AutomationConfig {
            schedule: Some("0 0 * * * *".into()),
            missed,
            missed_max: Some(3),
            missed_max_age: Some("2h".into()),
            ..Default::default()
        };
        let schedule = config.schedule().unwrap();
        (config, schedule)
    }

    #[test]
    fn missed_skip() {
        let (c, s) = hourly(MissedPolicy::Skip);
        let (catch, next) = plan_missed(
            &c,
            &s,
            utc("2026-12-19T08:00:00Z"),
            None,
            utc("2026-12-19T12:30:00Z"),
        );
        assert!(catch.is_empty());
        assert_eq!(next, Some(utc("2026-12-19T13:00:00Z")));
    }

    #[test]
    fn missed_run_once_recent_only() {
        let (c, s) = hourly(MissedPolicy::RunOnce);
        let (catch, _) = plan_missed(
            &c,
            &s,
            utc("2026-12-19T08:00:00Z"),
            None,
            utc("2026-12-19T12:30:00Z"),
        );
        assert_eq!(catch, vec![utc("2026-12-19T12:00:00Z")]);
        // Latest missed slot older than missed_max_age: nothing.
        let c = AutomationConfig {
            missed_max_age: Some("10m".into()),
            ..c
        };
        let (catch, _) = plan_missed(
            &c,
            &s,
            utc("2026-12-19T08:00:00Z"),
            None,
            utc("2026-12-19T12:30:00Z"),
        );
        assert!(catch.is_empty());
    }

    #[test]
    fn missed_catch_up_capped_to_latest() {
        let (c, s) = hourly(MissedPolicy::CatchUp);
        let (catch, _) = plan_missed(
            &c,
            &s,
            utc("2026-12-19T08:00:00Z"),
            None,
            utc("2026-12-19T12:30:00Z"),
        );
        assert_eq!(
            catch,
            vec![
                utc("2026-12-19T10:00:00Z"),
                utc("2026-12-19T11:00:00Z"),
                utc("2026-12-19T12:00:00Z")
            ]
        );
    }

    #[test]
    fn retry_backoff_doubles() {
        let c = AutomationConfig {
            retry_backoff: Some("30s".into()),
            ..Default::default()
        };
        assert_eq!(retry_delay(&c, 2), Duration::from_secs(30));
        assert_eq!(retry_delay(&c, 3), Duration::from_secs(60));
        assert_eq!(retry_delay(&c, 4), Duration::from_secs(120));
    }

    #[test]
    fn lock_refuses_live_pid_and_replaces_stale() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.lock");
        // Stale pid: replaced.
        std::fs::write(&path, "999999999").unwrap();
        let lock = DaemonLock::acquire(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            std::process::id().to_string()
        );
        drop(lock);
        assert!(!path.exists());
        #[cfg(unix)]
        {
            // pid 1 is always alive.
            std::fs::write(&path, "1").unwrap();
            assert!(DaemonLock::acquire(&path).is_err());
        }
    }
}
