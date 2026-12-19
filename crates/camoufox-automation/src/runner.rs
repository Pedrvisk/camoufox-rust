//! Executes one run of an automation and records everything about it.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use camoufox::builder::{HeadlessMode, LaunchOptions, ProxyConfig};
use camoufox_core::error::Result;
use camoufox_core::os::SupportedOs;
use jiff::Timestamp;

use crate::config::AutomationConfig;
use crate::model::{new_run_id, AutomationRecord, EventKind, Level, Run, RunStatus, Trigger};
use crate::script::driver::{BrowserDriver, JugglerBrowserDriver};
use crate::script::{self, EventCallback, ScriptContext};
use crate::service::AutomationService;
use crate::store;

/// Builds the browser driver for a run (swap it in tests).
pub type DriverFactory = Arc<
    dyn Fn(
            &AutomationConfig,
            &RunOptions,
        ) -> futures_util::future::BoxFuture<'static, Result<Arc<dyn BrowserDriver>>>
        + Send
        + Sync,
>;

/// How to run.
#[derive(Clone)]
pub struct RunOptions {
    /// Why it runs.
    pub trigger: Trigger,
    /// 1 for the first attempt.
    pub attempt: u32,
    /// Slot it was scheduled for.
    pub scheduled_for: Option<Timestamp>,
    /// Force a visible (`Some(false)`) or headless browser.
    pub headless: Option<bool>,
    /// Extra / replaced `vars`.
    pub vars: std::collections::BTreeMap<String, serde_json::Value>,
    /// Live event callback.
    pub on_event: Option<EventCallback>,
    /// Run the script without sending anything: `http_request` and the
    /// webhooks record what they would send, `state_set` lasts for the run
    /// only and the automation's last-run fields are left alone.
    pub dry_run: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            trigger: Trigger::Manual,
            attempt: 1,
            scheduled_for: None,
            headless: None,
            vars: Default::default(),
            on_event: None,
            dry_run: false,
        }
    }
}

/// Launch options for a run, from its `config()`.
pub async fn launch_options(
    config: &AutomationConfig,
    headless: Option<bool>,
) -> Result<LaunchOptions> {
    let mut options = LaunchOptions {
        headless: if headless.unwrap_or(config.headless()) {
            HeadlessMode::On
        } else {
            HeadlessMode::Off
        },
        ..Default::default()
    };
    if let Some(os) = &config.os {
        options.os = vec![match os.as_str() {
            "windows" => SupportedOs::Windows,
            "macos" => SupportedOs::Macos,
            _ => SupportedOs::Linux,
        }];
    }
    if let Some(proxy) = &config.proxy {
        options.proxy = Some(ProxyConfig::parse(proxy)?);
    }
    if config.solve_cloudflare {
        options.humanize = Some(None);
        options.disable_coop = true;
    }
    if let Some(id) = &config.persona {
        let spec = config.store.clone().unwrap_or_else(|| "file".into());
        let store = camoufox_store::PersonaStore::new(camoufox_store::open(&spec).await?);
        options.persona = Some(store.require(id).await?);
    }
    Ok(options)
}

/// The default factory: Camoufox through Juggler, launched on first page.
pub fn juggler_factory() -> DriverFactory {
    Arc::new(|config, opts| {
        let config = config.clone();
        let headless = opts.headless;
        Box::pin(async move {
            let options = launch_options(&config, headless).await?;
            Ok(Arc::new(JugglerBrowserDriver::new(
                tokio::runtime::Handle::current(),
                options,
            )) as Arc<dyn BrowserDriver>)
        })
    })
}

