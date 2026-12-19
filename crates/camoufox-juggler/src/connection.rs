//! Connection: request/response correlation and event fan-out.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot};

use crate::error::{JugglerError, Result};
use crate::protocol::{self, Event, ROOT_SESSION};

/// Maximum buffered events for sessions without a subscriber yet.
const BACKLOG_CAP: usize = 4096;

/// Largest frame accepted without a terminating NUL (full-page
/// screenshots travel base64-encoded, so this is generous).
const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;

/// Boxed write half of the transport.
type Writer = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

/// Default per-command timeout.
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

struct ConnectionInner {
    writer: tokio::sync::Mutex<Writer>,
    next_id: AtomicI64,
    pending: Mutex<HashMap<i64, oneshot::Sender<Value>>>,
    subscribers: Mutex<HashMap<String, tokio::sync::mpsc::UnboundedSender<Event>>>,
    backlog: Mutex<VecDeque<Event>>,
    closed: AtomicBool,
}

/// A live Juggler connection over the pipe transport.
pub struct Connection {
    inner: Arc<ConnectionInner>,
}

impl Connection {
    /// Starts the reader loop over the transport's pipe ends (any async
    /// byte streams: Unix pipes, Windows pipe handles, test doubles).
    pub fn new<W, R>(write: W, read: R) -> Self
    where
        W: tokio::io::AsyncWrite + Send + Unpin + 'static,
        R: tokio::io::AsyncRead + Send + Unpin + 'static,
    {
        let inner = Arc::new(ConnectionInner {
            writer: tokio::sync::Mutex::new(Box::new(write)),
            next_id: AtomicI64::new(0),
            pending: Mutex::new(HashMap::new()),
            subscribers: Mutex::new(HashMap::new()),
            backlog: Mutex::new(VecDeque::new()),
            closed: AtomicBool::new(false),
        });
        let reader_inner = inner.clone();
        // The reader task logs under the span that created the connection
        // (the driver's `browser` span).
        tokio::spawn(tracing::Instrument::in_current_span(async move {
            read_loop(read, reader_inner).await;
        }));
        Self { inner }
    }

    /// Whether the connection is closed.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// Subscribes to a session's events (root session for browser events).
    ///
    /// Events that arrived before subscribing are replayed in order.
    pub fn subscribe(&self, session_id: &str) -> mpsc::UnboundedReceiver<Event> {
        let (tx, rx) = mpsc::unbounded_channel();
        {
            let mut subscribers = self.inner.subscribers.lock().unwrap();
            // Checked under the lock: the reader marks the connection closed
            // before clearing `subscribers`, so a subscriber registered here
            // is either cleared by the reader or never registered at all
            // (its stream then ends right after the backlog replay).
            if !self.is_closed() {
                subscribers.insert(session_id.to_string(), tx.clone());
            }
            // Replay backlog for this session, preserving order.
            let mut backlog = self.inner.backlog.lock().unwrap();
            let mut remaining = VecDeque::new();
            while let Some(event) = backlog.pop_front() {
                if event.session_id == session_id {
                    let _ = tx.send(event);
                } else {
                    remaining.push_back(event);
                }
            }
            *backlog = remaining;
        }
        rx
    }

    /// Sends a command and awaits its result.
    pub async fn send_command(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        if self.is_closed() {
            return Err(JugglerError::Disconnected);
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.inner.pending.lock().unwrap().insert(id, tx);
        tracing::trace!(id, method, session = session_id.unwrap_or(""), "command");
        let message = protocol::request_frame(id, session_id, method, params);
        if let Err(e) = write_frame(&self.inner, &message).await {
            self.inner.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(response)) => {
                if let Some((message, data)) = protocol::response_error_parts(&response) {
                    Err(JugglerError::Command {
                        method: method.to_string(),
                        message,
                        data,
                    })
                } else {
                    Ok(protocol::response_result(&response))
                }
            }
            Ok(Err(_)) => Err(JugglerError::Disconnected),
            Err(_) => {
                self.inner.pending.lock().unwrap().remove(&id);
                tracing::debug!(id, method, ?timeout, "command timed out");
                Err(JugglerError::timeout(method, timeout))
            }
        }
    }

