//! Launching Camoufox with the native Juggler driver.

use std::sync::Arc;
use std::time::Duration;

use camoufox::builder::{prepare, HeadlessMode, LaunchOptions};
use camoufox_core::error::{CamoufoxError, Result as CoreResult};

use crate::browser::JugglerBrowser;
use crate::connection::Connection;
use crate::error::{JugglerError, Result};
use crate::transport::{spawn_with_juggler_pipe, wait_ready};

/// How long to wait for the pipe to become ready after spawn.
const READY_TIMEOUT: Duration = Duration::from_secs(60);

/// Prepares the launch, spawns the browser with the Juggler pipe and
/// initializes the protocol session.
///
/// This closes the automation loop without any Playwright dependency:
/// fingerprint/env/prefs resolution comes from [`camoufox::prepare`] and the
/// browser is driven through its native pipe.
///
/// The proxy is configured through `Browser.setBrowserProxy` (credentials
/// included — Juggler answers the auth prompts natively, so no
/// proxy-auth extension is needed on this path).
pub async fn launch_with_juggler(options: &LaunchOptions) -> Result<JugglerBrowser> {
    // Everything the browser does (reader task, event pumps, pages) logs
    // under this span; `pid` and `version` are filled in once known.
    let span = tracing::info_span!(
        "browser",
        pid = tracing::field::Empty,
        version = tracing::field::Empty
    );
    tracing::Instrument::instrument(launch_inner(options), span).await
}

async fn launch_inner(options: &LaunchOptions) -> Result<JugglerBrowser> {
    // HeadlessMode::Virtual → headful + Xvfb (Linux only).
    let (options, virtual_display) = camoufox::launch::resolve_headless(options).await?;
    let headless = options.headless == HeadlessMode::On;

    let prepared = prepare(&options).await?;

    // Profile: persistent (session keep-alive) or fresh temp directory.
    // A temporary profile is removed when the browser closes (or when an
    // error below drops it); a persistent one is left in place.
    let profile = camoufox::launch::ProfileDir::resolve(options.persistent_profile.as_deref())?;
    let profile_dir = profile.path().to_path_buf();
    camoufox::launch::materialize_user_js(&profile_dir, &prepared.firefox_user_prefs)?;

    // `prepared.args` already carries `options.args`; passing them again as
    // extra args would hand every argument to the browser twice.
    let transport = spawn_with_juggler_pipe(&prepared, &profile_dir, headless, &[]).await?;
    let ready = transport.ready.clone();
    // From here on, any early return drops `child`, which kills the browser
    // (kill-on-drop), so a failed launch never leaves an orphaned process.
    let mut child = transport.child;
    if let Some(pid) = child.id() {
        tracing::Span::current().record("pid", pid);
    }
    let connection = Arc::new(Connection::new(transport.write, transport.read));
    wait_ready(&mut child, &ready, READY_TIMEOUT).await?;

    let persistent = options.persistent_profile.is_some();
    let connection2 = connection.clone();

    // Browser.enable with the resolved user prefs (bool/number/string only —
    // the protocol rejects other types; user.js already covers the rest).
    let user_prefs = prepared
        .firefox_user_prefs
        .iter()
        .filter(|(_, value)| value.is_boolean() || value.is_number() || value.is_string())
        .map(|(name, value)| crate::protocol::commands::UserPref {
            name: name.clone(),
            value: value.clone(),
        })
        .collect();
    connection2
        .call(
            None,
            &crate::protocol::commands::Enable {
                attach_to_default_context: persistent,
                user_prefs,
            },
            Duration::from_secs(30),
        )
        .await?;

    let browser = JugglerBrowser::new(
        child,
        prepared,
        virtual_display,
        connection,
        persistent,
        profile,
    );

    // Proxy with credentials: native Juggler proxy configuration.
    if let Some(proxy) = options.proxy.as_ref() {
        if !proxy.server.trim().is_empty() {
            browser.set_browser_proxy(proxy).await?;
        }
    }

    let (version, user_agent) = browser.info().await?;
    tracing::Span::current().record("version", version.as_str());
    tracing::info!(%user_agent, "juggler: connected");

    Ok(browser)
}

/// `Result` adapter for callers using [`CamoufoxError`].
pub fn core_error(error: JugglerError) -> CamoufoxError {
    match error {
        JugglerError::Camoufox(error) => error,
        other => CamoufoxError::Juggler(other.to_string()),
    }
}

/// `Result` adapter for juggler callers using [`CoreResult`].
pub fn into_core<T>(result: Result<T>) -> CoreResult<T> {
    result.map_err(core_error)
}
