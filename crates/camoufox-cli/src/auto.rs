//! `camoufox auto …`: scheduled automations written in Rhai (needs the
//! `automation` feature).

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use camoufox_automation::{AddOutcome, AutomationService};
use camoufox_core::error::{CamoufoxError, Result};
use chrono::{DateTime, Local, Utc};
use clap::{Args, Subcommand};

#[derive(Args)]
pub struct AutoArgs {
    /// Automation store (sqlite[:<path>], memory). Default:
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
    /// Manage secrets read by scripts with secret("name").
    Secret {
        #[command(subcommand)]
        action: SecretAction,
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

fn print_next(schedule: &camoufox_automation::schedule::Schedule, n: usize) {
    let next = schedule.upcoming(Utc::now(), n);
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

fn local(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn when(t: Option<DateTime<Utc>>) -> String {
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
