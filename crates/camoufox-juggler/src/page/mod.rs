//! Page sessions.
//!
//! [`JugglerPage`] is one type whose methods are spread over submodules by
//! topic: this file holds the page state and its event loop, and
//! `navigation`, `runtime` (evaluation, bindings, console), `dom`,
//! `network` (cookies, interception, WebSockets, storage), `media`
//! (screenshots, screencast, emulation, viewport) and `dialogs` (dialogs,
//! file choosers, workers) add the rest.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::connection::{Connection, DEFAULT_COMMAND_TIMEOUT};
use crate::error::{JugglerError, Result};
use crate::protocol::events;

mod dialogs;
mod dom;
mod media;
mod navigation;
mod network;
mod runtime;

use dialogs::{decode_file_chooser, PendingFileChooser};
pub use dialogs::{Dialog, FileChooser};

/// Maximum lifecycle/commit records kept per page (oldest are dropped).
const HISTORY_CAP: usize = 512;

/// Shared page state, updated by the page's background event task.
#[derive(Default)]
struct PageState {
    /// frameId → parent frameId (None for the main frame).
    frames: Mutex<HashMap<String, Option<String>>>,
    /// Latest known URL per frame.
    urls: Mutex<HashMap<String, String>>,
    /// Execution contexts: (id, frameId) pairs, newest last.
    contexts: Mutex<Vec<(String, String)>>,
    /// Monotonic sequence of handled events.
    seq: std::sync::atomic::AtomicU64,
    /// (seq, frameId, name) of observed lifecycle events.
    lifecycle: Mutex<Vec<(u64, String, String)>>,
    /// (seq, frameId, navigationId) of committed navigations.
    commits: Mutex<Vec<(u64, String, String)>>,
    /// Open dialogs.
    dialogs: Mutex<HashMap<String, Dialog>>,
    /// Whether the target was detached.
    detached: AtomicBool,
    /// Broadcast senders for `network_events()` subscribers.
    network_broadcast: Mutex<Vec<tokio::sync::mpsc::UnboundedSender<crate::protocol::Event>>>,
    /// Whether request interception is enabled.
    interception: AtomicBool,
    /// Pending intercepted file choosers.
    file_choosers: Mutex<Vec<PendingFileChooser>>,
    /// Active workers (workerId → info).
    workers: Mutex<HashMap<String, crate::worker::WorkerInfo>>,
    /// Broadcast senders for screencast frames.
    screencast_broadcast:
        Mutex<Vec<tokio::sync::mpsc::UnboundedSender<crate::screencast::ScreencastFrame>>>,
    /// Broadcast senders for worker events.
    worker_broadcast: Mutex<Vec<tokio::sync::mpsc::UnboundedSender<crate::worker::WorkerEvent>>>,
    /// Broadcast senders for console messages.
    console_broadcast:
        Mutex<Vec<tokio::sync::mpsc::UnboundedSender<crate::console::ConsoleMessage>>>,
    /// Broadcast senders for binding calls.
    binding_broadcast: Mutex<Vec<tokio::sync::mpsc::UnboundedSender<crate::binding::BindingCall>>>,
    /// Whether the page crashed (`Page.crashed`).
    crashed: AtomicBool,
    /// Signalled after every handled event (wakes `wait_until`).
    changed: tokio::sync::Notify,
    /// Set once the page's event stream ended (connection closed).
    stream_ended: AtomicBool,
}

/// Appends a record, keeping at most [`HISTORY_CAP`] of the newest.
fn push_capped(records: &mut Vec<(u64, String, String)>, record: (u64, String, String)) {
    if records.len() >= HISTORY_CAP {
        let excess = records.len() + 1 - HISTORY_CAP;
        records.drain(..excess);
    }
    records.push(record);
}

/// Applies a page session's events to its state until the stream ends or
/// the page handle is dropped.
async fn run_event_loop(
    page: std::sync::Weak<JugglerPage>,
    state: Arc<PageState>,
    mut events: UnboundedReceiver<crate::protocol::Event>,
) {
    while let Some(event) = events.recv().await {
        let Some(page) = page.upgrade() else {
            break;
        };
        page.handle_event(event);
        drop(page);
        state.changed.notify_waiters();
    }
    state.stream_ended.store(true, Ordering::Release);
    state.changed.notify_waiters();
}

