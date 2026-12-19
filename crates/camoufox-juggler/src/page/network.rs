//! Network: cookies, request interception, response bodies, WebSockets, extra headers and local storage.

use super::*;
use crate::protocol::commands::Cookie;

impl JugglerPage {
    /// Cookies for this page's browser context, as raw JSON objects.
    ///
    /// [`JugglerPage::cookie_list`] returns the same cookies typed.
    pub async fn cookies(&self) -> Result<Vec<Value>> {
        let cookies = self.cookie_list().await?;
        cookies
            .into_iter()
            .map(|cookie| serde_json::to_value(cookie).map_err(JugglerError::from))
            .collect()
    }

    /// Sets cookies in this page's browser context from raw JSON objects.
    ///
    /// [`JugglerPage::add_cookies`] takes typed cookies.
    pub async fn set_cookies(&self, cookies: &[Value]) -> Result<()> {
        let cookies = cookies
            .iter()
            .cloned()
            .map(serde_json::from_value)
            .collect::<std::result::Result<Vec<Cookie>, _>>()
            .map_err(JugglerError::from)?;
        self.add_cookies(&cookies).await
    }

    /// Cookies for this page's browser context (`Browser.getCookies`).
    pub async fn cookie_list(&self) -> Result<Vec<Cookie>> {
        let command = crate::protocol::commands::GetCookies {
            browser_context_id: self.browser_context_id.clone(),
        };
        let result = self
            .connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(result.cookies)
    }