    /// Sends a typed command (see [`protocol::commands`]) and decodes its
    /// result.
    pub async fn call<C: protocol::commands::Command>(
        &self,
        session_id: Option<&str>,
        command: &C,
        timeout: Duration,
    ) -> Result<C::Response> {
        let params = serde_json::to_value(command)?;
        let result = self
            .send_command(session_id, C::METHOD, params, timeout)
            .await?;
        serde_json::from_value(result).map_err(|error| {
            JugglerError::Protocol(format!("{}: unexpected result: {error}", C::METHOD))
        })
    }

    /// Sends a command without waiting for (or registering) its response.
    ///
    /// Used for `Browser.close`, whose response is dropped by the browser
    /// while tearing the pipe down (Playwright's `kBrowserCloseMessageId`).
    pub async fn send_notification(&self, method: &str, params: Value) -> Result<()> {
        if self.is_closed() {
            return Ok(());
        }
        let id = protocol::BROWSER_CLOSE_MESSAGE_ID;
        let message = protocol::request_frame(id, None, method, params);
        // Best effort: ignore write errors after teardown starts.
        let _ = write_frame(&self.inner, &message).await;
        Ok(())
    }

    /// Marks the connection closed (shutdown path) and ends every event
    /// stream handed out by [`Connection::subscribe`].
    pub fn mark_closed(&self) {
        self.inner.closed.store(true, Ordering::Release);
        self.inner.subscribers.lock().unwrap().clear();
    }
}

async fn write_frame(inner: &ConnectionInner, message: &Value) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut frame = serde_json::to_string(message)?.into_bytes();
    frame.push(b'\0');
    let mut writer = inner.writer.lock().await;
    writer
        .write_all(&frame)
        .await
        .map_err(|e| JugglerError::Io(format!("pipe write: {e}")))?;
    writer
        .flush()
        .await
        .map_err(|e| JugglerError::Io(format!("pipe flush: {e}")))?;
    Ok(())
}

/// Splits the NUL-delimited byte stream into frames.
///
/// Each byte is scanned once: `scanned` remembers where the previous
/// search stopped, and consumed frames are removed in one `drain` per
/// read instead of one per frame.
#[derive(Default)]
struct FrameBuffer {
    buffer: Vec<u8>,
    scanned: usize,
}

impl FrameBuffer {
    /// Appends `bytes` and calls `on_frame` for every complete, non-empty
    /// frame. Returns `false` when an unterminated frame grew past
    /// `max_frame` (the partial frame is then discarded).
    fn push(&mut self, bytes: &[u8], max_frame: usize, mut on_frame: impl FnMut(&[u8])) -> bool {
        self.buffer.extend_from_slice(bytes);
        let mut start = 0;
        let mut search = self.scanned;
        while let Some(offset) = self.buffer[search..].iter().position(|&b| b == 0) {
            let end = search + offset;
            if end > start {
                on_frame(&self.buffer[start..end]);
            }
            start = end + 1;
            search = start;
        }
        if start > 0 {
            self.buffer.drain(..start);
        }
        self.scanned = self.buffer.len();
        if self.buffer.len() > max_frame {
            self.buffer.clear();
            self.scanned = 0;
            return false;
        }
        true
    }
}

async fn read_loop<R>(mut reader: R, inner: Arc<ConnectionInner>)
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut frames = FrameBuffer::default();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                let within_limit =
                    frames.push(
                        &chunk[..n],
                        MAX_FRAME_BYTES,
                        |frame| match serde_json::from_slice::<Value>(frame) {
                            Ok(message) => dispatch(inner.clone(), message),
                            Err(e) => tracing::warn!("juggler: unparseable frame: {e}"),
                        },
                    );
                if !within_limit {
                    tracing::error!("juggler: oversized frame without NUL, dropping");
                }
            }
            Err(e) => {
                tracing::debug!("juggler: pipe read error: {e}");
                break;
            }
        }
    }
    inner.closed.store(true, Ordering::Release);
    // Drop every event sender so subscribers see the end of their stream
    // (`recv()` → `None`) instead of waiting for a timeout.
    inner.subscribers.lock().unwrap().clear();
    let pending: Vec<oneshot::Sender<Value>> = {
        let mut map = inner.pending.lock().unwrap();
        map.drain().map(|(_, sender)| sender).collect()
    };
    for sender in pending {
        let _ = sender.send(serde_json::json!({"error": {"message": "connection closed"}}));
    }
}