/// A Juggler page target.
pub struct JugglerPage {
    pub(crate) connection: Arc<Connection>,
    /// Juggler session id for this target.
    pub session_id: String,
    /// Target id.
    pub target_id: String,
    /// Owning browser context id.
    pub browser_context_id: Option<String>,
    state: Arc<PageState>,
    /// `page` tracing span (child of the browser's span).
    span: tracing::Span,
}

impl JugglerPage {
    /// Creates a page handle over an attached target session.
    pub fn new(
        connection: Arc<Connection>,
        session_id: String,
        target_id: String,
        browser_context_id: Option<String>,
        events: UnboundedReceiver<crate::protocol::Event>,
    ) -> Arc<Self> {
        let state = Arc::new(PageState::default());
        let span = tracing::info_span!("page", target = %target_id);
        let page = Arc::new(Self {
            connection,
            session_id,
            target_id,
            browser_context_id,
            state: state.clone(),
            span: span.clone(),
        });
        // Background event task: applies every event to the page state as
        // it arrives (so network/console/screencast/dialog subscribers get
        // events even when no page method is running) and wakes waiters.
        // It holds the page weakly, so dropping the last handle ends it.
        let weak = Arc::downgrade(&page);
        tokio::spawn(tracing::Instrument::instrument(
            run_event_loop(weak, state, events),
            span,
        ));
        page
    }

    /// The `page` tracing span (target id), a child of the browser's span.
    pub fn span(&self) -> &tracing::Span {
        &self.span
    }

    /// The page's current main-frame URL.
    pub fn url(&self) -> Option<String> {
        let main = self.main_frame_id()?;
        self.state.urls.lock().unwrap().get(&main).cloned()
    }

    /// Whether the target was detached from the browser.
    pub fn is_detached(&self) -> bool {
        self.state.detached.load(Ordering::Acquire)
    }

    /// The main frame id, when known.
    pub fn main_frame_id(&self) -> Option<String> {
        let frames = self.state.frames.lock().unwrap();
        frames
            .iter()
            .find(|(_, parent)| parent.is_none())
            .map(|(id, _)| id.clone())
    }

