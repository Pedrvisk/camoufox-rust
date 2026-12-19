//! Error type for the Juggler driver.
//!
//! Variants carry structured data (the failing protocol method, the
//! browser's message, the timeout that expired…) so callers can match on
//! them instead of parsing strings:
//!
//! ```
//! use std::time::Duration;
//! use camoufox_juggler::JugglerError;
//!
//! fn retryable(error: &JugglerError) -> bool {
//!     match error {
//!         JugglerError::Timeout { after, .. } => *after < Duration::from_secs(60),
//!         JugglerError::Command { method, .. } if method == "Page.navigate" => true,
//!         other => other.is_stale_context(),
//!     }
//! }
//! # assert!(retryable(&JugglerError::Timeout { operation: "x".into(), after: Duration::from_secs(1) }));
//! ```

use std::time::Duration;

use camoufox_core::error::CamoufoxError;
use serde_json::Value;
use thiserror::Error;

/// Convenience alias.
pub type Result<T> = std::result::Result<T, JugglerError>;

/// Every error raised by the Juggler driver.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum JugglerError {
    /// Underlying camoufox failure (preparation, install, config…).
    #[error("{0}")]
    Camoufox(#[from] CamoufoxError),
    /// The browser rejected a protocol command.
    #[error("{method}: {message}")]
    Command {
        /// Protocol method, e.g. `Page.navigate`.
        method: String,
        /// The browser's error message.
        message: String,
        /// Extra detail the browser attached (often a stack trace).
        data: Option<String>,
    },
    /// JavaScript threw while being evaluated in the page.
    #[error("evaluation failed: {message}")]
    Evaluation {
        /// The exception text.
        message: String,
        /// The thrown value, when the browser serialized it.
        value: Option<Value>,
    },
    /// The browser sent something unexpected (malformed or missing data).
    #[error("juggler protocol error: {0}")]
    Protocol(String),
    /// An operation did not complete in time.
    #[error("timeout after {after:?}: {operation}")]
    Timeout {
        /// What was being waited for.
        operation: String,
        /// The budget that expired.
        after: Duration,
    },
    /// The pipe/connection was closed before the answer arrived.
    #[error("connection closed")]
    Disconnected,
    /// The pipe transport is not available on this OS.
    #[error("unsupported OS for the juggler pipe transport: {0}")]
    UnsupportedOs(String),
    /// IO failure.
    #[error("io error: {0}")]
    Io(String),
}

impl JugglerError {
    /// Builds a [`JugglerError::Timeout`].
    pub fn timeout(operation: impl Into<String>, after: Duration) -> Self {
        Self::Timeout {
            operation: operation.into(),
            after,
        }
    }

    /// Whether this is a [`JugglerError::Timeout`].
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout { .. })
    }

    /// Whether the connection to the browser is gone.
    pub fn is_disconnected(&self) -> bool {
        matches!(self, Self::Disconnected)
    }

    /// The protocol method that failed, for [`JugglerError::Command`].
    pub fn method(&self) -> Option<&str> {
        match self {
            Self::Command { method, .. } => Some(method),
            _ => None,
        }
    }

    /// Whether a navigation destroyed the execution context the command
    /// targeted (safe to retry against the new document).
    pub fn is_stale_context(&self) -> bool {
        let message = match self {
            Self::Command { message, .. } | Self::Protocol(message) => message,
            _ => return false,
        };
        message.contains("execution context")
            || message.contains("destroyed")
            || message.contains("not found")
    }

    /// Decodes a `Runtime.evaluate` `exceptionDetails` object.
    pub(crate) fn from_exception(details: &Value) -> Self {
        Self::Evaluation {
            message: details
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("exception")
                .to_string(),
            value: details.get("value").cloned().filter(|v| !v.is_null()),
        }
    }
}

impl From<std::io::Error> for JugglerError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value.to_string())
    }
}

impl From<serde_json::Error> for JugglerError {
    fn from(value: serde_json::Error) -> Self {
        Self::Protocol(format!("json: {value}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants_render_and_classify() {
        let command = JugglerError::Command {
            method: "Runtime.evaluate".into(),
            message: "Failed to find execution context with id = 7".into(),
            data: None,
        };
        assert_eq!(command.method(), Some("Runtime.evaluate"));
        assert!(command.is_stale_context());
        assert_eq!(
            command.to_string(),
            "Runtime.evaluate: Failed to find execution context with id = 7"
        );

        let timeout = JugglerError::timeout("load event", Duration::from_secs(3));
        assert!(timeout.is_timeout());
        assert_eq!(timeout.to_string(), "timeout after 3s: load event");
        assert!(!timeout.is_stale_context());

        let thrown = JugglerError::from_exception(&serde_json::json!({
            "text": "Error: boom",
            "value": {"message": "boom"},
        }));
        assert!(matches!(
            &thrown,
            JugglerError::Evaluation { value: Some(_), .. }
        ));
        assert_eq!(thrown.to_string(), "evaluation failed: Error: boom");
        assert!(JugglerError::Disconnected.is_disconnected());
    }
}
