//! The Rhai engine scripts run in, and the API they see.
//!
//! In scope: `browser` (opens pages, launching Camoufox on first use) and
//! `vars` (the `config()` vars). Functions: `config`, `log`, `warn`,
//! `emit`, `fail`, `sleep`, `human_sleep`, `secret`, `state_get`,
//! `state_set`, `now`, `now_ms`, `run_id`, `dry_run`, `totp`, `http_request`. Pages and
//! locators expose the browser actions (`page.navigate(url)`,
//! `page.locator(sel).click()`, …). See the crate README for the list.
//!
//! Every action is written to the run's timeline with its duration;
//! secret values read with `secret()` are masked everywhere.

pub mod driver;
mod http;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use rhai::{Dynamic, Engine, EvalAltResult, Map, Scope, INT};
use tokio::runtime::Handle;

use crate::model::{Artifact, EventKind, Level, RunEvent};
use crate::secrets::SecretBox;
use crate::store::AutomationStore;
use driver::{BrowserDriver, PageDriver, Target};

type RhaiResult<T> = std::result::Result<T, Box<EvalAltResult>>;

/// Called for every event as it is recorded (live output in the CLI).
pub type EventCallback = Arc<dyn Fn(&RunEvent) + Send + Sync>;

/// Everything a running script reports to.
pub struct ScriptContext {
    /// The run.
    pub run_id: String,
    /// The automation.
    pub automation_id: String,
    handle: Handle,
    store: Arc<dyn AutomationStore>,
    secrets: SecretBox,
    artifacts_dir: PathBuf,
    seq: AtomicU32,
    redactions: Mutex<Vec<String>>,
    outputs: Mutex<serde_json::Map<String, serde_json::Value>>,
    artifacts: Mutex<Vec<Artifact>>,
    http: reqwest::Client,
    cancel: Arc<AtomicBool>,
    on_event: Option<EventCallback>,
    dry_run: bool,
    /// `state_set` values of a dry run, kept for the run only.
    dry_state: Mutex<std::collections::HashMap<String, Option<serde_json::Value>>>,
}

