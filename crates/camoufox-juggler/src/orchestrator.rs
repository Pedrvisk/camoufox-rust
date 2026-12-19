//! Multi-browser orchestration: persona pools with rotation state.
//!
//! [`Orchestrator`] runs N browser sessions in parallel, each bound to a
//! persona from the pool, applying a rotation policy and persisting the
//! rotation state (use counters, domain assignments) so identities stay
//! coherent across runs. With [`Orchestrator::with_browser_pool`], closed
//! sessions hand their browser back to a pool and later sessions of the
//! same persona reuse it instead of launching a new one.
//!
//! With [`Orchestrator::set_proxies`], every persona is pinned to one proxy
//! from a list (spread evenly, kept across runs). Proxies collect metrics
//! like personas and can be rested or retired by their own
//! [`RetirementPolicy`] ([`Orchestrator::set_proxy_retirement_policy`]);
//! a persona whose proxy is benched moves to another one.
//!
//! ```no_run
//! # async fn demo() -> camoufox_core::Result<()> {
//! use std::sync::Arc;
//! use camoufox_juggler::orchestrator::{Orchestrator, OrchestratorOptions};
//! use camoufox_core::rotation::RotationPolicy;
//! use camoufox::builder::LaunchOptions;
//!
//! let orchestrator = Orchestrator::new(OrchestratorOptions {
//!     base_options: LaunchOptions::default(),
//!     store_spec: "sqlite".into(),
//!     policy: RotationPolicy::PerDomain,
//!     concurrency: 4,
//! }).await?;
//!
//! // Run four sessions against different domains in parallel.
//! let mut handles = Vec::new();
//! for domain in ["a.example", "b.example", "c.example", "d.example"] {
//!     let session = orchestrator.launch_for_domain(domain).await?;
//!     handles.push(session);
//! }
//!
//! for session in handles {
//!     // …drive each browser…
//!     session.close().await?;
//! }
//! # Ok(())
//! # }
//! ```

use std::collections::BTreeMap;
use std::sync::Arc;

use camoufox_core::error::{CamoufoxError, Result};
use camoufox_core::persona::PersonaRecord;
use camoufox_core::rotation::{RotationContext, RotationDecision, RotationPolicy, RotationState};
use camoufox_store::{open as open_store, PersonaStore};

use camoufox::builder::LaunchOptions;
use camoufox::proxy::ProxyConfig;

/// Orchestrator configuration.
#[derive(Debug, Clone)]
pub struct OrchestratorOptions {
    /// Base launch options; the persona is injected per session.
    pub base_options: LaunchOptions,
    /// Persona store spec (`file`, `sqlite:…`, `mysql:…`, `s3://…`).
    pub store_spec: String,
    /// Rotation policy applied before each session.
    pub policy: RotationPolicy,
    /// Maximum concurrent browsers (`0` = unlimited). Launches beyond the
    /// limit wait until a running session is closed or dropped.
    pub concurrency: usize,
}

/// Browser reuse across orchestrated sessions (see
/// [`Orchestrator::with_browser_pool`]).
///
/// A browser's fingerprint is fixed at launch, so a pooled browser is only
/// handed to a later session that runs as the same persona. Between
/// sessions its pages and browser contexts are closed
/// ([`JugglerBrowser::close_pages`]), and it is health-checked before
/// reuse. Idle browsers do not count against
/// [`OrchestratorOptions::concurrency`].
///
/// [`JugglerBrowser::close_pages`]: crate::browser::JugglerBrowser::close_pages
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPoolOptions {
    /// Idle browsers kept for reuse; the oldest are closed beyond this.
    pub max_idle: usize,
    /// Sessions one browser serves before it is closed (`0` = unlimited).
    pub max_uses: u32,
    /// Idle browsers older than this are closed (`None` = never).
    pub idle_timeout: Option<std::time::Duration>,
    /// Health-check timeout before an idle browser is reused.
    pub health_timeout: std::time::Duration,
}

impl Default for BrowserPoolOptions {
    fn default() -> Self {
        Self {
            max_idle: 4,
            max_uses: 20,
            idle_timeout: Some(std::time::Duration::from_secs(300)),
            health_timeout: std::time::Duration::from_secs(5),
        }
    }
}

/// Benches personas whose block rate climbs (see
/// [`Orchestrator::set_retirement_policy`]).
///
/// After each tracked session the persona's block rate is checked; once
/// it has at least `min_visits` visits and blocks more than
/// `max_block_rate` of them, it is retired or rested. Benched personas
/// are skipped when picking a persona (a fresh one is generated if
/// nothing else is left). A rested persona is judged only on visits made
/// after it comes back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RetirementPolicy {
    /// Highest acceptable share of blocked visits (`0.0..=1.0`).
    pub max_block_rate: f64,
    /// Visits needed before the rate is judged.
    pub min_visits: u64,
    /// What happens to a persona over the limit.
    pub action: RetireAction,
}

impl Default for RetirementPolicy {
    fn default() -> Self {
        Self {
            max_block_rate: 0.3,
            min_visits: 20,
            action: RetireAction::Rest(std::time::Duration::from_secs(6 * 3600)),
        }
    }
}

/// What [`RetirementPolicy`] does with a persona that blocks too often.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetireAction {
    /// Take it out of rotation for this long, then let it back in.
    Rest(std::time::Duration),
    /// Take it out of rotation for good (undo with
    /// [`Orchestrator::reinstate`]).
    Retire,
}

/// A browser waiting in the pool.
struct IdleBrowser {
    persona_id: String,
    /// Proxy key the browser was launched with.
    proxy: Option<String>,
    browser: crate::browser::JugglerBrowser,
    /// Sessions this browser has served.
    uses: u32,
    since: std::time::Instant,
}

