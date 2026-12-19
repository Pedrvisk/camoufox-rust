//! Browser session: enable, contexts, pages, proxy, cookies, shutdown.

use std::sync::Arc;

use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc;
use tracing::Instrument;

use camoufox::builder::PreparedLaunch;
use camoufox::builder::ProxyConfig;
use camoufox_core::error::Result as CoreResult;

use crate::connection::{Connection, DEFAULT_COMMAND_TIMEOUT};
use crate::download::{self, DownloadBehavior, DownloadEvent, DownloadEvents};
use crate::error::{JugglerError, Result};
use crate::page::JugglerPage;
use crate::protocol::commands::{HttpCredentials, OnlineOverride};
use crate::protocol::{self, commands};

type DownloadSubscribers =
    Arc<std::sync::Mutex<Vec<tokio::sync::mpsc::UnboundedSender<DownloadEvent>>>>;

type PopupSubscribers = Arc<std::sync::Mutex<Vec<mpsc::UnboundedSender<Arc<JugglerPage>>>>>;

/// Most attach events kept for `new_page` callers that have not claimed
/// them yet (oldest dropped first).
const ATTACHED_CAP: usize = 256;

/// `Browser.attachedToTarget` events of pages this client opened, waiting
/// for the `new_page` call that created them.
#[derive(Default)]
struct Attachments {
    events: std::sync::Mutex<std::collections::VecDeque<(String, crate::protocol::Event)>>,
    arrived: tokio::sync::Notify,
}

impl Attachments {
    fn push(&self, target_id: String, event: crate::protocol::Event) {
        let mut events = self.events.lock().unwrap();
        if events.len() >= ATTACHED_CAP {
            events.pop_front();
        }
        events.push_back((target_id, event));
        drop(events);
        self.arrived.notify_waiters();
    }

    fn take(&self, target_id: &str) -> Option<crate::protocol::Event> {
        let mut events = self.events.lock().unwrap();
        let index = events.iter().position(|(id, _)| id == target_id)?;
        events.remove(index).map(|(_, event)| event)
    }
}

/// Pages opened by the content itself (`window.open`, `target=_blank`…),
/// from [`JugglerBrowser::popup_events`].
pub struct PopupEvents {
    rx: mpsc::UnboundedReceiver<Arc<JugglerPage>>,
}

impl PopupEvents {
    /// The next popup page; `None` once the browser connection closed.
    pub async fn next(&mut self) -> Option<Arc<JugglerPage>> {
        self.rx.recv().await
    }
}

/// Whether an attach event is for a popup (a target with an opener).
fn is_popup(event: &crate::protocol::Event) -> bool {
    event
        .params
        .pointer("/targetInfo/openerId")
        .and_then(Value::as_str)
        .is_some_and(|opener| !opener.is_empty())
}

/// A running Camoufox driven through the native Juggler pipe.
pub struct JugglerBrowser {
    /// The browser process.
    pub child: crate::process::BrowserProcess,
    /// Everything a launch resolved (fingerprint, env, prefs…).
    pub prepared: PreparedLaunch,
    /// The virtual display backing the process, when one was started.
    pub virtual_display: Option<camoufox_virtdisplay::VirtualDisplay>,
    connection: Arc<Connection>,
    /// Attach events of pages opened through `new_page`, fed by the
    /// root-event pump.
    attachments: Arc<Attachments>,
    /// Senders for `popup_events()` subscribers.
    popup_subscribers: PopupSubscribers,
    /// `true` after `Browser.close` was sent.
    closing: std::sync::atomic::AtomicBool,
    /// `true` when pages are created in the default (persistent) context.
    persistent: bool,
    /// Broadcast senders for `download_events()` subscribers.
    download_broadcast: DownloadSubscribers,
    /// The profile directory; a temporary one is removed after shutdown.
    profile: camoufox::launch::ProfileDir,
    /// `browser` span created by the driver.
    span: tracing::Span,
    /// Pages opened through `new_page`, for [`JugglerBrowser::close_pages`].
    opened_pages: std::sync::Mutex<Vec<std::sync::Weak<JugglerPage>>>,
    /// Browser contexts created by `new_page` (non-persistent browsers).
    opened_contexts: std::sync::Mutex<Vec<String>>,
    /// Download behavior set through `set_download_options`, applied to
    /// every context `new_page` creates afterwards.
    download_behavior: std::sync::Mutex<Option<DownloadBehavior>>,
}