impl ScriptContext {
    /// A context writing to `store`; artifacts go to
    /// `<artifacts_root>/<run_id>/`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        run_id: String,
        automation_id: String,
        handle: Handle,
        store: Arc<dyn AutomationStore>,
        secrets: SecretBox,
        artifacts_root: PathBuf,
        on_event: Option<EventCallback>,
    ) -> Self {
        let artifacts_dir = artifacts_root.join(&run_id);
        Self {
            run_id,
            automation_id,
            handle,
            store,
            secrets,
            artifacts_dir,
            seq: AtomicU32::new(0),
            redactions: Mutex::new(Vec::new()),
            outputs: Mutex::new(Default::default()),
            artifacts: Mutex::new(Vec::new()),
            http: reqwest::Client::builder()
                .user_agent(concat!("camoufox-automation/", env!("CARGO_PKG_VERSION")))
                .build()
                .unwrap_or_default(),
            cancel: Arc::new(AtomicBool::new(false)),
            on_event,
            dry_run: false,
            dry_state: Mutex::new(Default::default()),
        }
    }

    /// In a dry run `http_request` records what it would send instead of
    /// sending it.
    pub fn with_dry_run(mut self, dry_run: bool) -> Self {
        self.dry_run = dry_run;
        self
    }

    /// Whether this is a dry run.
    pub fn is_dry_run(&self) -> bool {
        self.dry_run
    }

    /// Flag that stops the script at its next operation.
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    /// Values sent with `emit`.
    pub fn outputs(&self) -> serde_json::Map<String, serde_json::Value> {
        self.outputs.lock().unwrap().clone()
    }

    /// Files saved so far.
    pub fn artifacts(&self) -> Vec<Artifact> {
        self.artifacts.lock().unwrap().clone()
    }

    /// Masks every secret value read by the script.
    pub fn redact(&self, text: &str) -> String {
        let secrets = self.redactions.lock().unwrap();
        let mut out = text.to_string();
        for s in secrets.iter() {
            if !s.is_empty() {
                out = out.replace(s.as_str(), "***");
            }
        }
        out
    }

    pub(crate) fn redact_json(&self, value: serde_json::Value) -> serde_json::Value {
        if self.redactions.lock().unwrap().is_empty() {
            return value;
        }
        let text = self.redact(&value.to_string());
        serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text))
    }

    fn make_event(
        &self,
        kind: EventKind,
        level: Level,
        message: &str,
        duration: Option<Duration>,
        data: Option<serde_json::Value>,
    ) -> RunEvent {
        RunEvent {
            seq: self.seq.fetch_add(1, Ordering::SeqCst) + 1,
            at: Timestamp::now(),
            kind,
            level,
            message: self.redact(message),
            duration_ms: duration.map(|d| d.as_millis() as u64),
            data: data.map(|d| self.redact_json(d)),
        }
    }

    /// Records an event from async code.
    pub async fn record(
        &self,
        kind: EventKind,
        level: Level,
        message: &str,
        duration: Option<Duration>,
        data: Option<serde_json::Value>,
    ) {
        let event = self.make_event(kind, level, message, duration, data);
        if let Err(e) = self.store.add_event(&self.run_id, &event).await {
            tracing::warn!("could not save run event: {e}");
        }
        if let Some(cb) = &self.on_event {
            cb(&event);
        }
    }

    /// Records an event from the script thread.
    fn record_blocking(
        &self,
        kind: EventKind,
        level: Level,
        message: &str,
        duration: Option<Duration>,
        data: Option<serde_json::Value>,
    ) {
        self.handle
            .block_on(self.record(kind, level, message, duration, data));
    }

    /// Saves a file produced by the run.
    fn save_artifact(&self, kind: &str, name: &str, path: PathBuf) {
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let artifact = Artifact {
            id: format!(
                "{}-{}",
                self.run_id,
                self.artifacts.lock().unwrap().len() + 1
            ),
            run_id: self.run_id.clone(),
            kind: kind.into(),
            name: name.into(),
            path: path.display().to_string(),
            bytes,
            created_at: Timestamp::now(),
        };
        if let Err(e) = self.handle.block_on(self.store.add_artifact(&artifact)) {
            tracing::warn!("could not save artifact record: {e}");
        }
        self.artifacts.lock().unwrap().push(artifact);
    }

    /// Path for a new artifact (`<dir>/<name>.<ext>`, made unique).
    pub fn artifact_path(&self, name: &str, ext: &str) -> PathBuf {
        let _ = std::fs::create_dir_all(&self.artifacts_dir);
        let clean: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(60)
            .collect();
        let clean = if clean.is_empty() {
            "file".to_string()
        } else {
            clean
        };
        let mut path = self.artifacts_dir.join(format!("{clean}.{ext}"));
        let mut i = 2;
        while path.exists() {
            path = self.artifacts_dir.join(format!("{clean}-{i}.{ext}"));
            i += 1;
        }
        path
    }

    /// A file for upload: `"@name"` is a file this run saved under that
    /// name (screenshot, download…), anything else is a path.
    pub fn resolve_file(&self, name: &str) -> PathBuf {
        match name.strip_prefix('@') {
            Some(reference) => self
                .artifacts()
                .into_iter()
                .rev()
                .find(|a| a.name == reference)
                .map(|a| PathBuf::from(a.path))
                .unwrap_or_else(|| PathBuf::from(reference)),
            None => PathBuf::from(name),
        }
    }

    /// Takes an error screenshot of `page` (from async code).
    pub fn screenshot_blocking(&self, page: &Arc<dyn PageDriver>, name: &str) -> Option<String> {
        let path = self.artifact_path(name, "png");
        match page.screenshot(&path) {
            Ok(()) => {
                self.save_artifact("screenshot", name, path.clone());
                Some(path.display().to_string())
            }
            Err(e) => {
                tracing::debug!("error screenshot failed: {e}");
                None
            }
        }
    }

    fn sleep(&self, d: Duration) -> RhaiResult<()> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            std::thread::sleep((end - Instant::now()).min(Duration::from_millis(100)));
        }
        Ok(())
    }
}

/// `browser` in scripts.
#[derive(Clone)]
pub struct Browser {
    driver: Arc<dyn BrowserDriver>,
}

/// A tab.
#[derive(Clone)]
pub struct Page {
    inner: Arc<dyn PageDriver>,
}