/// Persistent rotation bookkeeping (use counters + domain assignments),
/// stored in the persona store's metadata so it survives restarts.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct RotationBookkeeping {
    /// persona id → launch count.
    #[serde(default)]
    pub uses: BTreeMap<String, u64>,
    /// persona id → domains the persona has been used on.
    #[serde(default)]
    pub persona_domains: BTreeMap<String, Vec<String>>,
    /// persona id → outcome counters.
    #[serde(default)]
    pub metrics: BTreeMap<String, crate::metrics::PersonaMetrics>,
    /// Personas taken out of rotation for good (see [`RetirementPolicy`]).
    #[serde(default)]
    pub retired: std::collections::BTreeSet<String>,
    /// persona id → Unix time (seconds) until which it rests.
    #[serde(default)]
    pub resting: BTreeMap<String, u64>,
    /// persona id → `(visits, blocked)` when it last came back from a
    /// rest; the block rate is judged on visits after that.
    #[serde(default)]
    pub rest_baseline: BTreeMap<String, (u64, u64)>,
    /// persona id → proxy key it is pinned to (see
    /// [`Orchestrator::set_proxies`]).
    #[serde(default)]
    pub persona_proxies: BTreeMap<String, String>,
    /// proxy key → outcome counters of the sessions that used it.
    #[serde(default)]
    pub proxy_metrics: BTreeMap<String, crate::metrics::PersonaMetrics>,
    /// Proxies taken out of rotation for good.
    #[serde(default)]
    pub proxies_retired: std::collections::BTreeSet<String>,
    /// proxy key → Unix time (seconds) until which it rests.
    #[serde(default)]
    pub proxies_resting: BTreeMap<String, u64>,
    /// proxy key → `(visits, blocked)` when it last came back from a rest.
    #[serde(default)]
    pub proxy_rest_baseline: BTreeMap<String, (u64, u64)>,
}

/// Id of the store record that holds the orchestrator's bookkeeping (it
/// is not a real persona; listings should skip it).
pub const BOOKKEEPING_PERSONA_ID: &str = "__rotation_state__";

/// Stable key of a proxy in the bookkeeping: `scheme://host:port`, with
/// `user@` in front when it has a username (many providers pick the exit
/// by username). The password is never stored.
pub fn proxy_key(proxy: &ProxyConfig) -> String {
    let proxy = proxy.normalized();
    match proxy.username.as_deref().filter(|user| !user.is_empty()) {
        Some(user) => format!("{user}@{}", proxy.server),
        None => proxy.server,
    }
}

/// The bench maps of personas or of proxies.
struct Bench<'a> {
    retired: &'a mut std::collections::BTreeSet<String>,
    resting: &'a mut BTreeMap<String, u64>,
    baseline: &'a mut BTreeMap<String, (u64, u64)>,
}

/// Retires or rests `id` when its block rate since its last rest is over
/// `policy`'s limit.
fn bench_if_blocked(
    id: &str,
    metrics: &crate::metrics::PersonaMetrics,
    bench: Bench<'_>,
    policy: &RetirementPolicy,
    now: u64,
) -> Option<RetireAction> {
    let (base_visits, base_blocked) = bench.baseline.get(id).copied().unwrap_or_default();
    let visits = metrics.visits.saturating_sub(base_visits);
    let blocked = metrics.blocked.saturating_sub(base_blocked);
    if visits == 0 || visits < policy.min_visits {
        return None;
    }
    if (blocked as f64 / visits as f64) <= policy.max_block_rate {
        return None;
    }
    match policy.action {
        RetireAction::Retire => {
            bench.retired.insert(id.to_string());
        }
        RetireAction::Rest(duration) => {
            bench
                .resting
                .insert(id.to_string(), now + duration.as_secs());
            bench
                .baseline
                .insert(id.to_string(), (metrics.visits, metrics.blocked));
        }
    }
    Some(policy.action)
}

impl RotationBookkeeping {
    /// Loads the bookkeeping persisted in a persona store (empty when the
    /// store has none yet), e.g. to report metrics without launching.
    pub async fn load(store: &PersonaStore) -> Result<Self> {
        load_bookkeeping(store).await
    }

    /// Whether `persona_id` is retired or resting at `now` (Unix seconds).
    pub fn is_benched(&self, persona_id: &str, now: u64) -> bool {
        self.retired.contains(persona_id)
            || self
                .resting
                .get(persona_id)
                .is_some_and(|until| *until > now)
    }

    /// Whether the proxy with `key` is retired or resting at `now`.
    pub fn is_proxy_benched(&self, key: &str, now: u64) -> bool {
        self.proxies_retired.contains(key)
            || self
                .proxies_resting
                .get(key)
                .is_some_and(|until| *until > now)
    }

    /// Applies `policy` to a persona's metrics after a session: retires
    /// it or sends it to rest when its block rate (since its last rest)
    /// is too high. Returns the action taken.
    fn apply_retirement(
        &mut self,
        persona_id: &str,
        policy: &RetirementPolicy,
        now: u64,
    ) -> Option<RetireAction> {
        bench_if_blocked(
            persona_id,
            self.metrics.get(persona_id)?,
            Bench {
                retired: &mut self.retired,
                resting: &mut self.resting,
                baseline: &mut self.rest_baseline,
            },
            policy,
            now,
        )
    }

    /// Same as `apply_retirement`, for a proxy.
    fn apply_proxy_retirement(
        &mut self,
        key: &str,
        policy: &RetirementPolicy,
        now: u64,
    ) -> Option<RetireAction> {
        bench_if_blocked(
            key,
            self.proxy_metrics.get(key)?,
            Bench {
                retired: &mut self.proxies_retired,
                resting: &mut self.proxies_resting,
                baseline: &mut self.proxy_rest_baseline,
            },
            policy,
            now,
        )
    }

    /// Picks the proxy for `persona_id`: its pinned proxy while that one is
    /// in `proxies` and not benched, otherwise the usable proxy with the
    /// fewest pinned personas (first in list order on ties), which becomes
    /// its new pin. `None` when every proxy is benched.
    fn assign_proxy(
        &mut self,
        persona_id: &str,
        proxies: &[ProxyConfig],
        now: u64,
    ) -> Option<ProxyConfig> {
        let keyed: Vec<(String, &ProxyConfig)> = proxies
            .iter()
            .map(|proxy| (proxy_key(proxy), proxy))
            .collect();
        if let Some(pinned) = self.persona_proxies.get(persona_id) {
            if !self.is_proxy_benched(pinned, now) {
                if let Some((_, proxy)) = keyed.iter().find(|(key, _)| key == pinned) {
                    return Some((*proxy).clone());
                }
            }
        }
        let load = |key: &str| {
            self.persona_proxies
                .iter()
                .filter(|(id, pinned)| id.as_str() != persona_id && pinned.as_str() == key)
                .count()
        };
        let (key, proxy) = keyed
            .iter()
            .filter(|(key, _)| !self.is_proxy_benched(key, now))
            .min_by_key(|(key, _)| load(key))?;
        let (key, proxy) = (key.clone(), (*proxy).clone());
        self.persona_proxies.insert(persona_id.to_string(), key);
        Some(proxy)
    }

    /// Converts into the pure rotation-state shape.
    fn to_rotation_state(&self) -> RotationState {
        RotationState {
            uses: self.uses.clone(),
        }
    }
}

