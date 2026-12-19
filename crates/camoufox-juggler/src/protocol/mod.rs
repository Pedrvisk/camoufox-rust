//! Wire protocol types (JSON messages over the NUL-delimited pipe).
//!
//! Reference: `chrome://juggler/content/protocol/Protocol.js` inside the
//! Camoufox/Firefox omni.ja. [`commands`] types the params and results of
//! the commands this driver relies on and [`events`] the page events that
//! drive its state; anything else can still be sent and read as raw
//! [`serde_json::Value`]s.

use serde_json::Value;

pub mod commands;
pub mod events;

/// Root-session id (commands without a `sessionId` field).
pub const ROOT_SESSION: &str = "";

/// Sentinel id Playwright uses for fire-and-forget `Browser.close`.
pub const BROWSER_CLOSE_MESSAGE_ID: i64 = -9999;

/// Builds a request frame (without the trailing NUL).
pub fn request_frame(id: i64, session_id: Option<&str>, method: &str, params: Value) -> Value {
    let mut message = serde_json::json!({
        "id": id,
        "method": method,
        "params": params,
    });
    if let Some(session) = session_id.filter(|s| !s.is_empty()) {
        message["sessionId"] = Value::String(session.to_string());
    }
    message
}

/// An incoming protocol event (`{method, params, sessionId}`).
#[derive(Debug, Clone)]
pub struct Event {
    /// Event name, e.g. `Page.navigationCommitted`.
    pub method: String,
    /// Event payload.
    pub params: Value,
    /// Session the event belongs to (root session when absent).
    pub session_id: String,
}

impl Event {
    /// Decodes the payload as `E` when the event is `E::METHOD`.
    pub fn decode<E: events::ProtocolEvent>(&self) -> Option<E> {
        if self.method != E::METHOD {
            return None;
        }
        match serde_json::from_value(self.params.clone()) {
            Ok(event) => Some(event),
            Err(error) => {
                tracing::debug!(method = E::METHOD, %error, "malformed event");
                None
            }
        }
    }
}

/// Extracts the error payload of a response, when present.
pub fn response_error(response: &Value) -> Option<String> {
    response.get("error").map(|error| {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        match error.get("data").and_then(Value::as_str) {
            Some(data) => format!("{message}\n{data}"),
            None => message.to_string(),
        }
    })
}

/// Splits a response error into its message and optional `data`.
pub fn response_error_parts(response: &Value) -> Option<(String, Option<String>)> {
    response.get("error").map(|error| {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error")
            .to_string();
        let data = error
            .get("data")
            .and_then(Value::as_str)
            .map(str::to_string);
        (message, data)
    })
}

/// Extracts the result payload of a response (defaults to null).
pub fn response_result(response: &Value) -> Value {
    response.get("result").cloned().unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_frames() {
        let frame = request_frame(7, None, "Browser.getInfo", serde_json::json!({}));
        assert_eq!(frame["id"], 7);
        assert_eq!(frame["method"], "Browser.getInfo");
        assert!(frame.get("sessionId").is_none());

        let frame = request_frame(8, Some("sess-1"), "Page.reload", serde_json::json!({}));
        assert_eq!(frame["sessionId"], "sess-1");
    }

    #[test]
    fn http_headers_are_name_value_objects() {
        let headers = commands::HttpHeader::from_pairs(&[("X-Test".into(), "1".into())]);
        assert_eq!(
            serde_json::to_value(headers).unwrap(),
            serde_json::json!([{"name": "X-Test", "value": "1"}])
        );
    }

    #[test]
    fn events_decode_by_method() {
        let event = Event {
            method: "Runtime.executionContextCreated".into(),
            params: serde_json::json!({"executionContextId": "c1", "auxData": {"frameId": "f1"}}),
            session_id: "s".into(),
        };
        let created = event.decode::<events::ExecutionContextCreated>().unwrap();
        assert_eq!(created.aux_data.frame_id.as_deref(), Some("f1"));
        assert!(event.decode::<events::FrameAttached>().is_none());
    }

    #[test]
    fn response_extraction() {
        let ok = serde_json::json!({"id": 1, "result": {"version": "x"}});
        assert!(response_error(&ok).is_none());
        assert_eq!(response_result(&ok)["version"], "x");

        let err = serde_json::json!({"id": 1, "error": {"message": "boom", "data": "stack"}});
        let message = response_error(&err).unwrap();
        assert!(message.contains("boom"));
        assert!(message.contains("stack"));
    }
}
