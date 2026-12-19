//! Multi-browser orchestration: persona pools with rotation state.
//!
//! [`Orchestrator`] runs N browser sessions in parallel, each bound to a
//! persona from the pool, applying a rotation policy and persisting the
//! rotation state (use counters, domain assignments) so identities stay
//! coherent across runs.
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
}

const BOOKKEEPING_PERSONA_ID: &str = "__rotation_state__";

impl RotationBookkeeping {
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
    orchestrator: Arc<OrchestratorInner>,
    /// Browser restarts so far (see [`OrchestratedSession::ensure_healthy`]).
    restarts: u32,
    /// Outcomes recorded in this session, merged into the store on close.
    metrics: crate::metrics::PersonaMetrics,
    /// Concurrency slot, released when the session is closed or dropped.
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl OrchestratedSession {
    /// Closes the browser and records the use (and the session's
    /// metrics) in the persisted rotation state.
    pub async fn close(mut self) -> Result<()> {
        let persona_id = self.persona.id.clone();
        let domain = self.domain.clone();
        let _ = self.browser.close().await;
        let mut metrics = std::mem::take(&mut self.metrics);
        metrics.sessions = 1;
        metrics.restarts = u64::from(self.restarts);
        metrics.last_used = Some(now_seconds());
        self.orchestrator
            .record_use(&persona_id, domain.as_deref(), &metrics)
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
        let fresh = crate::driver::launch_with_juggler(&options)
            .await
            .map_err(crate::driver::core_error)?;
        let mut old = std::mem::replace(&mut self.browser, fresh);
        let _ = old.kill().await;
        self.restarts += 1;
        Ok(())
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
            }),
        })
    }

    /// The orchestrator configuration.
    pub fn options(&self) -> &OrchestratorOptions {
        &self.inner.options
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
        let mut options = self.inner.options.base_options.clone();
        options.persona = Some(persona.clone());
        let browser = crate::driver::launch_with_juggler(&options)
            .await
            .map_err(crate::driver::core_error)?;
        Ok(OrchestratedSession {
            browser,
            persona,
            domain: domain.map(str::to_string),
            orchestrator: self.inner.clone(),
            restarts: 0,
            metrics: Default::default(),
            _permit: permit,
        })
    }
}

impl OrchestratorInner {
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
        let pool: Vec<PersonaRecord> =
            futures_util::future::try_join_all(ids.iter().map(|id| store.load(id)))
                .await?
                .into_iter()
                .flatten()
                .collect();

        let current = pool.first().cloned();
        let state = bookkeeping.to_rotation_state();
        let ctx = RotationContext {
            current: current.as_ref(),
            pool: &pool,
            state: &state,
            domain,
            persona_domains: &bookkeeping.persona_domains,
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
        metrics: &crate::metrics::PersonaMetrics,
    ) -> Result<()> {
        let mut bookkeeping = self.bookkeeping.lock().await;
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
        let snapshot = bookkeeping.clone();
        drop(bookkeeping);
        persist_bookkeeping(&self.store, &snapshot).await
    }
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
    match store.load(BOOKKEEPING_PERSONA_ID).await? {
        Some(record) => {
            // Recover the bookkeeping from the record's metadata.
            let metadata = &record.metadata;
            let uses = metadata
                .get("uses")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            let persona_domains = metadata
                .get("persona_domains")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            let metrics = metadata
                .get("metrics")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            Ok(RotationBookkeeping {
                uses,
                persona_domains,
                metrics,
            })
        }
        None => Ok(RotationBookkeeping::default()),
    }
}

/// Persists the bookkeeping into the persona store metadata.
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
            .record_use(&first.id, None, &Default::default())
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
            metrics: Default::default(),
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
        inner.record_use(&persona.id, None, &session).await.unwrap();
        inner.record_use(&persona.id, None, &session).await.unwrap();

        let reloaded = Orchestrator::new(options).await.unwrap();
        let metrics = reloaded.metrics_for(&persona.id).await.unwrap();
        assert_eq!(metrics.sessions, 2);
        assert_eq!(metrics.visits, 4);
        assert_eq!(metrics.block_rate(), 0.5);
    }
}