/// Runs `automation` once and returns the finished run.
pub async fn execute(
    svc: &AutomationService,
    automation: &AutomationRecord,
    opts: RunOptions,
) -> Result<Run> {
    let now = Timestamp::now();
    let mut run = Run {
        id: new_run_id(&automation.id, now),
        automation_id: automation.id.clone(),
        version: automation.version,
        trigger: opts.trigger,
        status: RunStatus::Running,
        attempt: opts.attempt,
        scheduled_for: opts.scheduled_for,
        created_at: now,
        started_at: Some(now),
        finished_at: None,
        persona_id: automation.config.persona.clone(),
        error: None,
        outputs: Default::default(),
        result: None,
        pinned: false,
    };
    let store = svc.store.clone();
    store.save_run(&run).await?;

    let ctx = Arc::new(
        ScriptContext::new(
            run.id.clone(),
            automation.id.clone(),
            tokio::runtime::Handle::current(),
            store.clone(),
            svc.secrets.clone(),
            store::artifacts_dir(),
            opts.on_event.clone(),
        )
        .with_dry_run(opts.dry_run),
    );
    ctx.record(
        EventKind::System,
        Level::Info,
        &format!(
            "{} ({}, attempt {}, v{})",
            if opts.dry_run {
                "dry run started: HTTP calls and webhooks are not sent"
            } else {
                "run started"
            },
            opts.trigger.as_str(),
            opts.attempt,
            automation.version
        ),
        None,
        None,
    )
    .await;

    let config = &automation.config;
    let timeout = config.timeout();
    let outcome = match (svc.driver_factory)(config, &opts).await {
        Err(e) => Err((RunStatus::Failed, e.to_string())),
        Ok(driver) => {
            let mut vars = config.vars.clone();
            vars.extend(opts.vars.clone());
            let vars = script::vars_map(&vars);
            let script_text = automation.script.clone();
            let max_ops = config.max_operations.unwrap_or(0);
            let task_ctx = ctx.clone();
            let task_driver = driver.clone();
            let task = tokio::task::spawn_blocking(move || {
                let (engine, scope) = script::build_engine(task_ctx, task_driver, max_ops);
                script::run_script(&engine, scope, &script_text, vars)
            });
            let result = match tokio::time::timeout(timeout, task).await {
                Ok(Ok(Ok(outcome))) => Ok(outcome.result),
                Ok(Ok(Err(e))) => Err((
                    if e == "cancelled" {
                        RunStatus::Cancelled
                    } else {
                        RunStatus::Failed
                    },
                    e,
                )),
                Ok(Err(join)) => {
                    Err((RunStatus::Failed, format!("script thread panicked: {join}")))
                }
                Err(_) => {
                    // Stop the script and the browser it may be waiting on.
                    ctx.cancel_flag().store(true, Ordering::SeqCst);
                    Err((
                        RunStatus::TimedOut,
                        format!(
                            "timed out after {}",
                            crate::duration::format_duration(timeout)
                        ),
                    ))
                }
            };
            if let Some(persona) = driver.persona_id() {
                run.persona_id = Some(persona);
            }
            // Error screenshot, then close the browser (blocking calls).
            let failed = result.is_err();
            let shot = config.screenshot_on_error() && failed;
            let close_ctx = ctx.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if shot {
                    if let Some(page) = driver.last_page() {
                        close_ctx.screenshot_blocking(&page, "error");
                    }
                }
                driver.close();
            })
            .await;
            result
        }
    };

    let end = Timestamp::now();
    run.finished_at = Some(end);
    run.outputs = ctx.outputs();
    let secs = (end - now).as_secs_f64();
    match outcome {
        Ok(result) => {
            run.status = RunStatus::Succeeded;
            run.result = result;
            ctx.record(
                EventKind::System,
                Level::Info,
                &format!("run succeeded in {secs:.1}s"),
                None,
                None,
            )
            .await;
        }
        Err((status, message)) => {
            let message = ctx.redact(&message);
            run.status = status;
            run.error = Some(message.clone());
            ctx.record(
                EventKind::System,
                Level::Error,
                &format!("run {} after {secs:.1}s: {message}", status.as_str()),
                None,
                None,
            )
            .await;
        }
    }
    store.save_run(&run).await?;

    // Webhooks (after the run is saved, so its id can be looked up).
    let will_retry = matches!(
        opts.trigger,
        Trigger::Schedule | Trigger::Retry | Trigger::CatchUp
    ) && matches!(run.status, RunStatus::Failed | RunStatus::TimedOut)
        && opts.attempt <= config.retries;
    let hooks = crate::webhook::hooks_for(automation, &run, automation.last_status, will_retry);
    if !hooks.is_empty() {
        let events = store.list_events(&run.id, 0).await.unwrap_or_default();
        let client = reqwest::Client::new();
        for (event, hook) in hooks {
            let body = crate::webhook::payload(event, automation, &run, &events);
            let key = match &hook.hmac_secret {
                Some(name) => match svc.get_secret(name).await {
                    Ok(Some(v)) => Some(v),
                    _ => {
                        ctx.record(
                            EventKind::System,
                            Level::Warn,
                            &format!(
                                "{} webhook: secret '{name}' not found, sent unsigned",
                                event.as_str()
                            ),
                            None,
                            None,
                        )
                        .await;
                        None
                    }
                },
                None => None,
            };
            let url = ctx.redact(&hook.webhook);
            if opts.dry_run {
                ctx.record(
                    EventKind::System,
                    Level::Info,
                    &format!(
                        "dry run: would send {} webhook to {url}{}",
                        event.as_str(),
                        if key.is_some() { " (signed)" } else { "" }
                    ),
                    None,
                    Some(ctx.redact_json(body.clone())),
                )
                .await;
                continue;
            }
            let started = std::time::Instant::now();
            let result =
                crate::webhook::deliver(&client, &hook.webhook, &body, key.as_deref()).await;
            let (level, message) = match result {
                Ok(status) => (
                    Level::Info,
                    format!("{} webhook sent to {url} ({status})", event.as_str()),
                ),
                Err(e) => (
                    Level::Warn,
                    format!(
                        "{} webhook to {url} failed: {}",
                        event.as_str(),
                        ctx.redact(&e)
                    ),
                ),
            };
            ctx.record(
                EventKind::System,
                level,
                &message,
                Some(started.elapsed()),
                None,
            )
            .await;
        }
    }

    // Keep the automation's last-run fields current (a dry run does not
    // count: it must not change what the next real run's webhooks see).
    if opts.dry_run {
        return Ok(run);
    }
    if let Some(mut record) = store.get_automation(&automation.id).await? {
        record.last_run_at = Some(now);
        record.last_end_at = Some(end);
        record.last_status = Some(run.status);
        store.save_automation(&record).await?;
    }
    Ok(run)
}

/// Runs a script that is not stored (`camoufox auto run file.rhai`
/// without `add`): it is added first so the run has a home.
pub async fn ensure_registered(
    svc: &AutomationService,
    path: &std::path::Path,
) -> Result<AutomationRecord> {
    let (record, _) = svc.add_file(path).await?;
    Ok(record)
}