/// A running orchestrated session.
pub struct OrchestratedSession {
    /// The driven browser.
    pub browser: crate::browser::JugglerBrowser,
    /// The persona this session runs as.
    pub persona: PersonaRecord,
    /// The domain the session was launched for, when any.
    pub domain: Option<String>,
    /// The proxy this session's browser goes through when the
    /// orchestrator has a proxy list ([`Orchestrator::set_proxies`]).
    pub proxy: Option<ProxyConfig>,
    orchestrator: Arc<OrchestratorInner>,
    /// Browser restarts so far (see [`OrchestratedSession::ensure_healthy`]).
    restarts: u32,
    /// Outcomes recorded in this session, merged into the store on close.
    metrics: crate::metrics::PersonaMetrics,
    /// Sessions the current browser has served, this one included.
    browser_uses: u32,
    /// Concurrency slot, released when the session is closed or dropped.
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl OrchestratedSession {
    /// Closes the browser and records the use (and the session's
    /// metrics) in the persisted rotation state.
    pub async fn close(self) -> Result<()> {
        let OrchestratedSession {
            browser,
            persona,
            domain,
            proxy,
            orchestrator,
            restarts,
            mut metrics,
            browser_uses,
            _permit,
        } = self;
        let proxy_key = proxy.as_ref().map(proxy_key);
        orchestrator
            .release_browser(&persona.id, proxy_key.clone(), browser, browser_uses)
            .await;
        metrics.sessions = 1;
        metrics.restarts = u64::from(restarts);
        metrics.last_used = Some(now_seconds());
        orchestrator
            .record_use(
                &persona.id,
                domain.as_deref(),
                proxy_key.as_deref(),
                &metrics,
            )
            .await?;
        Ok(())
    }

    /// Records how a page visit went (see [`crate::metrics`]).
    pub fn record(&mut self, outcome: crate::metrics::VisitOutcome) {
        self.metrics.record(outcome);
    }

    /// Outcomes recorded in this session so far (not yet persisted).
    pub fn session_metrics(&self) -> &crate::metrics::PersonaMetrics {
        &self.metrics
    }

    /// Checks the browser with [`JugglerBrowser::health_check`] and, when it
    /// is hung or dead, kills it and relaunches the same persona. Returns
    /// whether a restart happened. Pages of the old browser are gone after
    /// a restart; open new ones.
    ///
    /// [`JugglerBrowser::health_check`]: crate::browser::JugglerBrowser::health_check
    pub async fn ensure_healthy(&mut self, timeout: std::time::Duration) -> Result<bool> {
        let health = self.browser.health_check(timeout).await;
        if health.is_healthy() {
            return Ok(false);
        }
        tracing::warn!(persona = %self.persona.id, %health, "restarting unhealthy browser");
        self.restart().await?;
        Ok(true)
    }

    /// Kills the browser and launches a fresh one with the same persona.
    pub async fn restart(&mut self) -> Result<()> {
        let mut options = self.orchestrator.options.base_options.clone();
        options.persona = Some(self.persona.clone());
        if let Some(proxy) = &self.proxy {
            options.proxy = Some(proxy.clone());
        }
        let fresh = crate::driver::launch_with_juggler(&options)
            .await
            .map_err(crate::driver::core_error)?;
        let mut old = std::mem::replace(&mut self.browser, fresh);
        let _ = old.kill().await;
        self.restarts += 1;
        self.browser_uses = 1;
        Ok(())
    }

    /// Whether this session got a pooled browser instead of launching one.
    pub fn reused_browser(&self) -> bool {
        self.browser_uses > 1
    }

    /// Sessions the current browser has served, this one included.
    pub fn browser_uses(&self) -> u32 {
        self.browser_uses
    }

    /// Browser restarts this session went through.
    pub fn restarts(&self) -> u32 {
        self.restarts
    }

    /// A [`crate::pool::PagePool`] over this session's browser, so the
    /// session can work through many URLs reusing a few pages.
    pub fn page_pool(&self, options: crate::pool::PoolOptions) -> crate::pool::PagePool<'_> {
        crate::pool::PagePool::new(&self.browser, options)
    }

    /// Closes the browser without recording the use.
    pub async fn close_untracked(mut self) -> Result<()> {
        self.browser
            .close()
            .await
            .map_err(|e| CamoufoxError::Juggler(e.to_string()))?;
        Ok(())
    }
}

struct OrchestratorInner {
    options: OrchestratorOptions,
    /// The persona store, opened once and shared by every session.
    store: PersonaStore,
    /// Runtime mutex over the persistent bookkeeping. Held for the whole
    /// persona selection so concurrent launches decide one at a time.
    bookkeeping: tokio::sync::Mutex<RotationBookkeeping>,
    /// Limits the number of live sessions (`options.concurrency`).
    slots: Arc<tokio::sync::Semaphore>,
    /// Browser reuse settings; `None` closes every browser after its
    /// session.
    browser_pool: Option<BrowserPoolOptions>,
    /// Idle browsers, oldest first.
    idle: tokio::sync::Mutex<Vec<IdleBrowser>>,
    /// Benches personas with a high block rate.
    retirement: std::sync::Mutex<Option<RetirementPolicy>>,
    /// Proxies personas are pinned to (empty = `base_options.proxy`).
    proxies: std::sync::Mutex<Vec<ProxyConfig>>,
    /// Benches proxies with a high block rate.
    proxy_retirement: std::sync::Mutex<Option<RetirementPolicy>>,
}

/// Pool of persona-driven browser sessions.
///
/// Cloning is cheap and shares the pool (store, rotation state and
/// concurrency slots), so clones can launch from several tasks.
#[derive(Clone)]
pub struct Orchestrator {
    inner: Arc<OrchestratorInner>,
}

impl Orchestrator {
    /// Creates the orchestrator, loading persisted rotation state.
    pub async fn new(options: OrchestratorOptions) -> Result<Self> {
        Self::build(options, None).await
    }

    /// Like [`Orchestrator::new`], but keeps browsers alive between
    /// sessions and reuses them for later sessions of the same persona,
    /// saving the launch time (see [`BrowserPoolOptions`]). Call
    /// [`Orchestrator::close_idle`] when done to close the pooled browsers.
    pub async fn with_browser_pool(
        options: OrchestratorOptions,
        pool: BrowserPoolOptions,
    ) -> Result<Self> {
        Self::build(options, Some(pool)).await
    }