    fn handle_event(&self, event: crate::protocol::Event) {
        // Network and WebSocket events are forwarded to subscribers, not
        // page state.
        if event.method.starts_with("Network.") || event.method.starts_with("Page.webSocket") {
            let mut senders = self.state.network_broadcast.lock().unwrap();
            senders.retain(|sender| {
                let _ = sender.send(event.clone());
                !sender.is_closed()
            });
            return;
        }
        let seq = self.state.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let params = &event.params;
        match event.method.as_str() {
            "Page.frameAttached" => {
                if let Some(attached) = event.decode::<events::FrameAttached>() {
                    self.state
                        .frames
                        .lock()
                        .unwrap()
                        .insert(attached.frame_id, attached.parent_frame_id);
                }
            }
            "Page.frameDetached" => {
                if let Some(events::FrameDetached { frame_id }) = event.decode() {
                    self.state.frames.lock().unwrap().remove(&frame_id);
                    self.state.urls.lock().unwrap().remove(&frame_id);
                    self.state
                        .contexts
                        .lock()
                        .unwrap()
                        .retain(|(_, owner)| owner != &frame_id);
                }
            }
            "Page.navigationCommitted" => {
                let Some(events::NavigationCommitted {
                    frame_id,
                    url,
                    navigation_id,
                }) = event.decode()
                else {
                    return;
                };
                let navigation_id = navigation_id.unwrap_or_default();
                // Unknown frame committing → main frame (Playwright's
                // FrameTree heuristic).
                {
                    let mut frames = self.state.frames.lock().unwrap();
                    frames.entry(frame_id.clone()).or_insert(None);
                }
                self.state
                    .urls
                    .lock()
                    .unwrap()
                    .insert(frame_id.clone(), url);
                // Workers of the navigating frame are torn down
                // (Playwright parity).
                let destroyed: Vec<String> = {
                    let mut workers = self.state.workers.lock().unwrap();
                    let ids: Vec<String> = workers
                        .iter()
                        .filter(|(_, worker)| worker.frame_id == frame_id)
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in &ids {
                        workers.remove(id);
                    }
                    ids
                };
                for worker_id in destroyed {
                    self.broadcast_worker_event(crate::worker::WorkerEvent::Destroyed {
                        worker_id,
                    });
                }
                push_capped(
                    &mut self.state.commits.lock().unwrap(),
                    (seq, frame_id, navigation_id),
                );
            }
            "Page.sameDocumentNavigation" => {
                if let Some(events::SameDocumentNavigation { frame_id, url }) = event.decode() {
                    self.state.urls.lock().unwrap().insert(frame_id, url);
                }
            }
            "Page.eventFired" => {
                if let Some(events::EventFired { frame_id, name }) = event.decode() {
                    push_capped(
                        &mut self.state.lifecycle.lock().unwrap(),
                        (seq, frame_id, name),
                    );
                }
            }
            "Runtime.executionContextCreated" => {
                if let Some(created) = event.decode::<events::ExecutionContextCreated>() {
                    let context_id = created.execution_context_id;
                    let frame_id = created.aux_data.frame_id.unwrap_or_default();
                    let mut contexts = self.state.contexts.lock().unwrap();
                    contexts.retain(|(id, _)| id != &context_id);
                    contexts.push((context_id, frame_id));
                }
            }
            "Runtime.executionContextDestroyed" => {
                if let Some(events::ExecutionContextDestroyed {
                    execution_context_id: context_id,
                }) = event.decode()
                {
                    self.state
                        .contexts
                        .lock()
                        .unwrap()
                        .retain(|(id, _)| id != &context_id);
                }
            }
            "Runtime.executionContextsCleared" => {
                self.state.contexts.lock().unwrap().clear();
            }
            "Page.dialogOpened" => {
                let Some(opened) = event.decode::<events::DialogOpened>() else {
                    return;
                };
                let dialog = Dialog {
                    id: opened.dialog_id,
                    kind: opened.kind,
                    message: opened.message,
                    default_value: opened.default_value,
                };
                self.state
                    .dialogs
                    .lock()
                    .unwrap()
                    .insert(dialog.id.clone(), dialog);
            }
            "Page.dialogClosed" => {
                if let Some(dialog_id) = str_field(params, "dialogId") {
                    self.state.dialogs.lock().unwrap().remove(&dialog_id);
                }
            }
            "Page.screencastFrame" => {
                if let Some(frame) = crate::screencast::decode_frame(params) {
                    let mut senders = self.state.screencast_broadcast.lock().unwrap();
                    senders.retain(|sender| {
                        let _ = sender.send(frame.clone());
                        !sender.is_closed()
                    });
                    // Ack so the browser keeps producing frames
                    // (Playwright parity).
                    let connection = self.connection.clone();
                    let session = self.session_id.clone();
                    tokio::spawn(async move {
                        let _ = connection
                            .send_command(
                                Some(&session),
                                "Page.screencastFrameAck",
                                serde_json::json!({}),
                                DEFAULT_COMMAND_TIMEOUT,
                            )
                            .await;
                    });
                }
            }
            "Page.fileChooserOpened" => {
                if let Some((execution_context_id, object_id)) = decode_file_chooser(params) {
                    let frame_id = self
                        .state
                        .contexts
                        .lock()
                        .unwrap()
                        .iter()
                        .rev()
                        .find(|(id, _)| id == &execution_context_id)
                        .map(|(_, frame)| frame.clone())
                        .unwrap_or_default();
                    self.state
                        .file_choosers
                        .lock()
                        .unwrap()
                        .push(PendingFileChooser {
                            object_id,
                            execution_context_id,
                            frame_id,
                        });
                }
            }
            "Page.workerCreated" => {
                if let Some(worker) = crate::worker::decode_worker_created(params) {
                    self.state
                        .workers
                        .lock()
                        .unwrap()
                        .insert(worker.worker_id.clone(), worker.clone());
                    self.broadcast_worker_event(crate::worker::WorkerEvent::Created(worker));
                }
            }
            "Page.workerDestroyed" => {
                if let Some(worker_id) = crate::worker::decode_worker_id(params) {
                    self.state.workers.lock().unwrap().remove(&worker_id);
                    self.broadcast_worker_event(crate::worker::WorkerEvent::Destroyed {
                        worker_id,
                    });
                }
            }
            "Page.dispatchMessageFromWorker" => {
                if let Some((worker_id, message)) = crate::worker::decode_worker_message(params) {
                    self.broadcast_worker_event(crate::worker::WorkerEvent::Message {
                        worker_id,
                        message,
                    });
                }
            }
            "Runtime.console" => {
                if let Some(message) = crate::console::decode_console(params) {
                    let mut senders = self.state.console_broadcast.lock().unwrap();
                    senders.retain(|sender| {
                        let _ = sender.send(message.clone());
                        !sender.is_closed()
                    });
                }
            }
            "Page.bindingCalled" => {
                if let Some(call) = crate::binding::decode_binding_call(params) {
                    let mut senders = self.state.binding_broadcast.lock().unwrap();
                    senders.retain(|sender| {
                        let _ = sender.send(call.clone());
                        !sender.is_closed()
                    });
                }
            }
            "Page.crashed" => {
                self.state.crashed.store(true, Ordering::Release);
            }
            "Browser.detachedFromTarget"
                if str_field(params, "targetId").as_deref() == Some(&self.target_id) =>
            {
                self.state.detached.store(true, Ordering::Release);
            }
            _ => {}
        }
    }