/// An iframe of a page.
#[derive(Clone)]
pub struct Frame {
    inner: Arc<dyn PageDriver>,
    id: String,
}

/// An element query on a page.
#[derive(Clone)]
pub struct Locator {
    page: Arc<dyn PageDriver>,
    target: Target,
}

/// Runs `f` as a timeline step named `label`.
fn step<T>(
    ctx: &ScriptContext,
    label: String,
    f: impl FnOnce() -> driver::DriverResult<T>,
) -> RhaiResult<T> {
    if ctx.cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    let start = Instant::now();
    match f() {
        Ok(v) => {
            ctx.record_blocking(
                EventKind::Step,
                Level::Info,
                &label,
                Some(start.elapsed()),
                None,
            );
            Ok(v)
        }
        Err(e) => {
            let msg = format!("{label}: {e}");
            ctx.record_blocking(
                EventKind::Step,
                Level::Error,
                &msg,
                Some(start.elapsed()),
                None,
            );
            Err(ctx.redact(&msg).into())
        }
    }
}

fn json_to_dynamic(value: &serde_json::Value) -> Dynamic {
    rhai::serde::to_dynamic(value).unwrap_or(Dynamic::UNIT)
}

/// Rhai value → JSON (`()` → null).
pub fn dynamic_to_json(value: &Dynamic) -> serde_json::Value {
    if value.is_unit() {
        return serde_json::Value::Null;
    }
    rhai::serde::from_dynamic(value)
        .unwrap_or_else(|_| serde_json::Value::String(value.to_string()))
}

fn text_of(value: &Dynamic) -> String {
    if value.is_string() {
        value.clone().into_string().unwrap_or_default()
    } else {
        dynamic_to_json(value).to_string()
    }
}

fn ms(v: INT) -> Duration {
    Duration::from_millis(v.max(0) as u64)
}

/// Builds the engine for one run.
pub fn build_engine(
    ctx: Arc<ScriptContext>,
    browser: Arc<dyn BrowserDriver>,
    max_operations: u64,
) -> (Engine, Scope<'static>) {
    let mut engine = Engine::new();
    if max_operations > 0 {
        engine.set_max_operations(max_operations);
    }
    engine.set_max_string_size(64 * 1024 * 1024);
    let cancel = ctx.cancel.clone();
    engine.on_progress(move |_| {
        cancel
            .load(Ordering::Relaxed)
            .then(|| Dynamic::from("cancelled"))
    });
    {
        let c = ctx.clone();
        engine.on_print(move |s| c.record_blocking(EventKind::Log, Level::Info, s, None, None));
    }
    engine.on_debug(|_, _, _| {});

    register_globals(&mut engine, &ctx);
    register_browser(&mut engine, &ctx);
    http::register(&mut engine, &ctx);

    let mut scope = Scope::new();
    scope.push_constant("browser", Browser { driver: browser });
    (engine, scope)
}