    async fn build(
        options: OrchestratorOptions,
        browser_pool: Option<BrowserPoolOptions>,
    ) -> Result<Self> {
        let store = PersonaStore::new(open_store(&options.store_spec).await?);
        let bookkeeping = load_bookkeeping(&store).await?;
        let permits = if options.concurrency == 0 {
            tokio::sync::Semaphore::MAX_PERMITS
        } else {
            options.concurrency
        };
        Ok(Self {
            inner: Arc::new(OrchestratorInner {
                options,
                store,
                bookkeeping: tokio::sync::Mutex::new(bookkeeping),
                slots: Arc::new(tokio::sync::Semaphore::new(permits)),
                browser_pool,
                idle: tokio::sync::Mutex::new(Vec::new()),
                retirement: std::sync::Mutex::new(None),
                proxies: std::sync::Mutex::new(Vec::new()),
                proxy_retirement: std::sync::Mutex::new(None),
            }),
        })
    }

    /// The orchestrator configuration.
    pub fn options(&self) -> &OrchestratorOptions {
        &self.inner.options
    }

    /// Retires or rests personas whose block rate climbs (`None` turns it
    /// off, the default). Applies from the next closed session on, for
    /// every clone of this orchestrator.
    pub fn set_retirement_policy(&self, policy: Option<RetirementPolicy>) {
        *self.inner.retirement.lock().unwrap() = policy;
    }

    /// Personas retired for good.
    pub async fn retired(&self) -> Vec<String> {
        self.inner
            .bookkeeping
            .lock()
            .await
            .retired
            .iter()
            .cloned()
            .collect()
    }

    /// Personas resting now, with the Unix time (seconds) they come back.
    pub async fn resting(&self) -> BTreeMap<String, u64> {
        let now = now_seconds();
        self.inner
            .bookkeeping
            .lock()
            .await
            .resting
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(id, until)| (id.clone(), *until))
            .collect()
    }

    /// Puts a retired or resting persona back into rotation; its block
    /// rate is judged afresh from now on.
    pub async fn reinstate(&self, persona_id: &str) -> Result<()> {
        let mut bookkeeping = self.inner.bookkeeping.lock().await;
        bookkeeping.retired.remove(persona_id);
        bookkeeping.resting.remove(persona_id);
        if let Some(metrics) = bookkeeping.metrics.get(persona_id) {
            let baseline = (metrics.visits, metrics.blocked);
            bookkeeping
                .rest_baseline
                .insert(persona_id.to_string(), baseline);
        }
        let snapshot = bookkeeping.clone();
        drop(bookkeeping);
        persist_bookkeeping(&self.inner.store, &snapshot).await
    }

    /// Pins every persona to one proxy from `proxies` (an empty list goes
    /// back to `base_options.proxy` for everyone).
    ///
    /// A persona keeps its proxy across sessions and runs (the pin is
    /// persisted with the rotation state); new personas go to the proxy
    /// with the fewest personas. When a persona's proxy is benched (see
    /// [`Orchestrator::set_proxy_retirement_policy`]) or removed from the
    /// list, it moves to another one. Launching fails when every proxy is
    /// benched.
    pub fn set_proxies(&self, proxies: Vec<ProxyConfig>) {
        *self.inner.proxies.lock().unwrap() = proxies;
    }

    /// Like [`Orchestrator::set_proxies`], parsing each entry with
    /// [`ProxyConfig::parse`]; blank lines and `#` comments are skipped,
    /// so the contents of a proxy list file can be passed as is.
    pub fn set_proxy_list(&self, list: &str) -> Result<()> {
        let proxies = list
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(ProxyConfig::parse)
            .collect::<Result<Vec<_>>>()?;
        self.set_proxies(proxies);
        Ok(())
    }

    /// Rests or retires proxies whose block rate climbs (`None`, the
    /// default, turns it off). Visits recorded in a session count for
    /// both its persona and its proxy.
    pub fn set_proxy_retirement_policy(&self, policy: Option<RetirementPolicy>) {
        *self.inner.proxy_retirement.lock().unwrap() = policy;
    }

    /// Persona id → proxy key (see [`proxy_key`]) of every pinned persona.
    pub async fn proxy_assignments(&self) -> BTreeMap<String, String> {
        self.inner.bookkeeping.lock().await.persona_proxies.clone()
    }

    /// Persisted metrics per proxy key.
    pub async fn proxy_metrics(&self) -> BTreeMap<String, crate::metrics::PersonaMetrics> {
        self.inner.bookkeeping.lock().await.proxy_metrics.clone()
    }

    /// Proxies retired for good (keys).
    pub async fn retired_proxies(&self) -> Vec<String> {
        let bookkeeping = self.inner.bookkeeping.lock().await;
        bookkeeping.proxies_retired.iter().cloned().collect()
    }

    /// Proxies resting now, with the Unix time (seconds) they come back.
    pub async fn resting_proxies(&self) -> BTreeMap<String, u64> {
        let now = now_seconds();
        let bookkeeping = self.inner.bookkeeping.lock().await;
        bookkeeping
            .proxies_resting
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(key, until)| (key.clone(), *until))
            .collect()
    }

    /// Puts a retired or resting proxy (by key) back into rotation; its
    /// block rate is judged afresh from now on.
    pub async fn reinstate_proxy(&self, key: &str) -> Result<()> {
        let mut bookkeeping = self.inner.bookkeeping.lock().await;
        bookkeeping.proxies_retired.remove(key);
        bookkeeping.proxies_resting.remove(key);
        if let Some(metrics) = bookkeeping.proxy_metrics.get(key) {
            let baseline = (metrics.visits, metrics.blocked);
            bookkeeping
                .proxy_rest_baseline
                .insert(key.to_string(), baseline);
        }
        let snapshot = bookkeeping.clone();
        drop(bookkeeping);
        persist_bookkeeping(&self.inner.store, &snapshot).await
    }

    /// Number of idle browsers waiting in the pool.
    pub async fn idle_browsers(&self) -> usize {
        self.inner.idle.lock().await.len()
    }

    /// Closes every idle pooled browser. Sessions still running are not
    /// affected; their browsers return to the pool (or close) as usual.
    pub async fn close_idle(&self) {
        let idle = std::mem::take(&mut *self.inner.idle.lock().await);
        for mut entry in idle {
            let _ = entry.browser.close().await;
        }
    }

    /// Persisted metrics of every persona that closed a tracked session.
    pub async fn metrics(&self) -> BTreeMap<String, crate::metrics::PersonaMetrics> {
        self.inner.bookkeeping.lock().await.metrics.clone()
    }

    /// Persisted metrics of one persona.
    pub async fn metrics_for(&self, persona_id: &str) -> Option<crate::metrics::PersonaMetrics> {
        self.inner
            .bookkeeping
            .lock()
            .await
            .metrics
            .get(persona_id)
            .cloned()
    }

    /// Launches a session against a specific domain (per-domain rotation).
    pub async fn launch_for_domain(&self, domain: &str) -> Result<OrchestratedSession> {
        self.launch_inner(Some(domain)).await
    }

    /// Launches a session without a domain context.
    pub async fn launch(&self) -> Result<OrchestratedSession> {
        self.launch_inner(None).await
    }

    async fn launch_inner(&self, domain: Option<&str>) -> Result<OrchestratedSession> {
        let permit = self
            .inner
            .slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| CamoufoxError::Juggler(format!("orchestrator closed: {e}")))?;
        let persona = self.inner.select_persona(domain).await?;
        let proxy = self.inner.proxy_for(&persona.id).await?;
        let key = proxy.as_ref().map(proxy_key);
        let (browser, browser_uses) = match self.inner.take_idle(&persona.id, key.as_deref()).await
        {
            Some((browser, uses)) => (browser, uses + 1),
            None => {
                let mut options = self.inner.options.base_options.clone();
                options.persona = Some(persona.clone());
                if let Some(proxy) = &proxy {
                    options.proxy = Some(proxy.clone());
                }
                let browser = crate::driver::launch_with_juggler(&options)
                    .await
                    .map_err(crate::driver::core_error)?;
                (browser, 1)
            }
        };
        Ok(OrchestratedSession {
            browser,
            persona,
            domain: domain.map(str::to_string),
            proxy,
            orchestrator: self.inner.clone(),
            restarts: 0,
            metrics: Default::default(),
            browser_uses,
            _permit: permit,
        })
    }
}