    /// Fans a worker event out to subscribers, dropping closed ones.
    fn broadcast_worker_event(&self, event: crate::worker::WorkerEvent) {
        let mut senders = self.state.worker_broadcast.lock().unwrap();
        senders.retain(|sender| {
            let _ = sender.send(event.clone());
            !sender.is_closed()
        });
    }

    /// Waits until the predicate holds, re-checking it after every event
    /// the background task applies to the page state.
    pub(crate) async fn wait_until(
        &self,
        mut predicate: impl FnMut() -> bool,
        timeout: Duration,
        what: &str,
    ) -> Result<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            // Register for the next change *before* checking, so an event
            // handled between the check and the await is not missed.
            let notified = self.state.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            if predicate() {
                return Ok(());
            }
            if self.state.stream_ended.load(Ordering::Acquire) {
                return Err(JugglerError::Disconnected);
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(JugglerError::timeout(what, timeout));
            }
            if tokio::time::timeout(remaining, notified).await.is_err() {
                if predicate() {
                    return Ok(());
                }
                return Err(JugglerError::timeout(what, timeout));
            }
        }
    }

    /// Waits for `budget`, giving the browser time to deliver events.
    ///
    /// Events are applied continuously by a background task, so this is
    /// only a settle delay (kept for API compatibility).
    pub async fn pump(&self, budget: Duration) {
        tokio::time::sleep(budget).await;
    }

    /// Unordered snapshot of the attached frames.
    pub(crate) fn frame_infos(&self) -> Vec<crate::frame::FrameInfo> {
        let urls = self.state.urls.lock().unwrap().clone();
        self.state
            .frames
            .lock()
            .unwrap()
            .iter()
            .map(|(id, parent)| crate::frame::FrameInfo {
                id: id.clone(),
                parent_id: parent.clone(),
                url: urls.get(id).cloned(),
            })
            .collect()
    }

    /// Whether `frame` is currently attached.
    pub(crate) fn has_frame(&self, frame: &str) -> bool {
        self.state.frames.lock().unwrap().contains_key(frame)
    }

    /// Closes the page.
    #[tracing::instrument(level = "debug", parent = &self.span, skip(self))]
    pub async fn close(&self) -> Result<()> {
        let _ = self
            .connection
            .call(
                Some(&self.session_id),
                &crate::protocol::commands::ClosePage {
                    run_before_unload: false,
                },
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await;
        Ok(())
    }

    /// Whether the page crashed (`Page.crashed`).
    pub fn is_crashed(&self) -> bool {
        self.state.crashed.load(Ordering::Acquire)
    }

    /// Waits until the page crashes (tab crash renderer).
    pub async fn wait_for_crash(&self, timeout: Duration) -> Result<()> {
        self.wait_until(|| self.is_crashed(), timeout, "page crash")
            .await
    }

    /// Waits until the target is detached (page closed).
    pub async fn wait_for_close(&self, timeout: Duration) -> Result<()> {
        self.wait_until(|| self.is_detached(), timeout, "page close")
            .await
    }
}