fn register_globals(engine: &mut Engine, ctx: &Arc<ScriptContext>) {
    engine.register_fn("config", |_: Map| {});

    let c = ctx.clone();
    engine.register_fn("dry_run", move || c.dry_run);

    let c = ctx.clone();
    engine.register_fn("log", move |v: Dynamic| {
        c.record_blocking(EventKind::Log, Level::Info, &text_of(&v), None, None)
    });
    let c = ctx.clone();
    engine.register_fn("warn", move |v: Dynamic| {
        c.record_blocking(EventKind::Log, Level::Warn, &text_of(&v), None, None)
    });
    let c = ctx.clone();
    engine.register_fn("emit", move |key: &str, v: Dynamic| {
        let json = c.redact_json(dynamic_to_json(&v));
        c.record_blocking(
            EventKind::Log,
            Level::Info,
            &format!("emit {key} = {json}"),
            None,
            None,
        );
        c.outputs.lock().unwrap().insert(key.to_string(), json);
    });
    let c = ctx.clone();
    engine.register_fn("fail", move |msg: Dynamic| -> RhaiResult<()> {
        Err(c.redact(&text_of(&msg)).into())
    });
    let c = ctx.clone();
    engine.register_fn("sleep", move |v: INT| c.sleep(ms(v)));
    let c = ctx.clone();
    engine.register_fn("human_sleep", move |min: INT, max: INT| {
        use rand::Rng;
        let (lo, hi) = (min.max(0), max.max(min).max(0));
        let v = rand::thread_rng().gen_range(lo..=hi);
        c.sleep(ms(v))
    });
    let c = ctx.clone();
    engine.register_fn("secret", move |name: &str| -> RhaiResult<String> {
        let value = c
            .handle
            .block_on(crate::secrets::get_secret(
                c.store.as_ref(),
                &c.secrets,
                name,
            ))
            .map_err(|e| -> Box<EvalAltResult> { e.to_string().into() })?;
        let value = value.ok_or_else(|| -> Box<EvalAltResult> {
            format!("secret '{name}' is not set (camoufox auto secret set {name})").into()
        })?;
        if value.len() >= 3 {
            c.redactions.lock().unwrap().push(value.clone());
        }
        Ok(value)
    });
    let c = ctx.clone();
    engine.register_fn("state_get", move |key: &str| -> RhaiResult<Dynamic> {
        if let Some(v) = c.dry_state.lock().unwrap().get(key) {
            return Ok(v.as_ref().map(json_to_dynamic).unwrap_or(Dynamic::UNIT));
        }
        let v = c
            .handle
            .block_on(c.store.get_state(&c.automation_id, key))
            .map_err(|e| -> Box<EvalAltResult> { e.to_string().into() })?;
        Ok(v.as_ref().map(json_to_dynamic).unwrap_or(Dynamic::UNIT))
    });
    let c = ctx.clone();
    engine.register_fn(
        "state_set",
        move |key: &str, v: Dynamic| -> RhaiResult<()> {
            let json = dynamic_to_json(&v);
            let value = (!json.is_null()).then_some(json);
            if c.dry_run {
                c.record_blocking(
                    EventKind::Log,
                    Level::Info,
                    &format!("dry run: state '{key}' kept for this run only"),
                    None,
                    None,
                );
                c.dry_state.lock().unwrap().insert(key.to_string(), value);
                return Ok(());
            }
            c.handle
                .block_on(c.store.set_state(&c.automation_id, key, value.as_ref()))
                .map_err(|e| e.to_string().into())
        },
    );
    engine.register_fn("now", || {
        Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
    });
    engine.register_fn("now_ms", || Timestamp::now().as_millisecond());
    let c = ctx.clone();
    engine.register_fn("run_id", move || c.run_id.clone());
    engine.register_fn("totp", |seed: &str| -> RhaiResult<String> {
        crate::totp::totp(seed, 6, 30).map_err(|e| format!("totp: {e}").into())
    });
    engine.register_fn(
        "totp",
        |seed: &str, digits: INT, period: INT| -> RhaiResult<String> {
            crate::totp::totp(seed, digits.clamp(0, 99) as u32, period.max(0) as u64)
                .map_err(|e| format!("totp: {e}").into())
        },
    );
}