impl OrchestratorInner {
    /// Takes a healthy idle browser of `persona_id` out of the pool,
    /// closing expired or unhealthy ones on the way.
    async fn take_idle(
        &self,
        persona_id: &str,
        proxy: Option<&str>,
    ) -> Option<(crate::browser::JugglerBrowser, u32)> {
        let pool = self.browser_pool.as_ref()?;
        let (expired, candidate) = {
            let mut idle = self.idle.lock().await;
            let expired = drain_expired(&mut idle, pool.idle_timeout);
            let candidate = idle
                .iter()
                .rposition(|entry| {
                    entry.persona_id == persona_id && entry.proxy.as_deref() == proxy
                })
                .map(|index| idle.remove(index));
            (expired, candidate)
        };
        for mut entry in expired {
            let _ = entry.browser.close().await;
        }
        let mut entry = candidate?;
        if entry
            .browser
            .health_check(pool.health_timeout)
            .await
            .is_healthy()
        {
            tracing::debug!(
                persona = persona_id,
                uses = entry.uses,
                "reusing pooled browser"
            );
            Some((entry.browser, entry.uses))
        } else {
            let _ = entry.browser.kill().await;
            None
        }
    }

    /// Returns a session's browser to the pool, or closes it when pooling
    /// is off, it has served `max_uses` sessions or it is unhealthy.
    async fn release_browser(
        &self,
        persona_id: &str,
        proxy: Option<String>,
        mut browser: crate::browser::JugglerBrowser,
        uses: u32,
    ) {
        let keep = match &self.browser_pool {
            Some(pool) if pool.max_idle > 0 && (pool.max_uses == 0 || uses < pool.max_uses) => {
                browser.close_pages().await;
                browser.health_check(pool.health_timeout).await.is_healthy()
            }
            _ => false,
        };
        if !keep {
            let _ = browser.close().await;
            return;
        }
        let Some(pool) = self.browser_pool.as_ref() else {
            return;
        };
        let evicted = {
            let mut idle = self.idle.lock().await;
            idle.push(IdleBrowser {
                persona_id: persona_id.to_string(),
                proxy,
                browser,
                uses,
                since: std::time::Instant::now(),
            });
            let mut evicted = drain_expired(&mut idle, pool.idle_timeout);
            while idle.len() > pool.max_idle {
                evicted.push(idle.remove(0));
            }
            evicted
        };
        for mut entry in evicted {
            let _ = entry.browser.close().await;
        }
    }

    /// The proxy `persona_id` runs through (`None` without a proxy list),
    /// persisting a new pin when it changes.
    async fn proxy_for(&self, persona_id: &str) -> Result<Option<ProxyConfig>> {
        let proxies = self.proxies.lock().unwrap().clone();
        if proxies.is_empty() {
            return Ok(None);
        }
        let mut bookkeeping = self.bookkeeping.lock().await;
        let before = bookkeeping.persona_proxies.get(persona_id).cloned();
        let proxy = bookkeeping
            .assign_proxy(persona_id, &proxies, now_seconds())
            .ok_or_else(|| {
                CamoufoxError::Juggler("every proxy in the list is retired or resting".into())
            })?;
        if bookkeeping.persona_proxies.get(persona_id) != before.as_ref() {
            tracing::info!(persona = persona_id, proxy = %proxy_key(&proxy), "pinned persona to proxy");
            let snapshot = bookkeeping.clone();
            drop(bookkeeping);
            persist_bookkeeping(&self.store, &snapshot).await?;
        }
        Ok(Some(proxy))
    }

    /// Applies the rotation policy and returns the persona to run as,
    /// generating and persisting a new one when required.
    async fn select_persona(&self, domain: Option<&str>) -> Result<PersonaRecord> {
        let store = &self.store;
        // Hold the bookkeeping lock for the whole selection so concurrent
        // launches don't decide on the same stale state.
        let bookkeeping = self.bookkeeping.lock().await;
        let ids: Vec<String> = store
            .list()
            .await?
            .into_iter()
            .map(|summary| summary.id)
            .filter(|id| id != BOOKKEEPING_PERSONA_ID)
            .collect();
        // Retired and resting personas sit out.
        let now = now_seconds();
        let ids: Vec<String> = ids
            .into_iter()
            .filter(|id| !bookkeeping.is_benched(id, now))
            .collect();
        let pool: Vec<PersonaRecord> =
            futures_util::future::try_join_all(ids.iter().map(|id| store.load(id)))
                .await?
                .into_iter()
                .flatten()
                .collect();
        let persona_domains: BTreeMap<String, Vec<String>> = bookkeeping
            .persona_domains
            .iter()
            .filter(|(id, _)| !bookkeeping.is_benched(id, now))
            .map(|(id, domains)| (id.clone(), domains.clone()))
            .collect();

        let current = pool.first().cloned();
        let state = bookkeeping.to_rotation_state();
        let ctx = RotationContext {
            current: current.as_ref(),
            pool: &pool,
            state: &state,
            domain,
            persona_domains: &persona_domains,
        };
        let decision = self.options.policy.decide(&ctx);

        let selected = match decision {
            RotationDecision::Keep { persona_id } | RotationDecision::Rotate { persona_id, .. } => {
                match store.load(&persona_id).await? {
                    Some(record) => Ok(record),
                    // Rotation picked a persona that vanished: fall back to
                    // the first pool entry or generate.
                    None => self.generate_fallback(store, domain).await,
                }
            }
            RotationDecision::Generate { suggested_id, .. } => {
                // Never resurrect a benched persona under its old id.
                let suggested_id = if bookkeeping.is_benched(&suggested_id, now) {
                    format!("{suggested_id}-{now}")
                } else {
                    suggested_id
                };
                let request = fingerprint_request(&self.options.base_options);
                let record = store
                    .get_or_generate(&suggested_id, None::<String>, request)
                    .await?;
                Ok(record)
            }
        };
        drop(bookkeeping);
        selected
    }