fn str_field(params: &Value, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).map(str::to_string)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_file_chooser_events() {
        let (context_id, object_id) =
            decode_file_chooser(&json!({
                "executionContextId": "ctx-1",
                "element": { "type": "object", "subtype": "node", "objectId": "obj-9", "className": "HTMLInputElement" },
            }))
            .unwrap();
        assert_eq!(context_id, "ctx-1");
        assert_eq!(object_id, "obj-9");

        // Missing objectId → ignored.
        assert!(decode_file_chooser(&json!({
            "executionContextId": "ctx-1",
            "element": { "type": "object" },
        }))
        .is_none());
        // Missing context → ignored.
        assert!(decode_file_chooser(&json!({
            "element": { "objectId": "obj-9" },
        }))
        .is_none());
    }
    #[cfg(unix)]
    pub(crate) fn test_page() -> (
        Arc<JugglerPage>,
        tokio::sync::mpsc::UnboundedSender<crate::protocol::Event>,
        tokio::fs::File,
    ) {
        let (connection, feeder) = crate::connection::tests::test_connection();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let page = JugglerPage::new(
            Arc::new(connection),
            "session-1".into(),
            "target-1".into(),
            None,
            rx,
        );
        (page, tx, feeder)
    }

    #[cfg(unix)]
    fn event(method: &str, params: Value) -> crate::protocol::Event {
        crate::protocol::Event {
            method: method.into(),
            params,
            session_id: "session-1".into(),
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn events_apply_without_a_running_page_command() {
        let (page, tx, _feeder) = test_page();
        let mut network = page.network_events();
        tx.send(event("Page.crashed", json!({}))).unwrap();
        tx.send(event("Network.requestFailed", json!({"requestId": "r1"})))
            .unwrap();

        // Nobody calls a page method: the background task still applies
        // the crash and forwards the network event.
        let forwarded = tokio::time::timeout(Duration::from_secs(2), network.events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(forwarded.method, "Network.requestFailed");
        page.wait_for_crash(Duration::from_secs(2)).await.unwrap();
        assert!(page.is_crashed());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn waiters_wake_on_events_and_on_stream_end() {
        let (page, tx, _feeder) = test_page();
        let waiter = {
            let page = page.clone();
            tokio::spawn(async move { page.wait_for_crash(Duration::from_secs(5)).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        tx.send(event("Page.crashed", json!({}))).unwrap();
        tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        // The stream ending turns a pending wait into Disconnected instead
        // of a timeout.
        drop(tx);
        let err = page
            .wait_for_close(Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(err, JugglerError::Disconnected));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tracks_frames_and_their_contexts() {
        let (page, tx, _feeder) = test_page();
        let waiter = {
            let page = page.clone();
            tokio::spawn(async move {
                page.wait_for_frame("widget.example", Duration::from_secs(5))
                    .await
            })
        };
        tx.send(event("Page.frameAttached", json!({"frameId": "main"})))
            .unwrap();
        tx.send(event(
            "Page.frameAttached",
            json!({"frameId": "child", "parentFrameId": "main"}),
        ))
        .unwrap();
        for (frame, url) in [
            ("main", "https://a.example/"),
            ("child", "https://widget.example/x"),
        ] {
            tx.send(event(
                "Page.navigationCommitted",
                json!({"frameId": frame, "url": url, "navigationId": "n"}),
            ))
            .unwrap();
        }
        for (context, frame) in [("ctx-main", "main"), ("ctx-child", "child")] {
            tx.send(event(
                "Runtime.executionContextCreated",
                json!({"executionContextId": context, "auxData": {"frameId": frame}}),
            ))
            .unwrap();
        }

        let frame = tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(frame.id(), "child");
        assert!(!frame.is_main());
        assert_eq!(frame.parent().unwrap().id(), "main");
        assert_eq!(page.main_frame().unwrap().child_frames()[0].id(), "child");
        let ids: Vec<_> = page.frames().into_iter().map(|f| f.id).collect();
        assert_eq!(ids, ["main", "child"]);

        assert_eq!(
            page.execution_context(Some("child")).await.unwrap(),
            "ctx-child"
        );
        assert_eq!(page.execution_context(None).await.unwrap(), "ctx-main");

        tx.send(event("Page.frameDetached", json!({"frameId": "child"})))
            .unwrap();
        page.wait_until(|| frame.is_detached(), Duration::from_secs(2), "detach")
            .await
            .unwrap();
        let err = page.execution_context(Some("child")).await.unwrap_err();
        assert!(err.to_string().contains("detached"), "{err}");
    }

    #[test]
    fn history_is_capped() {
        let mut records = Vec::new();
        for seq in 0..(HISTORY_CAP as u64 + 10) {
            push_capped(&mut records, (seq, "f".into(), "load".into()));
        }
        assert_eq!(records.len(), HISTORY_CAP);
        assert_eq!(records.first().unwrap().0, 10);
        assert_eq!(records.last().unwrap().0, HISTORY_CAP as u64 + 9);
    }
}
