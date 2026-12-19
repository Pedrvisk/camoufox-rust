//! `camoufox auto …`: scheduled automations written in Rhai (needs the
//! `automation` feature).

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use camoufox_automation::{os_service, AddOutcome, AutomationService};
use camoufox_core::error::{CamoufoxError, Result};
use clap::{Args, Subcommand};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

#[derive(Args)]
pub struct AutoArgs {
    /// Automation store (sqlite[:<path>], memory, mysql://user:pass@host/db). Default:
    /// $CAMOUFOX_AUTOMATION_STORE or sqlite in the data directory.
    #[arg(long, global = true)]
    store: Option<String>,
    #[command(subcommand)]
    action: AutoAction,
}

#[derive(Subcommand)]
enum AutoAction {
    /// Check a script: syntax, config() block and schedule.
    Validate {
        /// A .rhai file or the id of a stored automation.
        target: String,
    },
    /// Add (or update) automations from .rhai files.
    Add {
        /// One or more .rhai files.
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// List automations with their next and last runs.
    List,
    /// Show an automation's settings and script.
    Show {
        /// Automation id.
        id: String,
        /// Print only the script (handy to export: `show id --script > id.rhai`).
        #[arg(long)]
        script: bool,
    },
    /// Turn scheduling on.
    Enable {
        /// Automation id.
        id: String,
    },
    /// Turn scheduling off (manual runs still work).
    Disable {
        /// Automation id.
        id: String,
    },
    /// Remove an automation and its run history.
    Rm {
        /// Automation id.
        id: String,
    },
    /// Show the next scheduled starts.
    Next {
        /// A .rhai file or an automation id.
        target: String,
        /// How many.
        #[arg(short, long, default_value_t = 5)]
        n: usize,
    },
    /// Create a new .rhai file from a template.
    Init {
        /// Automation id (also the file name: <name>.rhai).
        name: String,
        /// Template: screenshot, extract, login or api.
        #[arg(long, short, default_value = "screenshot")]
        template: String,
        /// Directory to write into.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Run an automation now and print its steps as they happen.
    Run {
        /// A .rhai file (added or updated first) or an automation id.
        target: String,
        /// Show the browser window.
        #[arg(long)]
        headed: bool,
        /// Override a var: --var key=value (repeatable; JSON values allowed).
        #[arg(long = "var", value_name = "KEY=VALUE")]
        vars: Vec<String>,
        /// Run the browser steps but send nothing: http_request calls and
        /// webhooks are only recorded, state_set lasts for this run only.
        #[arg(long)]
        dry_run: bool,
    },
    /// Start the scheduler: runs every enabled automation on its schedule
    /// until Ctrl+C.
    Serve {
        /// Also add and keep in sync every .rhai file in this directory.
        #[arg(long)]
        watch: Option<PathBuf>,
        /// Runs allowed at the same time.
        #[arg(long, default_value_t = 2)]
        concurrency: usize,
    },
    /// List past runs, newest first.
    History {
        /// Only this automation.
        id: Option<String>,
        /// Only this status (succeeded, failed, timed_out, cancelled, interrupted).
        #[arg(long)]
        status: Option<String>,
        /// How many (0 = all).
        #[arg(short, long, default_value_t = 20)]
        n: usize,
        /// Only runs started at or after this: a date (2026-12-01), a
        /// date and time (2026-12-01T08:00), or an age (7d, 12h).
        #[arg(long, value_name = "WHEN")]
        since: Option<String>,
        /// Only runs started before this (same forms as --since).
        #[arg(long, value_name = "WHEN")]
        until: Option<String>,
        /// Print the runs as a JSON array (every field, UTC times).
        #[arg(long, conflicts_with = "csv")]
        json: bool,
        /// Print the runs as CSV with a header row (UTC times).
        #[arg(long)]
        csv: bool,
    },
    /// Show everything a run recorded: steps, logs, HTTP calls, outputs, files.
    ShowRun {
        /// Run id (see `history`).
        run_id: String,
        /// Print the run, its timeline and its files as JSON.
        #[arg(long, conflicts_with = "csv")]
        json: bool,
        /// Print the run's timeline as CSV with a header row.
        #[arg(long)]
        csv: bool,
    },
    /// Print a run's timeline; --follow waits for new lines until it ends.
    Logs {
        /// Run id.
        run_id: String,
        /// Keep printing until the run ends.
        #[arg(long, short)]
        follow: bool,
    },
    /// Copy a run's files (screenshots, HTML) into a directory.
    Artifacts {
        /// Run id.
        run_id: String,
        /// Destination directory.
        #[arg(long, short, default_value = ".")]
        out: PathBuf,
    },
    /// Keep a run forever (never pruned).
    Pin {
        /// Run id.
        run_id: String,
    },
    /// Let a pinned run be pruned again.
    Unpin {
        /// Run id.
        run_id: String,
    },
    /// Delete old runs and their files now. Without --older-than it follows
    /// each automation's keep_* settings (the daemon also does this every
    /// 6 hours). Pinned and unfinished runs always stay.
    Prune {
        /// Only this automation.
        id: Option<String>,
        /// Delete every run created more than this long ago (30d, 12h,
        /// 1h30m), ignoring the keep_* settings.
        #[arg(long, value_name = "AGE")]
        older_than: Option<String>,
        /// Only runs that ended with this status (succeeded, failed,
        /// timed_out, cancelled, interrupted).
        #[arg(long)]
        status: Option<String>,
        /// Only list what would be deleted.
        #[arg(long)]
        dry_run: bool,
    },
    /// Keep `auto serve` running in the background (systemd, launchd or
    /// Task Scheduler), started at login.
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Manage secrets read by scripts with secret("name").
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
}

#[derive(Args, Clone)]
struct ServeFlags {
    /// Folder of .rhai files the service keeps in sync.
    #[arg(long)]
    watch: Option<PathBuf>,
    /// Runs allowed at the same time.
    #[arg(long, default_value_t = 2)]
    concurrency: usize,
}

#[derive(Subcommand)]
enum ServiceAction {
    /// Install and start the background service for the current user.
    Install {
        #[command(flatten)]
        flags: ServeFlags,
        /// Only write the service file; don't enable or start it.
        #[arg(long)]
        no_start: bool,
    },
    /// Stop and remove the background service.
    Uninstall,
    /// Print what `install` would write, without changing anything.
    Print {
        #[command(flatten)]
        flags: ServeFlags,
    },
}

#[derive(Subcommand)]
enum SecretAction {
    /// Store a secret (asks for the value when --value is not given).
    Set {
        /// Secret name.
        name: String,
        /// Value (prefer typing it at the prompt or piping it on stdin,
        /// so it does not land in your shell history).
        #[arg(long)]
        value: Option<String>,
    },
    /// List secret names (never the values).
    List,
    /// Delete a secret.
    Rm {
        /// Secret name.
        name: String,
    },
}

pub async fn run(args: AutoArgs) -> Result<()> {
    let spec_arg = args.store.clone();
    let spec = args
        .store
        .unwrap_or_else(camoufox_automation::store::default_spec);
    // `validate` and `next` on a file need no store.
    match &args.action {
        AutoAction::Validate { target } if is_file(target) => {
            let script = read_script(Path::new(target))?;
            let config = camoufox_automation::config::parse_config(&script)?;
            println!("{target}: ok ({})", config.schedule()?.describe());
            return Ok(());
        }
        AutoAction::Init {
            name,
            template,
            dir,
        } => {
            camoufox_automation::config::validate_id(name)?;
            let body = camoufox_automation::templates::render(template, name).ok_or_else(|| {
                CamoufoxError::Automation(format!(
                    "unknown template '{template}' (choose from: {})",
                    camoufox_automation::templates::NAMES.join(", ")
                ))
            })?;
            let path = dir.join(format!("{name}.rhai"));
            if path.exists() {
                return Err(CamoufoxError::Automation(format!(
                    "{} already exists",
                    path.display()
                )));
            }
            std::fs::create_dir_all(dir)?;
            std::fs::write(&path, body)?;
            println!("created {}", path.display());
            println!("next: edit it, then `camoufox auto run {}`", path.display());
            return Ok(());
        }
        AutoAction::Next { target, n } if is_file(target) => {
            let script = read_script(Path::new(target))?;
            let config = camoufox_automation::config::parse_config(&script)?;
            print_next(&config.schedule()?, *n);
            return Ok(());
        }
        _ => {}
    }
    let svc = AutomationService::open(&spec).await?;
    match args.action {
        AutoAction::Validate { target } => {
            let record = svc.get(&target).await?;
            let config = camoufox_automation::config::parse_config(&record.script)?;
            println!("{target}: ok ({})", config.schedule()?.describe());
        }
        AutoAction::Add { files } => {
            for file in files {
                let (record, outcome) = svc.add_file(&file).await?;
                let what = match outcome {
                    AddOutcome::Created => "added",
                    AddOutcome::Updated => "updated",
                    AddOutcome::Unchanged => "unchanged",
                };
                println!(
                    "{}: {what} (v{}, {}, next: {})",
                    record.id,
                    record.version,
                    record.config.schedule()?.describe(),
                    when(record.next_run_at.filter(|_| record.enabled))
                );
            }
        }
        AutoAction::List => {
            let all = svc.list().await?;
            if all.is_empty() {
                println!("no automations yet: `camoufox auto init <name>` creates one");
                return Ok(());
            }
            println!(
                "{:<24} {:<8} {:<34} {:<20} LAST",
                "ID", "STATE", "SCHEDULE", "NEXT"
            );
            for a in all {
                let last = match (a.last_run_at, a.last_status) {
                    (Some(t), Some(s)) => format!("{} {}", s.as_str(), local(t)),
                    (Some(t), None) => local(t),
                    _ => "-".into(),
                };
                println!(
                    "{:<24} {:<8} {:<34} {:<20} {last}",
                    a.id,
                    if a.enabled { "on" } else { "off" },
                    a.config
                        .schedule()
                        .map(|s| s.describe())
                        .unwrap_or_else(|e| format!("invalid: {e}")),
                    when(a.next_run_at.filter(|_| a.enabled)),
                );
            }
        }
        AutoAction::Show { id, script } => {
            let a = svc.get(&id).await?;
            if script {
                print!("{}", a.script);
                return Ok(());
            }
            println!("id:        {}", a.id);
            println!("name:      {}", a.name());
            if let Some(d) = &a.config.description {
                println!("about:     {d}");
            }
            println!("state:     {}", if a.enabled { "on" } else { "off" });
            println!("schedule:  {}", a.config.schedule()?.describe());
            println!("next:      {}", when(a.next_run_at.filter(|_| a.enabled)));
            println!("version:   {} (updated {})", a.version, local(a.updated_at));
            if let Some(p) = &a.source_path {
                println!("file:      {p}");
            }
            println!("\n{}", a.script.trim_end());
        }
        AutoAction::Enable { id } => {
            let a = svc.set_enabled(&id, true).await?;
            println!("{id}: on (next: {})", when(a.next_run_at));
        }
        AutoAction::Disable { id } => {
            svc.set_enabled(&id, false).await?;
            println!("{id}: off");
        }
        AutoAction::Rm { id } => {
            if svc.remove(&id).await? {
                println!("{id}: removed with its history");
            } else {
                println!("{id}: not found");
            }
        }
        AutoAction::Next { target, n } => {
            let a = svc.get(&target).await?;
            print_next(&a.config.schedule()?, n);
        }
        AutoAction::Init { .. } => unreachable!("handled above"),
        AutoAction::Serve { watch, concurrency } => {
            let opts = camoufox_automation::scheduler::SchedulerOptions {
                concurrency,
                watch_dir: watch,
                notice: Some(std::sync::Arc::new(|line: &str| {
                    println!(
                        "{} {line}",
                        ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S")
                    );
                })),
                ..Default::default()
            };
            let shutdown = async {
                let _ = tokio::signal::ctrl_c().await;
            };
            camoufox_automation::scheduler::serve(svc, opts, shutdown).await?;
        }
        AutoAction::Prune {
            id,
            older_than,
            status,
            dry_run,
        } => {
            let older_than = older_than
                .map(|age| {
                    camoufox_automation::duration::parse_duration(&age).and_then(|d| {
                        SignedDuration::try_from(d).map_err(|e| {
                            CamoufoxError::Automation(format!("--older-than '{age}': {e}"))
                        })
                    })
                })
                .transpose()?;
            let report = svc
                .prune_runs(&camoufox_automation::PruneOptions {
                    automation_id: id,
                    older_than,
                    status: parse_status(status)?,
                    dry_run,
                })
                .await?;
            if dry_run {
                for r in &report.runs {
                    println!(
                        "would delete {:<44} {:<12} {}",
                        r.id,
                        r.status.as_str(),
                        local(r.created_at)
                    );
                }
                println!(
                    "dry run: {} run(s) and {} file(s) ({}) would be deleted",
                    report.runs.len(),
                    report.files,
                    fmt_bytes(report.bytes)
                );
            } else {
                println!(
                    "deleted {} old run(s) and {} file(s) ({})",
                    report.runs.len(),
                    report.files,
                    fmt_bytes(report.bytes)
                );
            }
        }
        AutoAction::Service { action } => service_command(action, spec_arg.as_deref())?,
        AutoAction::Run {
            target,
            headed,
            vars,
            dry_run,
        } => {
            let id = if is_file(&target) {
                let (record, outcome) = svc.add_file(Path::new(&target)).await?;
                if outcome != AddOutcome::Unchanged {
                    println!("{}: saved (v{})", record.id, record.version);
                }
                record.id
            } else {
                target
            };
            let mut opts = camoufox_automation::runner::RunOptions {
                headless: headed.then_some(false),
                on_event: Some(std::sync::Arc::new(print_event)),
                dry_run,
                ..Default::default()
            };
            for kv in vars {
                let (k, v) = kv.split_once('=').ok_or_else(|| {
                    CamoufoxError::Automation(format!("--var '{kv}': expected key=value"))
                })?;
                let value = serde_json::from_str(v)
                    .unwrap_or_else(|_| serde_json::Value::String(v.to_string()));
                opts.vars.insert(k.to_string(), value);
            }
            let run = svc.run_now(&id, opts).await?;
            println!();
            print_run_summary(&run);
            if dry_run {
                println!("dry run: no HTTP call or webhook was sent");
            }
            if run.status.is_failure()
                || run.status == camoufox_automation::model::RunStatus::Cancelled
            {
                std::process::exit(2);
            }
        }
        AutoAction::History {
            id,
            status,
            n,
            since,
            until,
            json,
            csv,
        } => {
            let now = Timestamp::now();
            let runs = svc
                .history(&camoufox_automation::model::RunFilter {
                    automation_id: id,
                    status: parse_status(status)?,
                    since: since.as_deref().map(|w| parse_when(w, now)).transpose()?,
                    until: until.as_deref().map(|w| parse_when(w, now)).transpose()?,
                    limit: if n == 0 { usize::MAX } else { n },
                })
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&runs)?);
                return Ok(());
            }
            if csv {
                print!("{}", camoufox_automation::export::runs_csv(&runs));
                return Ok(());
            }
            if runs.is_empty() {
                println!("no runs yet");
            }
            println!(
                "{:<44} {:<12} {:<9} {:<20} {:>8}  ERROR",
                "RUN", "STATUS", "TRIGGER", "STARTED", "TIME"
            );
            for r in runs {
                println!(
                    "{:<44} {:<12} {:<9} {:<20} {:>8}  {}",
                    r.id,
                    r.status.as_str(),
                    r.trigger.as_str(),
                    when(r.started_at),
                    r.duration().map(fmt_secs).unwrap_or_default(),
                    r.error.as_deref().map(first_line).unwrap_or_default()
                );
            }
        }
        AutoAction::ShowRun { run_id, json, csv } => {
            let run = svc.run_details(&run_id).await?;
            let events = svc.events(&run_id, 0).await?;
            if csv {
                print!(
                    "{}",
                    camoufox_automation::export::events_csv(&run.id, &events)
                );
                return Ok(());
            }
            let artifacts = svc.store().list_artifacts(&run_id).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "run": run,
                        "events": events,
                        "artifacts": artifacts,
                    }))?
                );
                return Ok(());
            }
            print_run_summary(&run);
            println!("\ntimeline:");
            for e in &events {
                print_event(e);
            }
            if !artifacts.is_empty() {
                println!("\nfiles:");
                for a in &artifacts {
                    println!(
                        "  {:<10} {:<20} {} ({} bytes)",
                        a.kind, a.name, a.path, a.bytes
                    );
                }
            }
        }
        AutoAction::Logs { run_id, follow } => {
            let mut after = 0;
            loop {
                for e in svc.events(&run_id, after).await? {
                    after = e.seq;
                    print_event(&e);
                }
                if !follow || svc.run_details(&run_id).await?.status.is_finished() {
                    // One last read so nothing written at the end is missed.
                    if follow {
                        for e in svc.events(&run_id, after).await? {
                            print_event(&e);
                        }
                    }
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
        AutoAction::Artifacts { run_id, out } => {
            let artifacts = svc.store().list_artifacts(&run_id).await?;
            if artifacts.is_empty() {
                println!("run {run_id} saved no files");
            }
            std::fs::create_dir_all(&out)?;
            for a in artifacts {
                let src = Path::new(&a.path);
                let name = src.file_name().map(|n| n.to_owned()).unwrap_or_default();
                let dest = out.join(name);
                std::fs::copy(src, &dest)
                    .map_err(|e| CamoufoxError::Automation(format!("{}: {e}", a.path)))?;
                println!("{}", dest.display());
            }
        }
        AutoAction::Pin { run_id } => {
            svc.set_pinned(&run_id, true).await?;
            println!("{run_id}: pinned");
        }
        AutoAction::Unpin { run_id } => {
            svc.set_pinned(&run_id, false).await?;
            println!("{run_id}: unpinned");
        }
        AutoAction::Secret { action } => match action {
            SecretAction::Set { name, value } => {
                let value = match value {
                    Some(v) => v,
                    None => prompt(&format!("value for '{name}': "))?,
                };
                svc.set_secret(&name, &value).await?;
                println!("secret '{name}' saved (encrypted)");
            }
            SecretAction::List => {
                let all = svc.list_secrets().await?;
                if all.is_empty() {
                    println!("no secrets");
                }
                for (name, at) in all {
                    println!("{name:<32} set {}", local(at));
                }
            }
            SecretAction::Rm { name } => {
                if svc.remove_secret(&name).await? {
                    println!("secret '{name}' deleted");
                } else {
                    println!("secret '{name}' not found");
                }
            }
        },
    }
    Ok(())
}

fn parse_status(status: Option<String>) -> Result<Option<camoufox_automation::model::RunStatus>> {
    status
        .map(|s| {
            camoufox_automation::model::RunStatus::parse(&s)
                .ok_or_else(|| CamoufoxError::Automation(format!("unknown status '{s}'")))
        })
        .transpose()
}

/// `--since` / `--until`: an RFC 3339 instant, a local date or date and
/// time, or an age back from now (`7d`, `12h`).
fn parse_when(text: &str, now: Timestamp) -> Result<Timestamp> {
    let text = text.trim();
    if let Ok(t) = text.parse::<Timestamp>() {
        return Ok(t);
    }
    if let Ok(dt) = text.parse::<jiff::civil::DateTime>() {
        if let Ok(z) = dt.to_zoned_datetime(TimeZone::system()) {
            return Ok(z.timestamp());
        }
    }
    if let Ok(d) = text.parse::<jiff::civil::Date>() {
        if let Ok(z) = d.to_zoned_datetime(TimeZone::system()) {
            return Ok(z.timestamp());
        }
    }
    if let Ok(age) = camoufox_automation::duration::parse_duration(text) {
        if let Ok(age) = SignedDuration::try_from(age) {
            if let Ok(t) = now.checked_sub(age) {
                return Ok(t);
            }
        }
    }
    Err(CamoufoxError::Automation(format!(
        "'{text}': expected a date (2026-12-01), a date and time (2026-12-01T08:00), \
         an RFC 3339 time or an age (7d, 12h)"
    )))
}

fn fmt_bytes(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GiB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MiB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KiB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

fn print_event(e: &camoufox_automation::model::RunEvent) {
    use camoufox_automation::model::{EventKind, Level};
    let mark = match (e.level, e.kind) {
        (Level::Error, _) => "x",
        (Level::Warn, _) => "!",
        (_, EventKind::Step) => ">",
        (_, EventKind::Http) => "~",
        (_, EventKind::Log) => "-",
        (_, EventKind::System) => "*",
    };
    let time =
        e.at.to_zoned_datetime(TimeZone::system())
            .strftime("%H:%M:%S");
    let took = e
        .duration_ms
        .map(|d| format!(" ({d} ms)"))
        .unwrap_or_default();
    println!("{time} {mark} {}{took}", e.message);
}

fn print_run_summary(run: &camoufox_automation::model::Run) {
    println!("run:      {}", run.id);
    println!(
        "status:   {} ({}, attempt {}, v{})",
        run.status.as_str(),
        run.trigger.as_str(),
        run.attempt,
        run.version
    );
    println!("started:  {}", when(run.started_at));
    if let Some(d) = run.duration() {
        println!("took:     {}", fmt_secs(d));
    }
    if let Some(p) = &run.persona_id {
        println!("persona:  {p}");
    }
    if let Some(e) = &run.error {
        println!("error:    {e}");
    }
    if !run.outputs.is_empty() {
        println!("outputs:");
        for (k, v) in &run.outputs {
            println!("  {k} = {v}");
        }
    }
    if let Some(r) = &run.result {
        println!("result:   {r}");
    }
}

fn fmt_secs(d: SignedDuration) -> String {
    format!("{:.1}s", d.as_secs_f64())
}

fn first_line(s: &str) -> String {
    let line = s.lines().next().unwrap_or("");
    if line.chars().count() > 60 {
        format!("{}…", line.chars().take(60).collect::<String>())
    } else {
        line.to_string()
    }
}

fn print_next(schedule: &camoufox_automation::schedule::Schedule, n: usize) {
    let next = schedule.upcoming(Timestamp::now(), n);
    if next.is_empty() {
        println!("{}: no upcoming runs", schedule.describe());
    }
    for t in next {
        println!("{}", local(t));
    }
}

fn is_file(target: &str) -> bool {
    target.ends_with(".rhai") || Path::new(target).is_file()
}

fn read_script(path: &Path) -> Result<String> {
    std::fs::read_to_string(path)
        .map_err(|e| CamoufoxError::Automation(format!("{}: {e}", path.display())))
}

fn local(t: Timestamp) -> String {
    t.to_zoned_datetime(TimeZone::system())
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn when(t: Option<Timestamp>) -> String {
    t.map(local).unwrap_or_else(|| "-".into())
}

fn prompt(label: &str) -> Result<String> {
    eprint!("{label}");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let value = line.trim_end_matches(['\r', '\n']).to_string();
    if value.is_empty() {
        return Err(CamoufoxError::Automation("empty value".into()));
    }
    Ok(value)
}

fn service_spec(flags: &ServeFlags, store: Option<&str>) -> Result<os_service::ServiceSpec> {
    let mut args = vec!["auto".to_string()];
    if let Some(store) = store {
        args.push("--store".into());
        args.push(store.into());
    }
    args.push("serve".into());
    if let Some(dir) = &flags.watch {
        args.push("--watch".into());
        args.push(os_service::absolute(dir).to_string_lossy().into_owned());
    }
    args.push("--concurrency".into());
    args.push(flags.concurrency.to_string());
    let env = [
        "CAMOUFOX_AUTOMATION_DIR",
        "CAMOUFOX_AUTOMATION_STORE",
        "CAMOUFOX_AUTOMATION_KEY",
        "CAMOUFOX_INSTALL_DIR",
    ]
    .into_iter()
    .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
    .collect();
    Ok(os_service::ServiceSpec {
        exe: std::env::current_exe()?,
        args,
        env,
        log_file: camoufox_automation::store::data_dir().join("daemon.log"),
    })
}

/// Runs a service-manager command; prints it when it fails.
fn system(program: &str, args: &[&str]) -> bool {
    match std::process::Command::new(program).args(args).status() {
        Ok(s) if s.success() => true,
        Ok(s) => {
            eprintln!("`{program} {}` exited with {s}", args.join(" "));
            false
        }
        Err(e) => {
            eprintln!("could not run `{program}`: {e}");
            false
        }
    }
}

fn service_command(action: ServiceAction, store: Option<&str>) -> Result<()> {
    match action {
        ServiceAction::Print { flags } => {
            let spec = service_spec(&flags, store)?;
            if let Some(path) = os_service::unit_path() {
                println!("# {}", path.display());
            }
            print!("{}", os_service::render(&spec));
            if cfg!(windows) {
                println!();
            }
        }
        ServiceAction::Install { flags, no_start } => {
            let spec = service_spec(&flags, store)?;
            if cfg!(windows) {
                let args = os_service::schtasks_create_args(&spec);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                if no_start {
                    println!("schtasks {}", args.join(" "));
                    return Ok(());
                }
                if !system("schtasks", &args) {
                    return Err(CamoufoxError::Automation(
                        "could not create the scheduled task".into(),
                    ));
                }
                system("schtasks", &["/Run", "/TN", os_service::NAME]);
                println!(
                    "installed: task '{}' starts `camoufox auto serve` at logon",
                    os_service::NAME
                );
                println!("remove it with `camoufox auto service uninstall`");
                return Ok(());
            }
            let path = os_service::unit_path()
                .ok_or_else(|| CamoufoxError::Automation("no home directory".into()))?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::create_dir_all(camoufox_automation::store::data_dir())?;
            std::fs::write(&path, os_service::render(&spec))?;
            println!("wrote {}", path.display());
            let path_str = path.to_string_lossy().into_owned();
            if cfg!(target_os = "macos") {
                if no_start {
                    println!("start it with: launchctl load -w {path_str}");
                } else {
                    system("launchctl", &["unload", &path_str]);
                    if system("launchctl", &["load", "-w", &path_str]) {
                        println!("started; log: {}", spec.log_file.display());
                    }
                }
            } else if no_start {
                println!(
                    "start it with: systemctl --user enable --now {}",
                    os_service::NAME
                );
            } else {
                let ok = system("systemctl", &["--user", "daemon-reload"])
                    && system(
                        "systemctl",
                        &["--user", "enable", "--now", os_service::NAME],
                    );
                if ok {
                    println!(
                        "started; follow it with: journalctl --user -u {} -f",
                        os_service::NAME
                    );
                    println!("to keep it running after you log out: loginctl enable-linger $USER");
                } else {
                    println!(
                        "start it by hand with: systemctl --user daemon-reload && systemctl --user enable --now {}",
                        os_service::NAME
                    );
                }
            }
        }
        ServiceAction::Uninstall => {
            if cfg!(windows) {
                system("schtasks", &["/End", "/TN", os_service::NAME]);
                system("schtasks", &["/Delete", "/F", "/TN", os_service::NAME]);
                println!("removed task '{}'", os_service::NAME);
                return Ok(());
            }
            let Some(path) = os_service::unit_path() else {
                return Ok(());
            };
            let path_str = path.to_string_lossy().into_owned();
            if cfg!(target_os = "macos") {
                system("launchctl", &["unload", "-w", &path_str]);
            } else {
                system(
                    "systemctl",
                    &["--user", "disable", "--now", os_service::NAME],
                );
            }
            match std::fs::remove_file(&path) {
                Ok(()) => println!("removed {}", path.display()),
                Err(_) => println!("no service file at {}", path.display()),
            }
            if !cfg!(target_os = "macos") {
                system("systemctl", &["--user", "daemon-reload"]);
            }
        }
    }
    Ok(())
}