    async fn generate_fallback(
        &self,
        store: &PersonaStore,
        domain: Option<&str>,
    ) -> Result<PersonaRecord> {
        let request = fingerprint_request(&self.options.base_options);
        let id = domain
            .map(|d| format!("persona-{}", d.to_ascii_lowercase()))
            .unwrap_or_else(|| "persona-pool".into());
        store.get_or_generate(&id, None::<String>, request).await
    }

    /// Records a session use and persists the state.
    async fn record_use(
        &self,
        persona_id: &str,
        domain: Option<&str>,
        proxy: Option<&str>,
        metrics: &crate::metrics::PersonaMetrics,
    ) -> Result<()> {
        let mut bookkeeping = self.bookkeeping.lock().await;
        if let Some(key) = proxy {
            bookkeeping
                .proxy_metrics
                .entry(key.to_string())
                .or_default()
                .merge(metrics);
            let policy = *self.proxy_retirement.lock().unwrap();
            if let Some(policy) = policy {
                if let Some(action) =
                    bookkeeping.apply_proxy_retirement(key, &policy, now_seconds())
                {
                    tracing::info!(proxy = key, ?action, "benching proxy: block rate too high");
                }
            }
        }
        *bookkeeping.uses.entry(persona_id.to_string()).or_insert(0) += 1;
        bookkeeping
            .metrics
            .entry(persona_id.to_string())
            .or_default()
            .merge(metrics);
        if let Some(domain) = domain {
            let entry = bookkeeping
                .persona_domains
                .entry(persona_id.to_string())
                .or_default();
            let domain = domain.to_ascii_lowercase();
            if !entry.contains(&domain) {
                entry.push(domain);
            }
        }
        let policy = *self.retirement.lock().unwrap();
        if let Some(policy) = policy {
            if let Some(action) = bookkeeping.apply_retirement(persona_id, &policy, now_seconds()) {
                tracing::info!(
                    persona = persona_id,
                    ?action,
                    "benching persona: block rate too high"
                );
            }
        }
        let snapshot = bookkeeping.clone();
        drop(bookkeeping);
        persist_bookkeeping(&self.store, &snapshot).await
    }
}

/// Removes idle entries older than `timeout`.
fn drain_expired(
    idle: &mut Vec<IdleBrowser>,
    timeout: Option<std::time::Duration>,
) -> Vec<IdleBrowser> {
    let Some(timeout) = timeout else {
        return Vec::new();
    };
    let (expired, kept): (Vec<_>, Vec<_>) = std::mem::take(idle)
        .into_iter()
        .partition(|entry| entry.since.elapsed() >= timeout);
    *idle = kept;
    expired
}

/// Builds a fingerprint request matching the base launch options.
fn fingerprint_request(options: &LaunchOptions) -> camoufox_core::fingerprint::FingerprintRequest {
    camoufox_core::fingerprint::FingerprintRequest {
        window: options.window,
        operating_systems: if options.os.is_empty() {
            None
        } else {
            Some(options.os.clone())
        },
        screen: options.screen,
        seed: options.fingerprint_seed,
    }
}

/// Loads the persisted bookkeeping from the persona store metadata.
async fn load_bookkeeping(store: &PersonaStore) -> Result<RotationBookkeeping> {
    let Some(record) = store.load(BOOKKEEPING_PERSONA_ID).await? else {
        return Ok(RotationBookkeeping::default());
    };
    // Each field lives under its own metadata key; missing or unreadable
    // keys fall back to empty.
    fn field<T: serde::de::DeserializeOwned + Default>(record: &PersonaRecord, key: &str) -> T {
        record
            .metadata
            .get(key)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default()
    }
    Ok(RotationBookkeeping {
        uses: field(&record, "uses"),
        persona_domains: field(&record, "persona_domains"),
        metrics: field(&record, "metrics"),
        retired: field(&record, "retired"),
        resting: field(&record, "resting"),
        rest_baseline: field(&record, "rest_baseline"),
        persona_proxies: field(&record, "persona_proxies"),
        proxy_metrics: field(&record, "proxy_metrics"),
        proxies_retired: field(&record, "proxies_retired"),
        proxies_resting: field(&record, "proxies_resting"),
        proxy_rest_baseline: field(&record, "proxy_rest_baseline"),
    })
}

async fn persist_bookkeeping(
    store: &PersonaStore,
    bookkeeping: &RotationBookkeeping,
) -> Result<()> {
    let mut record = match store.load(BOOKKEEPING_PERSONA_ID).await? {
        Some(record) => record,
        None => {
            let request = camoufox_core::fingerprint::FingerprintRequest::default();
            PersonaRecord::generate(BOOKKEEPING_PERSONA_ID, &request)?
        }
    };
    record
        .metadata
        .insert("uses".into(), serde_json::to_value(&bookkeeping.uses)?);
    record.metadata.insert(
        "persona_domains".into(),
        serde_json::to_value(&bookkeeping.persona_domains)?,
    );
    record.metadata.insert(
        "metrics".into(),
        serde_json::to_value(&bookkeeping.metrics)?,
    );
    record.metadata.insert(
        "retired".into(),
        serde_json::to_value(&bookkeeping.retired)?,
    );
    record.metadata.insert(
        "resting".into(),
        serde_json::to_value(&bookkeeping.resting)?,
    );
    record.metadata.insert(
        "rest_baseline".into(),
        serde_json::to_value(&bookkeeping.rest_baseline)?,
    );
    record.metadata.insert(
        "persona_proxies".into(),
        serde_json::to_value(&bookkeeping.persona_proxies)?,
    );
    record.metadata.insert(
        "proxy_metrics".into(),
        serde_json::to_value(&bookkeeping.proxy_metrics)?,
    );
    record.metadata.insert(
        "proxies_retired".into(),
        serde_json::to_value(&bookkeeping.proxies_retired)?,
    );
    record.metadata.insert(
        "proxies_resting".into(),
        serde_json::to_value(&bookkeeping.proxies_resting)?,
    );
    record.metadata.insert(
        "proxy_rest_baseline".into(),
        serde_json::to_value(&bookkeeping.proxy_rest_baseline)?,
    );
    store.save(&record).await
}