impl JugglerBrowser {
    /// Wraps a live connection (called by the driver).
    pub(crate) fn new(
        child: crate::process::BrowserProcess,
        prepared: PreparedLaunch,
        virtual_display: Option<camoufox_virtdisplay::VirtualDisplay>,
        connection: Arc<Connection>,
        persistent: bool,
        profile: camoufox::launch::ProfileDir,
    ) -> Self {
        let mut root_events = connection.subscribe(protocol::ROOT_SESSION);
        let attachments = Arc::new(Attachments::default());
        let pump_attachments = attachments.clone();
        let popup_subscribers: PopupSubscribers = Arc::new(std::sync::Mutex::new(Vec::new()));
        let pump_popups = popup_subscribers.clone();
        let pump_connection = connection.clone();
        let download_broadcast: DownloadSubscribers = Arc::new(std::sync::Mutex::new(Vec::new()));
        let pump_broadcast = download_broadcast.clone();
        // Root-event pump: hands attachedToTarget to `new_page` (our pages)
        // or to `popup_events` subscribers (pages with an opener), and fans
        // download events out to `download_events` subscribers.
        tokio::spawn(
            async move {
                while let Some(event) = root_events.recv().await {
                    match event.method.as_str() {
                        "Browser.attachedToTarget" => {
                            let Some(target_id) = event
                                .params
                                .pointer("/targetInfo/targetId")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                            else {
                                continue;
                            };
                            if is_popup(&event) {
                                dispatch_popup(&pump_connection, &pump_popups, target_id, &event);
                            } else {
                                pump_attachments.push(target_id, event);
                            }
                        }
                        "Browser.downloadCreated" => {
                            if let Some(created) = download::decode_download_created(&event.params)
                            {
                                broadcast_download(
                                    &pump_broadcast,
                                    DownloadEvent::Created(created),
                                );
                            }
                        }
                        "Browser.downloadFinished" => {
                            if let Some(finished) =
                                download::decode_download_finished(&event.params)
                            {
                                broadcast_download(
                                    &pump_broadcast,
                                    DownloadEvent::Finished(finished),
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            .in_current_span(),
        );
        Self {
            child,
            prepared,
            virtual_display,
            connection,
            attachments,
            popup_subscribers,
            closing: std::sync::atomic::AtomicBool::new(false),
            persistent,
            download_broadcast,
            profile,
            span: tracing::Span::current(),
            opened_pages: std::sync::Mutex::new(Vec::new()),
            opened_contexts: std::sync::Mutex::new(Vec::new()),
            download_behavior: std::sync::Mutex::new(None),
        }
    }

    /// Closes every page opened through [`JugglerBrowser::new_page`] and
    /// removes the browser contexts created for them (with their cookies,
    /// storage and popups), leaving the browser running and clean for
    /// reuse. Pages already closed are skipped; errors are ignored.
    pub async fn close_pages(&self) {
        let pages: Vec<_> = std::mem::take(&mut *self.opened_pages.lock().unwrap());
        let contexts: Vec<_> = std::mem::take(&mut *self.opened_contexts.lock().unwrap());
        for page in pages.iter().filter_map(std::sync::Weak::upgrade) {
            let _ = page.close().await;
        }
        for browser_context_id in contexts {
            let command = commands::RemoveBrowserContext { browser_context_id };
            let _ = self
                .connection
                .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
                .await;
        }
    }

    /// Pages opened through [`JugglerBrowser::new_page`] that are still
    /// referenced and not closed.
    pub fn open_pages(&self) -> Vec<Arc<JugglerPage>> {
        self.opened_pages
            .lock()
            .unwrap()
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .filter(|page| !page.is_detached())
            .collect()
    }

    /// The `browser` tracing span (pid, version) that this browser's pages
    /// and background tasks log under.
    pub fn span(&self) -> &tracing::Span {
        &self.span
    }

    /// The browser's profile directory.
    pub fn profile_dir(&self) -> &std::path::Path {
        self.profile.path()
    }

    /// Subscribes to pages the content opens itself (`window.open`,
    /// `target=_blank` links…).
    ///
    /// Each popup arrives as a ready [`JugglerPage`]. Popups opened while
    /// nobody is subscribed are not tracked.
    pub fn popup_events(&self) -> PopupEvents {
        let (tx, rx) = mpsc::unbounded_channel();
        self.popup_subscribers.lock().unwrap().push(tx);
        PopupEvents { rx }
    }

    /// Subscribes to download events (created/finished) browser-wide.
    pub fn download_events(&self) -> DownloadEvents {
        let (tx, rx) = mpsc::unbounded_channel();
        self.download_broadcast.lock().unwrap().push(tx);
        DownloadEvents::new(rx)
    }

    /// Configures what the browser does with downloads.
    ///
    /// Call *before* triggering a download: `SaveToDisk(dir)` writes files
    /// into `dir`; `Cancel` drops them. `None` resets to the browser's
    /// default behavior.
    ///
    /// Applies to the default context, to the contexts already opened by
    /// [`JugglerBrowser::new_page`] and to the ones it opens later
    /// (Firefox keeps download options per browser context, and a context
    /// without them reports no download events).
    pub async fn set_download_options(&self, behavior: Option<&DownloadBehavior>) -> Result<()> {
        *self.download_behavior.lock().unwrap() = behavior.cloned();
        self.connection
            .call(
                None,
                &download::download_options(None, behavior),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        let contexts = self.opened_contexts.lock().unwrap().clone();
        for context in contexts {
            self.set_context_download_options(&context, behavior)
                .await?;
        }
        Ok(())
    }

    /// Configures downloads for one browser context
    /// (`Browser.setDownloadOptions` with a `browserContextId`).
    pub async fn set_context_download_options(
        &self,
        browser_context_id: &str,
        behavior: Option<&DownloadBehavior>,
    ) -> Result<()> {
        self.connection
            .call(
                None,
                &download::download_options(Some(browser_context_id), behavior),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Cancels a download by uuid, or every in-flight download when the
    /// uuid is omitted.
    pub async fn cancel_download(&self, uuid: Option<&str>) -> Result<()> {
        self.connection
            .call(
                None,
                &download::cancel_download(uuid),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Toggles the touch capability of a browser context
    /// (`Browser.setTouchOverride`).
    ///
    /// `Some(true)` makes content in the context behave as a touch device
    /// (`pointer: coarse`, touch events in the DOM) — pair with
    /// [`crate::input`]'s `tap`/`touch_event` for full mobile emulation.
    /// `browser_context_id: None` targets the default context; a `None`
    /// `has_touch` clears the override.
    pub async fn set_touch_override(
        &self,
        browser_context_id: Option<&str>,
        has_touch: Option<bool>,
    ) -> Result<()> {
        self.connection
            .call(
                None,
                &crate::emulation::touch_override(browser_context_id, has_touch),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Grants permissions to an origin (`Browser.grantPermissions`).
    ///
    /// `origin` is `'*'` (every origin) or a URL prefix (e.g.
    /// `https://example.com`); pages whose URL starts with it receive the
    /// permissions. `browser_context_id: None` targets the default
    /// context.
    pub async fn grant_permissions(
        &self,
        browser_context_id: Option<&str>,
        origin: &str,
        permissions: &[crate::permission::Permission],
    ) -> Result<()> {
        self.connection
            .call(
                None,
                &crate::permission::grant(browser_context_id, origin, permissions),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Resets all granted permissions (`Browser.resetPermissions`).
    pub async fn reset_permissions(&self, browser_context_id: Option<&str>) -> Result<()> {
        self.connection
            .call(
                None,
                &crate::permission::reset(browser_context_id),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Sets extra HTTP headers for a whole browser context
    /// (`Browser.setExtraHTTPHeaders`).
    ///
    /// Replaces the previous context-level headers; an empty list clears
    /// them. Page-level headers come from
    /// [`crate::page::JugglerPage::set_extra_http_headers`].
    pub async fn set_extra_http_headers(
        &self,
        browser_context_id: Option<&str>,
        headers: &[(String, String)],
    ) -> Result<()> {
        let command = commands::SetContextExtraHttpHeaders {
            browser_context_id: browser_context_id.map(str::to_string),
            headers: commands::HttpHeader::from_pairs(headers),
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Answers HTTP authentication challenges (basic/digest) in a browser
    /// context with these credentials (`Browser.setHTTPCredentials`).
    ///
    /// Replaces the previous credentials; `None` stops answering, so the
    /// page sees the 401. Proxy authentication is configured separately
    /// through the launch proxy.
    pub async fn set_http_credentials(
        &self,
        browser_context_id: Option<&str>,
        credentials: Option<&HttpCredentials>,
    ) -> Result<()> {
        let command = commands::SetHttpCredentials {
            browser_context_id: browser_context_id.map(str::to_string),
            credentials: credentials.cloned(),
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Forces a browser context online or offline
    /// (`Browser.setOnlineOverride`).
    ///
    /// While offline, requests fail and `navigator.onLine` is `false`;
    /// `None` restores the real network state. See also
    /// [`JugglerBrowser::set_offline`].
    pub async fn set_online_override(
        &self,
        browser_context_id: Option<&str>,
        online_override: Option<OnlineOverride>,
    ) -> Result<()> {
        let command = commands::SetOnlineOverride {
            browser_context_id: browser_context_id.map(str::to_string),
            online_override,
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Emulates losing the network (`true`) or restores it (`false`) for a
    /// browser context. Shorthand for
    /// [`JugglerBrowser::set_online_override`].
    pub async fn set_offline(&self, browser_context_id: Option<&str>, offline: bool) -> Result<()> {
        let online_override = offline.then_some(OnlineOverride::Offline);
        self.set_online_override(browser_context_id, online_override)
            .await
    }

    /// Clears the browser's cache (`Browser.clearCache`).
    pub async fn clear_cache(&self) -> Result<()> {
        self.connection
            .call(
                None,
                &crate::protocol::commands::ClearCache {},
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Enables/disables the cache for a browser context
    /// (`Browser.setCacheDisabled`).
    pub async fn set_cache_disabled(
        &self,
        browser_context_id: Option<&str>,
        disabled: bool,
    ) -> Result<()> {
        let command = crate::protocol::commands::SetCacheDisabled {
            browser_context_id: browser_context_id.map(str::to_string),
            cache_disabled: disabled,
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// The underlying connection (advanced use).
    pub fn connection(&self) -> Arc<Connection> {
        self.connection.clone()
    }

    /// `Browser.getInfo` → `(version, userAgent)`.
    pub async fn info(&self) -> Result<(String, String)> {
        let info = self
            .connection
            .call(None, &commands::GetInfo {}, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok((info.version, info.user_agent))
    }

    /// Configures the browser-level proxy (credentials supported natively —
    /// no extension needed: Juggler answers the proxy auth prompts itself).
    pub async fn set_browser_proxy(&self, proxy: &ProxyConfig) -> Result<()> {
        let parsed = proxy.endpoint()?;
        let command = commands::SetBrowserProxy {
            kind: parsed.scheme.firefox_type().to_string(),
            host: parsed.host,
            port: parsed.port,
            bypass: proxy.bypass_list(),
            username: parsed.username,
            password: parsed.password,
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Creates a fresh page.
    ///
    /// In persistent launches the page lives in the **default** browser
    /// context, so its cookies/local storage land in the profile directory
    /// and survive restarts. Otherwise a disposable context
    /// (`removeOnDetach`) wraps the page.
    #[tracing::instrument(level = "debug", parent = &self.span, skip(self))]
    pub async fn new_page(&self) -> Result<Arc<JugglerPage>> {
        let browser_context_id = if self.persistent {
            // Default context: omit browserContextId entirely.
            None
        } else {
            let context = self
                .connection
                .call(
                    None,
                    &commands::CreateBrowserContext {
                        remove_on_detach: true,
                    },
                    DEFAULT_COMMAND_TIMEOUT,
                )
                .await?;
            self.opened_contexts
                .lock()
                .unwrap()
                .push(context.browser_context_id.clone());
            let behavior = self.download_behavior.lock().unwrap().clone();
            if behavior.is_some() {
                self.set_context_download_options(&context.browser_context_id, behavior.as_ref())
                    .await?;
            }
            Some(context.browser_context_id)
        };

        let target_id = self
            .connection
            .call(
                None,
                &commands::NewPage {
                    browser_context_id: browser_context_id.clone(),
                },
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?
            .target_id;

        // Wait for the attachedToTarget event carrying our target's session
        // (it may arrive before or after the newPage response).
        const ATTACH_TIMEOUT: Duration = Duration::from_secs(10);
        let deadline = tokio::time::Instant::now() + ATTACH_TIMEOUT;
        let event = loop {
            let arrived = self.attachments.arrived.notified();
            tokio::pin!(arrived);
            arrived.as_mut().enable();
            if let Some(event) = self.attachments.take(&target_id) {
                break event;
            }
            if self.connection.is_closed() {
                return Err(JugglerError::Disconnected);
            }
            if tokio::time::timeout_at(deadline, arrived).await.is_err() {
                return Err(JugglerError::timeout(
                    format!("waiting for attachedToTarget of target {target_id}"),
                    ATTACH_TIMEOUT,
                ));
            }
        };
        let session_id = event
            .params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| JugglerError::Protocol("attachedToTarget without sessionId".into()))?;

        let page_events = self.connection.subscribe(&session_id);
        // The page span is a child of the browser span.
        let page = self.span.in_scope(|| {
            JugglerPage::new(
                self.connection.clone(),
                session_id,
                target_id,
                browser_context_id,
                page_events,
            )
        });
        let mut opened = self.opened_pages.lock().unwrap();
        opened.retain(|page| page.strong_count() > 0);
        opened.push(Arc::downgrade(&page));
        drop(opened);
        Ok(page)
    }

    /// Gracefully closes the browser and reaps the process.
    #[tracing::instrument(level = "debug", parent = &self.span, skip(self))]
    pub async fn close(&mut self) -> Result<()> {
        if self.closing.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return Ok(());
        }
        // Fire-and-forget: the browser tears the pipe down before answering.
        self.connection
            .send_notification("Browser.close", serde_json::json!({}))
            .await?;
        match tokio::time::timeout(Duration::from_secs(10), self.child.wait()).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(JugglerError::Io(format!("wait: {e}"))),
            Err(_) => {
                let _ = self.child.kill().await;
            }
        }
        if let Some(display) = self.virtual_display.as_mut() {
            display.kill();
            let _ = display.wait().await;
        }
        self.connection.mark_closed();
        self.profile.cleanup();
        Ok(())
    }

    /// Kills the browser without waiting for a graceful close.
    pub async fn kill(&mut self) -> CoreResult<()> {
        self.child
            .kill()
            .await
            .map_err(|e| camoufox_core::error::CamoufoxError::Io(e.to_string()))?;
        if let Some(display) = self.virtual_display.as_mut() {
            display.kill();
            let _ = display.wait().await;
        }
        self.connection.mark_closed();
        self.profile.cleanup();
        Ok(())
    }

    /// The browser process id.
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }
}

/// Builds a page for a popup and hands it to the subscribers (dropping
/// closed ones). Without subscribers the popup is ignored.
fn dispatch_popup(
    connection: &Arc<Connection>,
    subscribers: &PopupSubscribers,
    target_id: String,
    event: &crate::protocol::Event,
) {
    let mut senders = subscribers.lock().unwrap();
    senders.retain(|sender| !sender.is_closed());
    if senders.is_empty() {
        return;
    }
    let Some(session_id) = event.params.get("sessionId").and_then(Value::as_str) else {
        return;
    };
    let browser_context_id = event
        .params
        .pointer("/targetInfo/browserContextId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let page = JugglerPage::new(
        connection.clone(),
        session_id.to_string(),
        target_id,
        browser_context_id,
        connection.subscribe(session_id),
    );
    for sender in senders.iter() {
        let _ = sender.send(page.clone());
    }
}

/// Fans a download event out to subscribers, dropping closed ones.
fn broadcast_download(subscribers: &DownloadSubscribers, event: DownloadEvent) {
    let mut senders = subscribers.lock().unwrap();
    senders.retain(|sender| {
        let _ = sender.send(event.clone());
        !sender.is_closed()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attach_event(target_id: &str, opener: Option<&str>) -> crate::protocol::Event {
        let mut target_info = serde_json::json!({"targetId": target_id, "type": "page"});
        if let Some(opener) = opener {
            target_info["openerId"] = Value::String(opener.into());
        }
        crate::protocol::Event {
            method: "Browser.attachedToTarget".into(),
            params: serde_json::json!({"sessionId": "s", "targetInfo": target_info}),
            session_id: String::new(),
        }
    }

    #[test]
    fn popups_are_told_apart_by_opener() {
        assert!(is_popup(&attach_event("t2", Some("t1"))));
        assert!(!is_popup(&attach_event("t1", None)));
        assert!(!is_popup(&attach_event("t1", Some(""))));
    }

    #[test]
    fn attachments_are_claimed_by_target_and_capped() {
        let attachments = Attachments::default();
        attachments.push("a".into(), attach_event("a", None));
        attachments.push("b".into(), attach_event("b", None));
        assert!(attachments.take("b").is_some());
        assert!(attachments.take("b").is_none());
        assert!(attachments.take("a").is_some());

        for i in 0..(ATTACHED_CAP + 5) {
            attachments.push(format!("t{i}"), attach_event("x", None));
        }
        assert!(attachments.take("t0").is_none());
        assert!(attachments
            .take(&format!("t{}", ATTACHED_CAP + 4))
            .is_some());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn popups_reach_subscribers_as_pages() {
        let (connection, _feeder) = crate::connection::tests::test_connection();
        let connection = Arc::new(connection);
        let subscribers: PopupSubscribers = Arc::new(std::sync::Mutex::new(Vec::new()));

        // Without subscribers the popup is ignored.
        dispatch_popup(
            &connection,
            &subscribers,
            "t2".into(),
            &attach_event("t2", Some("t1")),
        );

        let (tx, rx) = mpsc::unbounded_channel();
        subscribers.lock().unwrap().push(tx);
        let mut popups = PopupEvents { rx };
        dispatch_popup(
            &connection,
            &subscribers,
            "t3".into(),
            &attach_event("t3", Some("t1")),
        );
        let page = popups.next().await.unwrap();
        assert_eq!(page.target_id, "t3");
        assert_eq!(page.session_id, "s");
    }
}