    /// Adds or replaces cookies in this page's browser context
    /// (`Browser.setCookies`).
    pub async fn add_cookies(&self, cookies: &[Cookie]) -> Result<()> {
        let command = crate::protocol::commands::SetCookies {
            browser_context_id: self.browser_context_id.clone(),
            cookies: cookies.to_vec(),
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Deletes every cookie in this page's browser context
    /// (`Browser.clearCookies`).
    pub async fn clear_cookies(&self) -> Result<()> {
        let command = crate::protocol::commands::ClearCookies {
            browser_context_id: self.browser_context_id.clone(),
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Subscribes to this page's network events.
    ///
    /// Each [`NetworkEvent`](crate::network::NetworkEvent) is delivered in order; interception requests
    /// (requests with `is_intercepted`) can be decided through
    /// [`JugglerPage::take_intercepted_request`].
    pub fn network_events(&self) -> crate::network::NetworkEvents {
        // A second subscriber would steal the page session's event stream,
        // so the page's background event task re-broadcasts network events
        // through a dedicated channel per subscriber.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.state.network_broadcast.lock().unwrap().push(tx);
        crate::network::NetworkEvents::new(rx)
    }

    /// Waits until the page has had no network activity for `idle`
    /// (Playwright's `networkidle`): no request in flight and no request
    /// started or finished during that window.
    ///
    /// Only requests seen after the call are tracked, so call it right
    /// after the action that triggers the traffic. Pages that keep a
    /// connection busy (long polling, streaming) never go idle and fail
    /// with a timeout after `timeout`.
    pub async fn wait_for_network_idle(&self, idle: Duration, timeout: Duration) -> Result<()> {
        use crate::network::NetworkEvent;
        let mut events = self.network_events();
        let mut in_flight = std::collections::HashSet::new();
        let deadline = tokio::time::Instant::now() + timeout;
        let mut quiet_since = tokio::time::Instant::now();
        loop {
            let until = if in_flight.is_empty() {
                (quiet_since + idle).min(deadline)
            } else {
                deadline
            };
            match tokio::time::timeout_at(until, events.next()).await {
                Err(_) => {
                    if in_flight.is_empty() && tokio::time::Instant::now() >= quiet_since + idle {
                        return Ok(());
                    }
                    return Err(JugglerError::timeout(
                        format!("network idle ({} request(s) in flight)", in_flight.len()),
                        timeout,
                    ));
                }
                Ok(Ok(Some(event))) => {
                    match event {
                        NetworkEvent::RequestWillBeSent(request) => {
                            in_flight.insert(request.request_id);
                        }
                        NetworkEvent::RequestFinished(done) => {
                            in_flight.remove(&done.request_id);
                        }
                        NetworkEvent::RequestFailed(failed) => {
                            in_flight.remove(&failed.request_id);
                        }
                        // WebSocket traffic doesn't count (as in Playwright).
                        _ => continue,
                    }
                    quiet_since = tokio::time::Instant::now();
                }
                Ok(Ok(None)) | Ok(Err(_)) => {
                    return Err(JugglerError::Protocol(
                        "page closed while waiting for network idle".into(),
                    ))
                }
            }
        }
    }

    /// Enables or disables request interception on this page.
    ///
    /// While enabled, requests surface as `Network.requestWillBeSent` with
    /// `is_intercepted: true` and block until
    /// [`InterceptedRequest::continue_request`](crate::network::InterceptedRequest::continue_request), [`InterceptedRequest::fulfill`](crate::network::InterceptedRequest::fulfill)
    /// or [`InterceptedRequest::abort`] answers them (the browser applies a
    /// default continue after the handle is dropped).
    pub async fn set_request_interception(&self, enabled: bool) -> Result<()> {
        crate::network::set_request_interception(&self.connection, &self.session_id, enabled)
            .await?;
        self.state.interception.store(enabled, Ordering::Release);
        Ok(())
    }

    /// Builds an [`InterceptedRequest`] handle for a pending intercepted
    /// request observed through [`JugglerPage::network_events`].
    pub fn take_intercepted_request(
        &self,
        request: &crate::network::NetworkRequest,
    ) -> Arc<crate::network::InterceptedRequest> {
        Arc::new(crate::network::InterceptedRequest::new(
            self.connection.clone(),
            self.session_id.clone(),
            request.clone(),
        ))
    }

    /// Fetches the response body of a finished request.
    pub async fn response_body(&self, request_id: &str) -> Result<Vec<u8>> {
        crate::network::get_response_body(&self.connection, &self.session_id, request_id).await
    }

    /// Installs the WebSocket registry hook (required before
    /// [`JugglerPage::send_websocket_message`] works).
    ///
    /// Must run *before* the page constructs its WebSockets (call it right
    /// after page creation, before `goto`). Re-installing is a no-op
    /// (`Page.setInitScripts` replaces the script list).
    pub async fn enable_websocket_injection(&self) -> Result<()> {
        self.add_init_script(crate::network::WEBSOCKET_INJECTION_INIT_SCRIPT)
            .await
    }

    /// Sends a text message over a live WebSocket matching `url` as the
    /// page (client→server injection).
    ///
    /// Requires [`JugglerPage::enable_websocket_injection`] to have run
    /// before the socket was constructed. With several sockets open for
    /// the same URL the message goes to the most recent one.
    pub async fn send_websocket_message(&self, url: &str, message: &str) -> Result<()> {
        self.evaluate(&format!(
            "(msg => {{ const list = window.__camoufoxSockets && window.__camoufoxSockets[{url_json}]; \
             if (!list || !list.length) throw new Error('no live WebSocket registered for {url_json}'); \
             const socket = list[list.length - 1]; \
             if (socket.readyState !== 1) throw new Error('WebSocket for {url_json} is not open'); \
             socket.send(msg); }})({payload_json})",
            url_json = serde_json::to_string(url)?,
            payload_json = serde_json::to_string(message)?,
        ))
        .await?;
        Ok(())
    }

    /// Like [`JugglerPage::send_websocket_message`] but sends binary
    /// payload (base64-encoded through the transport, delivered as an
    /// ArrayBuffer).
    pub async fn send_websocket_binary(&self, url: &str, bytes: &[u8]) -> Result<()> {
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        self.evaluate(&format!(
            "(b64 => {{ const list = window.__camoufoxSockets && window.__camoufoxSockets[{url_json}]; \
             if (!list || !list.length) throw new Error('no live WebSocket registered for {url_json}'); \
             const socket = list[list.length - 1]; \
             if (socket.readyState !== 1) throw new Error('WebSocket for {url_json} is not open'); \
             const bytes = Uint8Array.from(atob(b64), c => c.charCodeAt(0)); \
             socket.send(bytes.buffer); }})({payload_json})",
            url_json = serde_json::to_string(url)?,
            payload_json = serde_json::to_string(&encoded)?,
        ))
        .await?;
        Ok(())
    }

    /// Lists the URLs of live WebSockets registered by the injection
    /// hook, with their readyState (0 connecting, 1 open, 2 closing,
    /// 3 closed).
    pub async fn live_websockets(&self) -> Result<Vec<(String, u8)>> {
        let value = self
            .evaluate(
                "(() => { const out = []; for (const [url, list] of \
                 Object.entries(window.__camoufoxSockets || {})) { \
                 for (const socket of list) out.push([url, socket.readyState]); } return out; })()",
            )
            .await?;
        let mut sockets = Vec::new();
        if let Some(entries) = value.as_array() {
            for entry in entries {
                if let (Some(url), Some(state)) = (
                    entry.get(0).and_then(Value::as_str),
                    entry.get(1).and_then(Value::as_u64),
                ) {
                    sockets.push((url.to_string(), state as u8));
                }
            }
        }
        Ok(sockets)
    }

    /// Sets extra HTTP headers for this page's requests
    /// (`Network.setExtraHTTPHeaders`).
    ///
    /// Replaces the previous page-level headers; an empty list clears
    /// them. Context-wide headers come from
    /// [`crate::browser::JugglerBrowser::set_extra_http_headers`].
    pub async fn set_extra_http_headers(&self, headers: &[(String, String)]) -> Result<()> {
        let command = crate::protocol::commands::SetExtraHttpHeaders {
            headers: crate::protocol::commands::HttpHeader::from_pairs(headers),
        };
        self.connection
            .call(Some(&self.session_id), &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Answers HTTP authentication challenges (basic/digest) in this
    /// page's browser context (`Browser.setHTTPCredentials`); `None` stops
    /// answering. Applies to every page sharing the context.
    pub async fn set_http_credentials(
        &self,
        credentials: Option<&crate::protocol::commands::HttpCredentials>,
    ) -> Result<()> {
        let command = crate::protocol::commands::SetHttpCredentials {
            browser_context_id: self.browser_context_id.clone(),
            credentials: credentials.cloned(),
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Forces this page's browser context online or offline
    /// (`Browser.setOnlineOverride`); `None` restores the real network
    /// state. Applies to every page sharing the context.
    pub async fn set_online_override(
        &self,
        online_override: Option<crate::protocol::commands::OnlineOverride>,
    ) -> Result<()> {
        let command = crate::protocol::commands::SetOnlineOverride {
            browser_context_id: self.browser_context_id.clone(),
            online_override,
        };
        self.connection
            .call(None, &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Emulates losing the network (`true`) or restores it (`false`) for
    /// this page's browser context: requests fail and `navigator.onLine`
    /// is `false` while offline.
    pub async fn set_offline(&self, offline: bool) -> Result<()> {
        self.set_online_override(
            offline.then_some(crate::protocol::commands::OnlineOverride::Offline),
        )
        .await
    }

    /// Captures local storage entries for the current origin.
    pub async fn local_storage(
        &self,
    ) -> Result<Option<(String, std::collections::BTreeMap<String, String>)>> {
        let value = self
            .evaluate(
                "(() => { const o = {}; for (let i = 0; i < localStorage.length; i++) { \
                  const k = localStorage.key(i); o[k] = localStorage.getItem(k); } \
                  return {origin: location.origin, entries: o}; })()",
            )
            .await?;
        let origin = value
            .get("origin")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut entries = std::collections::BTreeMap::new();
        if let Some(map) = value.get("entries").and_then(Value::as_object) {
            for (key, value) in map {
                if let Some(value) = value.as_str() {
                    entries.insert(key.clone(), value.to_string());
                }
            }
        }
        Ok(origin.map(|origin| (origin, entries)))
    }

    /// Restores local storage entries for the current origin.
    pub async fn set_local_storage(
        &self,
        entries: &std::collections::BTreeMap<String, String>,
    ) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let payload = serde_json::to_string(entries)?;
        let script = format!(
            "(args => {{ for (const [k, v] of Object.entries(args)) localStorage.setItem(k, v); }})({payload})"
        );
        self.evaluate(&script).await?;
        Ok(())
    }
}