/// Current unix time in seconds.
fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bookkeeping_record_never_joins_the_pool() {
        let orchestrator = Orchestrator::new(OrchestratorOptions {
            base_options: LaunchOptions::default(),
            store_spec: "memory".into(),
            policy: RotationPolicy::None,
            concurrency: 2,
        })
        .await
        .unwrap();
        let inner = &orchestrator.inner;

        // First selection generates a persona; recording its use writes the
        // bookkeeping record into the same store.
        let first = inner.select_persona(None).await.unwrap();
        inner
            .record_use(&first.id, None, None, &Default::default())
            .await
            .unwrap();
        assert!(inner
            .store
            .load(BOOKKEEPING_PERSONA_ID)
            .await
            .unwrap()
            .is_some());

        // "__rotation_state__" sorts before lowercase ids; it must not be
        // picked as the current persona.
        for _ in 0..3 {
            let selected = inner.select_persona(None).await.unwrap();
            assert_ne!(selected.id, BOOKKEEPING_PERSONA_ID);
            assert_eq!(selected.id, first.id);
        }
        assert_eq!(inner.bookkeeping.lock().await.uses.get(&first.id), Some(&1));
    }

    #[tokio::test]
    async fn browser_pool_is_opt_in() {
        let options = OrchestratorOptions {
            base_options: LaunchOptions::default(),
            store_spec: "memory".into(),
            policy: RotationPolicy::None,
            concurrency: 1,
        };
        let plain = Orchestrator::new(options.clone()).await.unwrap();
        assert!(plain.inner.browser_pool.is_none());
        let pooled = Orchestrator::with_browser_pool(options, BrowserPoolOptions::default())
            .await
            .unwrap();
        assert_eq!(
            pooled.inner.browser_pool,
            Some(BrowserPoolOptions::default())
        );
        assert_eq!(pooled.idle_browsers().await, 0);
        // Nothing pooled yet: no reuse for any persona.
        assert!(pooled.inner.take_idle("p1", None).await.is_none());
        pooled.close_idle().await;
    }

    #[test]
    fn drain_expired_without_timeout_keeps_everything() {
        let mut idle: Vec<IdleBrowser> = Vec::new();
        assert!(drain_expired(&mut idle, None).is_empty());
        assert!(drain_expired(&mut idle, Some(std::time::Duration::ZERO)).is_empty());
    }

    #[tokio::test]
    async fn concurrency_limits_slots() {
        let orchestrator = Orchestrator::new(OrchestratorOptions {
            base_options: LaunchOptions::default(),
            store_spec: "memory".into(),
            policy: RotationPolicy::None,
            concurrency: 2,
        })
        .await
        .unwrap();
        assert_eq!(orchestrator.inner.slots.available_permits(), 2);
    }

    #[test]
    fn bookkeeping_roundtrips_through_metadata() {
        let mut bookkeeping = RotationBookkeeping::default();
        bookkeeping.uses.insert("persona-a".into(), 5);
        bookkeeping
            .persona_domains
            .insert("persona-a".into(), vec!["example.com".into()]);

        let uses: BTreeMap<String, u64> =
            serde_json::from_value(serde_json::to_value(&bookkeeping.uses).unwrap()).unwrap();
        let domains: BTreeMap<String, Vec<String>> =
            serde_json::from_value(serde_json::to_value(&bookkeeping.persona_domains).unwrap())
                .unwrap();
        let restored = RotationBookkeeping {
            uses,
            persona_domains: domains,
            ..Default::default()
        };
        assert_eq!(restored.uses.get("persona-a"), Some(&5));
        assert_eq!(
            restored
                .persona_domains
                .get("persona-a")
                .map(|v| v.as_slice()),
            Some(&["example.com".to_string()][..])
        );
    }

    #[test]
    fn retirement_rests_then_judges_only_new_visits() {
        let policy = RetirementPolicy {
            max_block_rate: 0.5,
            min_visits: 4,
            action: RetireAction::Rest(std::time::Duration::from_secs(100)),
        };
        let mut bookkeeping = RotationBookkeeping::default();
        let mut metrics = crate::metrics::PersonaMetrics::default();
        for _ in 0..3 {
            metrics.record(crate::metrics::VisitOutcome::Blocked);
        }
        bookkeeping.metrics.insert("p".into(), metrics.clone());
        // Too few visits to judge.
        assert_eq!(bookkeeping.apply_retirement("p", &policy, 1_000), None);

        metrics.record(crate::metrics::VisitOutcome::Ok);
        bookkeeping.metrics.insert("p".into(), metrics.clone());
        assert_eq!(
            bookkeeping.apply_retirement("p", &policy, 1_000),
            Some(policy.action)
        );
        assert!(bookkeeping.is_benched("p", 1_050));
        assert!(!bookkeeping.is_benched("p", 1_100), "rest is over");

        // Back from rest: the old blocks no longer count.
        for _ in 0..4 {
            metrics.record(crate::metrics::VisitOutcome::Ok);
        }
        bookkeeping.metrics.insert("p".into(), metrics);
        assert_eq!(bookkeeping.apply_retirement("p", &policy, 1_200), None);

        let retire = RetirementPolicy {
            action: RetireAction::Retire,
            max_block_rate: 0.0,
            min_visits: 1,
        };
        let mut blocked = crate::metrics::PersonaMetrics::default();
        blocked.record(crate::metrics::VisitOutcome::Blocked);
        bookkeeping.metrics.insert("q".into(), blocked);
        bookkeeping.apply_retirement("q", &retire, 0);
        assert!(bookkeeping.is_benched("q", u64::MAX));
    }

    #[tokio::test]
    async fn benched_personas_are_skipped_and_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let spec = format!("sqlite:{}", dir.path().join("p.db").display());
        let options = OrchestratorOptions {
            base_options: LaunchOptions::default(),
            store_spec: spec,
            policy: RotationPolicy::None,
            concurrency: 1,
        };
        let orchestrator = Orchestrator::new(options.clone()).await.unwrap();
        orchestrator.set_retirement_policy(Some(RetirementPolicy {
            max_block_rate: 0.5,
            min_visits: 2,
            action: RetireAction::Retire,
        }));
        let inner = &orchestrator.inner;
        let first = inner.select_persona(None).await.unwrap();
        let mut session = crate::metrics::PersonaMetrics::default();
        session.record(crate::metrics::VisitOutcome::Blocked);
        session.record(crate::metrics::VisitOutcome::Blocked);
        inner
            .record_use(&first.id, None, None, &session)
            .await
            .unwrap();
        assert_eq!(orchestrator.retired().await, vec![first.id.clone()]);

        // The retired persona is skipped: a new one is generated.
        let second = inner.select_persona(None).await.unwrap();
        assert_ne!(second.id, first.id);

        // Retirement survives a reload, and can be undone.
        let reloaded = Orchestrator::new(options).await.unwrap();
        assert_eq!(reloaded.retired().await, vec![first.id.clone()]);
        reloaded.reinstate(&first.id).await.unwrap();
        assert!(reloaded.retired().await.is_empty());
    }

    #[tokio::test]
    async fn metrics_merge_and_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let spec = format!("sqlite:{}", dir.path().join("p.db").display());
        let options = OrchestratorOptions {
            base_options: LaunchOptions::default(),
            store_spec: spec,
            policy: RotationPolicy::None,
            concurrency: 1,
        };
        let orchestrator = Orchestrator::new(options.clone()).await.unwrap();
        let inner = &orchestrator.inner;
        let persona = inner.select_persona(None).await.unwrap();
        let mut session = crate::metrics::PersonaMetrics {
            sessions: 1,
            ..Default::default()
        };
        session.record(crate::metrics::VisitOutcome::Blocked);
        session.record(crate::metrics::VisitOutcome::Ok);
        inner
            .record_use(&persona.id, None, None, &session)
            .await
            .unwrap();
        inner
            .record_use(&persona.id, None, None, &session)
            .await
            .unwrap();

        let reloaded = Orchestrator::new(options).await.unwrap();
        let metrics = reloaded.metrics_for(&persona.id).await.unwrap();
        assert_eq!(metrics.sessions, 2);
        assert_eq!(metrics.visits, 4);
        assert_eq!(metrics.block_rate(), 0.5);
    }

    fn proxies(list: &[&str]) -> Vec<ProxyConfig> {
        list.iter()
            .map(|p| ProxyConfig::parse(p).unwrap())
            .collect()
    }

    #[test]
    fn proxy_key_hides_the_password() {
        let proxy = ProxyConfig::parse("http://alice:secret@1.2.3.4:8080").unwrap();
        assert_eq!(proxy_key(&proxy), "alice@http://1.2.3.4:8080");
        let proxy = ProxyConfig::parse("socks5://5.6.7.8:1080").unwrap();
        assert_eq!(proxy_key(&proxy), "socks5://5.6.7.8:1080");
    }

    #[test]
    fn proxies_are_spread_pinned_and_moved_off_benched_ones() {
        let list = proxies(&["http://a.test:1", "http://b.test:2"]);
        let mut bookkeeping = RotationBookkeeping::default();
        let p1 = bookkeeping.assign_proxy("p1", &list, 0).unwrap();
        let p2 = bookkeeping.assign_proxy("p2", &list, 0).unwrap();
        assert_ne!(proxy_key(&p1), proxy_key(&p2), "spread evenly");
        // Sticky.
        assert_eq!(bookkeeping.assign_proxy("p1", &list, 0), Some(p1.clone()));

        // Bench p1's proxy: p1 moves to the other one.
        let key = proxy_key(&p1);
        let mut metrics = crate::metrics::PersonaMetrics::default();
        metrics.record(crate::metrics::VisitOutcome::Blocked);
        bookkeeping.proxy_metrics.insert(key.clone(), metrics);
        let rest = RetirementPolicy {
            max_block_rate: 0.5,
            min_visits: 1,
            action: RetireAction::Rest(std::time::Duration::from_secs(60)),
        };
        assert!(bookkeeping
            .apply_proxy_retirement(&key, &rest, 100)
            .is_some());
        assert!(bookkeeping.is_proxy_benched(&key, 120));
        let moved = bookkeeping.assign_proxy("p1", &list, 120).unwrap();
        assert_eq!(moved, p2);
        assert_eq!(bookkeeping.persona_proxies["p1"], proxy_key(&p2));

        // Everything benched: no proxy.
        bookkeeping.proxies_retired.insert(proxy_key(&p2));
        assert_eq!(bookkeeping.assign_proxy("p3", &list, 120), None);
        // The rest ends: the first proxy is usable again.
        assert_eq!(bookkeeping.assign_proxy("p3", &list, 200), Some(p1));
    }

    #[tokio::test]
    async fn proxy_pins_and_metrics_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let spec = format!("sqlite:{}", dir.path().join("p.db").display());
        let options = OrchestratorOptions {
            base_options: LaunchOptions::default(),
            store_spec: spec,
            policy: RotationPolicy::None,
            concurrency: 1,
        };
        let orchestrator = Orchestrator::new(options.clone()).await.unwrap();
        orchestrator
            .set_proxy_list("# exits\nhttp://u:pw@a.test:1\n\nsocks5://b.test:2\n")
            .unwrap();
        orchestrator.set_proxy_retirement_policy(Some(RetirementPolicy {
            max_block_rate: 0.5,
            min_visits: 1,
            action: RetireAction::Retire,
        }));
        let inner = &orchestrator.inner;
        let persona = inner.select_persona(None).await.unwrap();
        let proxy = inner.proxy_for(&persona.id).await.unwrap().unwrap();
        let key = proxy_key(&proxy);
        let mut session = crate::metrics::PersonaMetrics::default();
        session.record(crate::metrics::VisitOutcome::Blocked);
        inner
            .record_use(&persona.id, None, Some(&key), &session)
            .await
            .unwrap();
        assert_eq!(orchestrator.retired_proxies().await, vec![key.clone()]);
        // The persona itself has no retirement policy and stays in rotation.
        assert!(orchestrator.retired().await.is_empty());

        let reloaded = Orchestrator::new(options).await.unwrap();
        assert_eq!(reloaded.proxy_assignments().await[&persona.id], key);
        assert_eq!(reloaded.proxy_metrics().await[&key].blocked, 1);
        assert_eq!(reloaded.retired_proxies().await, vec![key.clone()]);
        reloaded
            .set_proxy_list("http://u:pw@a.test:1\nsocks5://b.test:2")
            .unwrap();
        let moved = reloaded
            .inner
            .proxy_for(&persona.id)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(proxy_key(&moved), key);
        reloaded.reinstate_proxy(&key).await.unwrap();
        assert!(reloaded.retired_proxies().await.is_empty());
    }
}
