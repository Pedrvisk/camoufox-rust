//! Typed protocol events.
//!
//! Decode an incoming [`Event`](super::Event) with
//! [`Event::decode`](super::Event::decode):
//!
//! ```
//! use camoufox_juggler::protocol::{events::FrameAttached, Event};
//!
//! let event = Event {
//!     method: "Page.frameAttached".into(),
//!     params: serde_json::json!({"frameId": "f2", "parentFrameId": "f1"}),
//!     session_id: "s".into(),
//! };
//! let attached = event.decode::<FrameAttached>().unwrap();
//! assert_eq!(attached.parent_frame_id.as_deref(), Some("f1"));
//! ```

use serde::de::DeserializeOwned;
use serde::Deserialize;

/// An event payload with its method name.
pub trait ProtocolEvent: DeserializeOwned {
    /// Protocol method, e.g. `Page.frameAttached`.
    const METHOD: &'static str;
}

macro_rules! event {
    ($ty:ident, $method:literal) => {
        impl ProtocolEvent for $ty {
            const METHOD: &'static str = $method;
        }
    };
}

/// Target description inside `Browser.attachedToTarget`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInfo {
    /// Target id.
    pub target_id: String,
    /// Target type (`page`).
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// Owning context.
    #[serde(default)]
    pub browser_context_id: Option<String>,
    /// Target that opened this one (popups).
    #[serde(default)]
    pub opener_id: Option<String>,
}

/// `Browser.attachedToTarget`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachedToTarget {
    /// Session to address the target with.
    pub session_id: String,
    /// The target.
    pub target_info: TargetInfo,
}
event!(AttachedToTarget, "Browser.attachedToTarget");

/// `Page.frameAttached`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameAttached {
    /// New frame.
    pub frame_id: String,
    /// Its parent (`None` for the main frame).
    #[serde(default)]
    pub parent_frame_id: Option<String>,
}
event!(FrameAttached, "Page.frameAttached");

/// `Page.frameDetached`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameDetached {
    /// Removed frame.
    pub frame_id: String,
}
event!(FrameDetached, "Page.frameDetached");

/// `Page.navigationCommitted`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavigationCommitted {
    /// Navigated frame.
    pub frame_id: String,
    /// New URL.
    #[serde(default)]
    pub url: String,
    /// Matches the id `Page.navigate` returned.
    #[serde(default)]
    pub navigation_id: Option<String>,
}
event!(NavigationCommitted, "Page.navigationCommitted");

/// `Page.sameDocumentNavigation` (history API, fragment changes).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SameDocumentNavigation {
    /// Frame.
    pub frame_id: String,
    /// New URL.
    #[serde(default)]
    pub url: String,
}
event!(SameDocumentNavigation, "Page.sameDocumentNavigation");

/// `Page.eventFired` (`load`, `DOMContentLoaded`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventFired {
    /// Frame.
    pub frame_id: String,
    /// Event name.
    pub name: String,
}
event!(EventFired, "Page.eventFired");

/// `auxData` of an execution context.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionContextAuxData {
    /// Frame the context belongs to.
    #[serde(default)]
    pub frame_id: Option<String>,
    /// World name (empty for the main world).
    #[serde(default)]
    pub name: Option<String>,
}

/// `Runtime.executionContextCreated`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionContextCreated {
    /// New context.
    pub execution_context_id: String,
    /// Frame and world.
    #[serde(default)]
    pub aux_data: ExecutionContextAuxData,
}
event!(ExecutionContextCreated, "Runtime.executionContextCreated");

/// `Runtime.executionContextDestroyed`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionContextDestroyed {
    /// Destroyed context.
    pub execution_context_id: String,
}
event!(
    ExecutionContextDestroyed,
    "Runtime.executionContextDestroyed"
);

/// `Page.dialogOpened`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogOpened {
    /// Dialog id.
    pub dialog_id: String,
    /// `alert`, `confirm`, `prompt` or `beforeunload`.
    #[serde(rename = "type", default)]
    pub kind: String,
    /// Message.
    #[serde(default)]
    pub message: String,
    /// Default prompt value.
    #[serde(default)]
    pub default_value: Option<String>,
}
event!(DialogOpened, "Page.dialogOpened");