fn dispatch(inner: Arc<ConnectionInner>, message: Value) {
    // Response: has "id" and no "method".
    if message.get("method").is_none() {
        if let Some(id) = message.get("id").and_then(Value::as_i64) {
            if let Some(sender) = inner.pending.lock().unwrap().remove(&id) {
                let _ = sender.send(message);
            }
            return;
        }
        tracing::warn!("juggler: malformed message without id/method");
        return;
    }

    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let session_id = message
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or(ROOT_SESSION)
        .to_string();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let event = Event {
        method,
        params,
        session_id: session_id.clone(),
    };

    // Keep the subscribers lock while touching the backlog: `subscribe`
    // takes the same locks in the same order, so an event is either routed
    // to a subscriber or backlogged *before* that subscriber drains the
    // backlog, never stranded in between.
    let subscribers = inner.subscribers.lock().unwrap();
    match subscribers.get(&session_id) {
        Some(sender) => {
            let _ = sender.send(event);
        }
        None => {
            let mut backlog = inner.backlog.lock().unwrap();
            if backlog.len() >= BACKLOG_CAP {
                tracing::warn!("juggler: event backlog full, dropping oldest events");
                backlog.pop_front();
            }
            backlog.push_back(event);
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    /// A connection whose browser side is driven by the test: returns the
    /// connection and the writer feeding its read loop.
    pub(crate) fn test_connection() -> (Connection, tokio::fs::File) {
        let (to_conn_read, to_conn_write) = nix::unistd::pipe().unwrap();
        let (_from_conn_read, from_conn_write) = nix::unistd::pipe().unwrap();
        // Keep the read end of the command pipe alive for the test's
        // duration by leaking it (writes would otherwise fail with EPIPE).
        std::mem::forget(_from_conn_read);
        let connection = Connection::new(
            tokio::net::unix::pipe::Sender::from_owned_fd(from_conn_write).unwrap(),
            tokio::net::unix::pipe::Receiver::from_owned_fd(to_conn_read).unwrap(),
        );
        let feeder = tokio::fs::File::from(std::fs::File::from(to_conn_write));
        (connection, feeder)
    }

    async fn send_event(feeder: &mut tokio::fs::File, session: &str, method: &str) {
        let frame = serde_json::json!({"method": method, "sessionId": session, "params": {}});
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(0);
        feeder.write_all(&bytes).await.unwrap();
        feeder.flush().await.unwrap();
    }

    #[test]
    fn frame_buffer_splits_across_reads() {
        let mut frames = FrameBuffer::default();
        let mut seen: Vec<String> = Vec::new();
        let mut collect = |bytes: &[u8]| seen.push(String::from_utf8(bytes.to_vec()).unwrap());
        assert!(frames.push(b"{\"a\":1}\0{\"b\"", 1024, &mut collect));
        assert!(frames.push(b":2}\0\0{\"c\":3}\0", 1024, &mut collect));
        assert!(frames.push(b"{\"d\"", 1024, &mut collect));
        assert_eq!(seen, ["{\"a\":1}", "{\"b\":2}", "{\"c\":3}"]);
        assert_eq!(frames.buffer, b"{\"d\"");
        assert_eq!(frames.scanned, frames.buffer.len());

        // An unterminated frame past the limit is dropped; the stream
        // recovers at the next NUL-delimited frame.
        let mut frames = FrameBuffer::default();
        let mut seen = 0;
        assert!(!frames.push(&[b'x'; 32], 16, |_| seen += 1));
        assert!(frames.push(b"\0{}\0", 16, |_| seen += 1));
        assert_eq!(seen, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn early_events_are_replayed_then_routed() {
        let (connection, mut feeder) = test_connection();
        send_event(&mut feeder, "s1", "Early.one").await;
        send_event(&mut feeder, "s1", "Early.two").await;
        // Let the reader backlog both events.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut events = connection.subscribe("s1");
        send_event(&mut feeder, "s1", "Late.three").await;
        for expected in ["Early.one", "Early.two", "Late.three"] {
            let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(event.method, expected);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn subscribers_see_end_of_stream_when_pipe_closes() {
        let (connection, feeder) = test_connection();
        let mut events = connection.subscribe("s1");
        drop(feeder);
        let end = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("stream should end, not hang");
        assert!(end.is_none());
        assert!(connection.is_closed());
        // Subscribing after close yields a finished stream right away.
        let mut late = connection.subscribe("s2");
        assert!(late.recv().await.is_none());
    }
}