fn register_browser(engine: &mut Engine, ctx: &Arc<ScriptContext>) {
    engine.register_type_with_name::<Browser>("Browser");
    engine.register_type_with_name::<Page>("Page");
    engine.register_type_with_name::<Locator>("Locator");
    engine.register_type_with_name::<Frame>("Frame");

    let c = ctx.clone();
    engine.register_fn("new_page", move |b: &mut Browser| -> RhaiResult<Page> {
        let driver = b.driver.clone();
        step(&c, "new page".into(), || driver.new_page()).map(|inner| Page { inner })
    });

    // Page actions.
    let c = ctx.clone();
    engine.register_fn("navigate", move |p: &mut Page, url: &str| {
        step(&c, format!("navigate {url}"), || {
            p.inner.navigate(url, None)
        })
    });
    let c = ctx.clone();
    engine.register_fn(
        "navigate",
        move |p: &mut Page, url: &str, timeout_ms: INT| {
            step(&c, format!("navigate {url}"), || {
                p.inner.navigate(url, Some(ms(timeout_ms)))
            })
        },
    );
    let c = ctx.clone();
    engine.register_fn("reload", move |p: &mut Page| {
        step(&c, "reload".into(), || p.inner.reload())
    });
    engine.register_fn("url", |p: &mut Page| p.inner.url());
    let c = ctx.clone();
    engine.register_fn("content", move |p: &mut Page| {
        step(&c, "content".into(), || p.inner.content())
    });
    let c = ctx.clone();
    engine.register_fn(
        "evaluate",
        move |p: &mut Page, js: &str| -> RhaiResult<Dynamic> {
            step(&c, "evaluate".into(), || p.inner.evaluate(js)).map(|v| json_to_dynamic(&v))
        },
    );
    let c = ctx.clone();
    engine.register_fn("press", move |p: &mut Page, key: &str| {
        step(&c, format!("press {key}"), || p.inner.press(key))
    });
    let c = ctx.clone();
    engine.register_fn("type_text", move |p: &mut Page, text: &str| {
        step(&c, "type text".into(), || p.inner.type_text(text))
    });
    let c = ctx.clone();
    engine.register_fn("set_viewport_size", move |p: &mut Page, w: INT, h: INT| {
        step(&c, format!("viewport {w}x{h}"), || {
            p.inner.set_viewport_size(w.max(1) as u32, h.max(1) as u32)
        })
    });
    let c = ctx.clone();
    engine.register_fn("cookies", move |p: &mut Page| -> RhaiResult<Dynamic> {
        step(&c, "cookies".into(), || p.inner.cookies()).map(|v| json_to_dynamic(&v))
    });
    let c = ctx.clone();
    engine.register_fn("solve_cloudflare", move |p: &mut Page| {
        step(&c, "solve cloudflare".into(), || {
            p.inner.solve_cloudflare(Duration::from_secs(30))
        })
    });
    let c = ctx.clone();
    engine.register_fn("solve_cloudflare", move |p: &mut Page, secs: INT| {
        step(&c, "solve cloudflare".into(), || {
            p.inner
                .solve_cloudflare(Duration::from_secs(secs.max(1) as u64))
        })
    });
    let c = ctx.clone();
    engine.register_fn("close", move |p: &mut Page| {
        step(&c, "close page".into(), || p.inner.close())
    });
    let c = ctx.clone();
    engine.register_fn(
        "screenshot",
        move |p: &mut Page, name: &str| -> RhaiResult<String> {
            let path = c.artifact_path(name, "png");
            step(&c, format!("screenshot {name}"), || {
                p.inner.screenshot(&path)
            })?;
            c.save_artifact("screenshot", name, path.clone());
            Ok(path.display().to_string())
        },
    );
    let c = ctx.clone();
    engine.register_fn(
        "save_html",
        move |p: &mut Page, name: &str| -> RhaiResult<String> {
            let path = c.artifact_path(name, "html");
            step(&c, format!("save html {name}"), || {
                let html = p.inner.content()?;
                std::fs::write(&path, html).map_err(|e| e.to_string())
            })?;
            c.save_artifact("html", name, path.clone());
            Ok(path.display().to_string())
        },
    );
    // Element lookup, on pages and on frames.
    macro_rules! lookup {
        ($ty:ty, $frame:expr) => {{
            let c = ctx.clone();
            engine.register_fn(
                "wait_for_selector",
                move |p: &mut $ty, sel: &str| -> RhaiResult<Locator> {
                    let mut target = Target::new(sel);
                    target.frame = $frame(&*p);
                    wait_visible(&c, &p.inner, target)
                },
            );
            let c = ctx.clone();
            engine.register_fn(
                "wait_for_selector",
                move |p: &mut $ty, sel: &str, timeout_ms: INT| -> RhaiResult<Locator> {
                    let mut target = Target::new(sel);
                    target.frame = $frame(&*p);
                    target.timeout = Some(ms(timeout_ms));
                    wait_visible(&c, &p.inner, target)
                },
            );
            engine.register_fn("locator", |p: &mut $ty, sel: &str| {
                let mut target = Target::new(sel);
                target.frame = $frame(&*p);
                Locator {
                    page: p.inner.clone(),
                    target,
                }
            });
            let c = ctx.clone();
            engine.register_fn(
                "frame",
                move |p: &mut $ty, sel: &str| -> RhaiResult<Frame> {
                    let parent: Option<String> = $frame(&*p);
                    let id = step(&c, format!("frame {sel}"), || {
                        p.inner
                            .frame_for_element(parent.as_deref(), sel)?
                            .ok_or_else(|| format!("no iframe with a document matches '{sel}'"))
                    })?;
                    Ok(Frame {
                        inner: p.inner.clone(),
                        id,
                    })
                },
            );
        }};
    }
    lookup!(Page, |_: &Page| None::<String>);
    lookup!(Frame, |f: &Frame| Some(f.id.clone()));

    // Network, tabs and frames.
    let c = ctx.clone();
    engine.register_fn("wait_for_network_idle", move |p: &mut Page| {
        step(&c, "wait for network idle".into(), || {
            p.inner
                .wait_for_network_idle(NETWORK_IDLE, Duration::from_secs(30))
        })
    });
    let c = ctx.clone();
    engine.register_fn(
        "wait_for_network_idle",
        move |p: &mut Page, timeout_ms: INT| {
            step(&c, "wait for network idle".into(), || {
                p.inner.wait_for_network_idle(NETWORK_IDLE, ms(timeout_ms))
            })
        },
    );
    let c = ctx.clone();
    engine.register_fn("bring_to_front", move |p: &mut Page| {
        step(&c, "bring to front".into(), || p.inner.bring_to_front())
    });
    engine.register_fn("is_closed", |p: &mut Page| p.inner.is_closed());
    engine.register_fn("frames", |p: &mut Page| -> rhai::Array {
        p.inner
            .frames()
            .into_iter()
            .skip(1)
            .map(|f| {
                Dynamic::from(Frame {
                    inner: p.inner.clone(),
                    id: f.id,
                })
            })
            .collect()
    });
    let c = ctx.clone();
    engine.register_fn(
        "wait_for_frame",
        move |p: &mut Page, needle: &str| -> RhaiResult<Frame> {
            let id = step(&c, format!("wait for frame {needle}"), || {
                p.inner.wait_for_frame(needle, Duration::from_secs(30))
            })?;
            Ok(Frame {
                inner: p.inner.clone(),
                id,
            })
        },
    );
    let c = ctx.clone();
    engine.register_fn(
        "wait_for_frame",
        move |p: &mut Page, needle: &str, timeout_ms: INT| -> RhaiResult<Frame> {
            let id = step(&c, format!("wait for frame {needle}"), || {
                p.inner.wait_for_frame(needle, ms(timeout_ms))
            })?;
            Ok(Frame {
                inner: p.inner.clone(),
                id,
            })
        },
    );

    // Frame actions.
    engine.register_fn("url", |f: &mut Frame| -> Dynamic {
        f.inner
            .frames()
            .into_iter()
            .find(|x| x.id == f.id)
            .and_then(|x| x.url)
            .map(Dynamic::from)
            .unwrap_or(Dynamic::UNIT)
    });
    let c = ctx.clone();
    engine.register_fn(
        "evaluate",
        move |f: &mut Frame, js: &str| -> RhaiResult<Dynamic> {
            step(&c, "evaluate in frame".into(), || {
                f.inner.frame_evaluate(&f.id, js)
            })
            .map(|v| json_to_dynamic(&v))
        },
    );
    let c = ctx.clone();
    engine.register_fn("content", move |f: &mut Frame| {
        step(&c, "frame content".into(), || f.inner.frame_content(&f.id))
    });

    // Browser: tabs and downloads.
    engine.register_fn("pages", |b: &mut Browser| -> rhai::Array {
        b.driver
            .pages()
            .into_iter()
            .map(|inner| Dynamic::from(Page { inner }))
            .collect()
    });
    let c = ctx.clone();
    engine.register_fn(
        "wait_for_popup",
        move |b: &mut Browser| -> RhaiResult<Page> {
            let driver = b.driver.clone();
            step(&c, "wait for popup".into(), || {
                driver.wait_for_popup(Duration::from_secs(30))
            })
            .map(|inner| Page { inner })
        },
    );
    let c = ctx.clone();
    engine.register_fn(
        "wait_for_popup",
        move |b: &mut Browser, timeout_ms: INT| -> RhaiResult<Page> {
            let driver = b.driver.clone();
            step(&c, "wait for popup".into(), || {
                driver.wait_for_popup(ms(timeout_ms))
            })
            .map(|inner| Page { inner })
        },
    );
    let c = ctx.clone();
    engine.register_fn("wait_for_download", move |b: &mut Browser| {
        wait_for_download(&c, b, Duration::from_secs(60))
    });
    let c = ctx.clone();
    engine.register_fn(
        "wait_for_download",
        move |b: &mut Browser, timeout_ms: INT| wait_for_download(&c, b, ms(timeout_ms)),
    );

    // Locator refinements.
    engine.register_fn("nth", |l: &mut Locator, n: INT| {
        let mut l = l.clone();
        l.target.nth = Some(n);
        l
    });
    engine.register_fn("first", |l: &mut Locator| {
        let mut l = l.clone();
        l.target.nth = Some(0);
        l
    });
    engine.register_fn("last", |l: &mut Locator| {
        let mut l = l.clone();
        l.target.nth = Some(-1);
        l
    });
    engine.register_fn("timeout", |l: &mut Locator, t: INT| {
        let mut l = l.clone();
        l.target.timeout = Some(ms(t));
        l
    });
    engine.register_fn("selector", |l: &mut Locator| l.target.to_string());

    // Locator actions.
    macro_rules! action {
        ($name:literal, $label:literal, |$l:ident| $body:expr) => {{
            let c = ctx.clone();
            engine.register_fn($name, move |$l: &mut Locator| {
                let label = format!(concat!($label, " {}"), $l.target);
                step(&c, label, || $body)
            });
        }};
    }
    action!("click", "click", |l| l.page.click(&l.target));
    action!("dblclick", "double-click", |l| l.page.dblclick(&l.target));
    action!("hover", "hover", |l| l.page.hover(&l.target));
    action!("inner_text", "read text", |l| l.page.inner_text(&l.target));
    action!("input_value", "read value", |l| l
        .page
        .input_value(&l.target));
    action!("is_visible", "is visible", |l| l.page.is_visible(&l.target));
    action!("wait_for", "wait for", |l| l
        .page
        .wait_for(&l.target, "visible"));

    let c = ctx.clone();
    engine.register_fn("count", move |l: &mut Locator| -> RhaiResult<INT> {
        step(&c, format!("count {}", l.target), || {
            l.page.count(&l.target)
        })
        .map(|n| n as INT)
    });
    let c = ctx.clone();
    engine.register_fn(
        "text_content",
        move |l: &mut Locator| -> RhaiResult<Dynamic> {
            step(&c, format!("read text {}", l.target), || {
                l.page.text_content(&l.target)
            })
            .map(|v| v.map(Dynamic::from).unwrap_or(Dynamic::UNIT))
        },
    );
    let c = ctx.clone();
    engine.register_fn(
        "get_attribute",
        move |l: &mut Locator, name: &str| -> RhaiResult<Dynamic> {
            step(&c, format!("read {name} of {}", l.target), || {
                l.page.get_attribute(&l.target, name)
            })
            .map(|v| v.map(Dynamic::from).unwrap_or(Dynamic::UNIT))
        },
    );
    let c = ctx.clone();
    engine.register_fn("fill", move |l: &mut Locator, text: &str| {
        step(&c, format!("fill {}", l.target), || {
            l.page.fill(&l.target, text)
        })
    });
    let c = ctx.clone();
    engine.register_fn("type_text", move |l: &mut Locator, text: &str| {
        step(&c, format!("type into {}", l.target), || {
            l.page.type_into(&l.target, text)
        })
    });
    let c = ctx.clone();
    engine.register_fn("press", move |l: &mut Locator, key: &str| {
        step(&c, format!("press {key} on {}", l.target), || {
            l.page.press_on(&l.target, key)
        })
    });
    let c = ctx.clone();
    engine.register_fn("wait_for", move |l: &mut Locator, state: &str| {
        step(&c, format!("wait for {} {state}", l.target), || {
            l.page.wait_for(&l.target, state)
        })
    });
    let c = ctx.clone();
    engine.register_fn(
        "set_input_files",
        move |l: &mut Locator, files: Dynamic| -> RhaiResult<()> {
            let names: Vec<String> = if files.is_array() {
                files
                    .into_array()
                    .unwrap_or_default()
                    .iter()
                    .map(text_of)
                    .collect()
            } else {
                vec![text_of(&files)]
            };
            if names.is_empty() {
                return Err("set_input_files: no file given".into());
            }
            let paths: Vec<PathBuf> = names.iter().map(|n| c.resolve_file(n)).collect();
            step(
                &c,
                format!("upload {} to {}", names.join(", "), l.target),
                || l.page.set_input_files(&l.target, &paths),
            )
        },
    );
    let c = ctx.clone();
    engine.register_fn(
        "screenshot",
        move |l: &mut Locator, name: &str| -> RhaiResult<String> {
            let path = c.artifact_path(name, "png");
            step(&c, format!("screenshot {name} of {}", l.target), || {
                l.page.screenshot_element(&l.target, &path)
            })?;
            c.save_artifact("screenshot", name, path.clone());
            Ok(path.display().to_string())
        },
    );
}

/// How long the network must stay quiet for `wait_for_network_idle`.
const NETWORK_IDLE: Duration = Duration::from_millis(500);

fn wait_visible(
    ctx: &ScriptContext,
    page: &Arc<dyn PageDriver>,
    target: Target,
) -> RhaiResult<Locator> {
    step(ctx, format!("wait for {target}"), || {
        page.wait_for(&target, "visible")
    })?;
    Ok(Locator {
        page: page.clone(),
        target,
    })
}

/// Waits for a download, moves it into the run's files and describes it.
fn wait_for_download(ctx: &ScriptContext, b: &Browser, timeout: Duration) -> RhaiResult<Map> {
    let driver = b.driver.clone();
    let file = step(ctx, "wait for download".into(), || {
        driver.wait_for_download(timeout)
    })?;
    let suggested = if file.suggested_name.is_empty() {
        file.path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download".into())
    } else {
        file.suggested_name.clone()
    };
    let as_path = std::path::Path::new(&suggested);
    let stem = as_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "download".into());
    let ext = as_path
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "bin".into());
    let dest = ctx.artifact_path(&stem, &ext);
    if std::fs::rename(&file.path, &dest).is_err() {
        std::fs::copy(&file.path, &dest)
            .map_err(|e| format!("could not save download '{suggested}': {e}"))?;
        let _ = std::fs::remove_file(&file.path);
    }
    ctx.save_artifact("download", &stem, dest.clone());
    let bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
    ctx.record_blocking(
        EventKind::Log,
        Level::Info,
        &format!("downloaded {suggested} ({bytes} bytes)"),
        None,
        None,
    );
    let mut map = Map::new();
    map.insert("name".into(), Dynamic::from(suggested));
    map.insert("artifact".into(), Dynamic::from(stem));
    map.insert("path".into(), Dynamic::from(dest.display().to_string()));
    map.insert("url".into(), Dynamic::from(file.url));
    map.insert("bytes".into(), Dynamic::from(bytes as INT));
    Ok(map)
}

/// Outcome of a script run.
pub struct ScriptOutcome {
    /// The script's return value (`None` for `()`).
    pub result: Option<serde_json::Value>,
}

/// Compiles and runs `script` (blocking; call from a blocking thread).
pub fn run_script(
    engine: &Engine,
    mut scope: Scope<'static>,
    script: &str,
    vars: Map,
) -> std::result::Result<ScriptOutcome, String> {
    scope.push_constant("vars", vars);
    let ast = engine.compile(script).map_err(|e| e.to_string())?;
    let value: Dynamic = engine
        .eval_ast_with_scope(&mut scope, &ast)
        .map_err(|e| clean_error(&e))?;
    let result = (!value.is_unit()).then(|| dynamic_to_json(&value));
    Ok(ScriptOutcome { result })
}

fn clean_error(e: &EvalAltResult) -> String {
    let text = e.to_string();
    match e {
        EvalAltResult::ErrorTerminated(..) => "cancelled".into(),
        _ => text.replacen("Runtime error: ", "", 1),
    }
}

/// `config().vars` (plus overrides) as a Rhai map.
pub fn vars_map(vars: &std::collections::BTreeMap<String, serde_json::Value>) -> Map {
    let mut map = Map::new();
    for (k, v) in vars {
        map.insert(k.as_str().into(), json_to_dynamic(v));
    }
    map
}
