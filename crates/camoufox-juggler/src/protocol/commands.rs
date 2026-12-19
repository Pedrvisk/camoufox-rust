//! Typed protocol commands.
//!
//! Each struct is the `params` object of one Juggler method and names its
//! response type through [`Command`]. Send them with
//! [`Connection::call`](crate::connection::Connection::call):
//!
//! ```no_run
//! # async fn demo(connection: &camoufox_juggler::Connection) -> camoufox_juggler::Result<()> {
//! use camoufox_juggler::protocol::commands::GetInfo;
//! use camoufox_juggler::DEFAULT_COMMAND_TIMEOUT;
//!
//! let info = connection.call(None, &GetInfo {}, DEFAULT_COMMAND_TIMEOUT).await?;
//! println!("{} {}", info.version, info.user_agent);
//! # Ok(())
//! # }
//! ```
//!
//! Input dispatch, screencast, permissions and downloads are typed too.
//! Methods without a struct here can still be sent untyped with
//! [`Connection::send_command`](crate::connection::Connection::send_command).

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dom::{NodeDescription, Quad};

/// A protocol command: its params (`Self`), method name and response.
pub trait Command: Serialize {
    /// Protocol method, e.g. `Page.navigate`.
    const METHOD: &'static str;
    /// The command's `result` object.
    type Response: DeserializeOwned;
}

/// Response of commands that return nothing useful (accepts any payload).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Empty;

impl<'de> Deserialize<'de> for Empty {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(deserializer).map(|_| Empty)
    }
}

macro_rules! command {
    ($ty:ident, $method:literal, $response:ty) => {
        impl Command for $ty {
            const METHOD: &'static str = $method;
            type Response = $response;
        }
    };
}

/// `{name, value}` header entry (`HTTPHeader` in the protocol).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpHeader {
    /// Header name.
    pub name: String,
    /// Header value.
    pub value: String,
}

impl HttpHeader {
    /// Converts `(name, value)` pairs.
    pub fn from_pairs(headers: &[(String, String)]) -> Vec<Self> {
        headers
            .iter()
            .map(|(name, value)| Self {
                name: name.clone(),
                value: value.clone(),
            })
            .collect()
    }
}

/// Width and height in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// A rectangle in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

/// A JavaScript value as the protocol describes it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteObject {
    /// `typeof` of the value.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// Finer type (`node`, `array`, `null`…).
    #[serde(default)]
    pub subtype: Option<String>,
    /// Handle to the object (by-reference evaluations).
    #[serde(default)]
    pub object_id: Option<String>,
    /// The value (by-value evaluations).
    #[serde(default)]
    pub value: Option<Value>,
    /// `NaN`, `Infinity`, `-0`, bigints… which JSON can't carry.
    #[serde(default)]
    pub unserializable_value: Option<String>,
}

/// A thrown exception.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ExceptionDetails {
    /// Exception text.
    #[serde(default)]
    pub text: Option<String>,
    /// Stack trace, when available.
    #[serde(default)]
    pub stack: Option<String>,
    /// The thrown value.
    #[serde(default)]
    pub value: Option<Value>,
}

// -- Browser -------------------------------------------------------------------

/// A Firefox preference set through `Browser.enable`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserPref {
    /// Preference name.
    pub name: String,
    /// Boolean, number or string value.
    pub value: Value,
}

/// `Browser.enable`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Enable {
    /// Attach to pages of the default context (persistent profiles).
    pub attach_to_default_context: bool,
    /// Preferences applied at startup.
    pub user_prefs: Vec<UserPref>,
}
command!(Enable, "Browser.enable", Empty);

/// `Browser.getInfo`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GetInfo {}

/// `Browser.getInfo` result.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserInfo {
    /// Browser version string.
    #[serde(default)]
    pub version: String,
    /// Default user agent.
    #[serde(default)]
    pub user_agent: String,
}
command!(GetInfo, "Browser.getInfo", BrowserInfo);

/// `Browser.createBrowserContext`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBrowserContext {
    /// Remove the context when the client detaches.
    pub remove_on_detach: bool,
}

/// `Browser.createBrowserContext` result.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserContextCreated {
    /// The new context.
    pub browser_context_id: String,
}
command!(
    CreateBrowserContext,
    "Browser.createBrowserContext",
    BrowserContextCreated
);

/// `Browser.removeBrowserContext`: closes the context and its pages.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveBrowserContext {
    /// Context to remove.
    pub browser_context_id: String,
}
command!(RemoveBrowserContext, "Browser.removeBrowserContext", Empty);

/// `Browser.newPage`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPage {
    /// Context to open the page in (default context when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
}

/// `Browser.newPage` result.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageCreated {
    /// The new page's target.
    pub target_id: String,
}
command!(NewPage, "Browser.newPage", PageCreated);

/// `Browser.setBrowserProxy`.
#[derive(Debug, Clone, Serialize)]
pub struct SetBrowserProxy {
    /// `http`, `https`, `socks` or `socks4`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Proxy host.
    pub host: String,
    /// Proxy port.
    pub port: u16,
    /// Hosts that skip the proxy.
    pub bypass: Vec<String>,
    /// Username for proxy authentication.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Password for proxy authentication.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}
command!(SetBrowserProxy, "Browser.setBrowserProxy", Empty);

/// `Browser.setExtraHTTPHeaders` (context-wide headers).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetContextExtraHttpHeaders {
    /// Context (default context when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// Headers added to every request.
    pub headers: Vec<HttpHeader>,
}
command!(
    SetContextExtraHttpHeaders,
    "Browser.setExtraHTTPHeaders",
    Empty
);

/// Credentials answered to HTTP authentication challenges
/// (`HTTPCredentials` in the protocol).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpCredentials {
    /// User name.
    pub username: String,
    /// Password.
    pub password: String,
    /// Only answer challenges from this origin (`https://host:port`);
    /// `None` answers any origin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

impl HttpCredentials {
    /// Credentials sent to any origin that asks.
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
            origin: None,
        }
    }

    /// Restricts the credentials to one origin, e.g. `https://example.com`.
    pub fn for_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }
}

/// `Browser.setHTTPCredentials`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetHttpCredentials {
    /// Context (default context when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// Credentials to answer with; `None` stops answering challenges.
    pub credentials: Option<HttpCredentials>,
}
command!(SetHttpCredentials, "Browser.setHTTPCredentials", Empty);

/// Network state forced by [`SetOnlineOverride`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnlineOverride {
    /// Report the network as online.
    Online,
    /// Report the network as offline: requests fail and
    /// `navigator.onLine` is `false`.
    Offline,
}

/// `Browser.setOnlineOverride`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetOnlineOverride {
    /// Context (default context when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// Forced state; `None` restores the real network state.
    #[serde(rename = "override")]
    pub online_override: Option<OnlineOverride>,
}
command!(SetOnlineOverride, "Browser.setOnlineOverride", Empty);

// -- Browser: permissions & downloads -------------------------------------------

/// `Browser.grantPermissions`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantPermissions {
    /// Context (default context when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// `*` (every origin) or a URL prefix such as `https://example.com`.
    pub origin: String,
    /// Permissions to grant.
    pub permissions: Vec<crate::permission::Permission>,
}
command!(GrantPermissions, "Browser.grantPermissions", Empty);

/// `Browser.resetPermissions`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetPermissions {
    /// Context (default context when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
}
command!(ResetPermissions, "Browser.resetPermissions", Empty);

/// `downloadOptions` of [`SetDownloadOptions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadOptions {
    /// `saveToDisk` or `cancel`.
    pub behavior: String,
    /// Directory downloads are saved to (`saveToDisk` only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloads_dir: Option<String>,
}

/// `Browser.setDownloadOptions`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDownloadOptions {
    /// Context (default context when absent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// Behavior; `None` restores the browser default.
    pub download_options: Option<DownloadOptions>,
}
command!(SetDownloadOptions, "Browser.setDownloadOptions", Empty);

/// `Browser.cancelDownload`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CancelDownload {
    /// Download to cancel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
}
command!(CancelDownload, "Browser.cancelDownload", Empty);

// -- Page ----------------------------------------------------------------------

/// `Page.navigate`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Navigate {
    /// Frame to navigate.
    pub frame_id: String,
    /// Target URL.
    pub url: String,
    /// Referer header.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referer: Option<String>,
}

/// `Page.navigate` result.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Navigated {
    /// Id matching the later `Page.navigationCommitted` (absent for
    /// same-document navigations).
    #[serde(default)]
    pub navigation_id: Option<String>,
}
command!(Navigate, "Page.navigate", Navigated);

/// `Page.reload`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Reload {}
command!(Reload, "Page.reload", Empty);

/// `Page.close`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosePage {
    /// Run `beforeunload` handlers first.
    pub run_before_unload: bool,
}
command!(ClosePage, "Page.close", Empty);

/// `Page.bringToFront`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BringToFront {}
command!(BringToFront, "Page.bringToFront", Empty);

/// `Page.setViewportSize` (`None` restores the window's size).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetViewportSize {
    /// New viewport.
    pub viewport_size: Option<Size>,
}
command!(SetViewportSize, "Page.setViewportSize", Empty);

/// `Page.screenshot`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    /// `image/png` or `image/jpeg`.
    pub mime_type: String,
    /// Area to capture.
    pub clip: Rect,
}

/// `Page.screenshot` result.
#[derive(Debug, Clone, Deserialize)]
pub struct ScreenshotData {
    /// Base64-encoded image.
    pub data: String,
}
command!(Screenshot, "Page.screenshot", ScreenshotData);

/// `Page.getContentQuads`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetContentQuads {
    /// Frame owning the element.
    pub frame_id: String,
    /// The element.
    pub object_id: String,
}

/// `Page.getContentQuads` result.
#[derive(Debug, Clone, Deserialize)]
pub struct ContentQuads {
    /// The element's layout boxes, in top-level viewport coordinates.
    pub quads: Vec<Quad>,
}
command!(GetContentQuads, "Page.getContentQuads", ContentQuads);

/// `Page.scrollIntoViewIfNeeded`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollIntoViewIfNeeded {
    /// Frame owning the element.
    pub frame_id: String,
    /// The element.
    pub object_id: String,
}
command!(ScrollIntoViewIfNeeded, "Page.scrollIntoViewIfNeeded", Empty);

/// `Page.describeNode`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescribeNode {
    /// Frame owning the node.
    pub frame_id: String,
    /// The node.
    pub object_id: String,
}
command!(DescribeNode, "Page.describeNode", NodeDescription);

/// `Page.adoptNode`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptNode {
    /// Frame owning the node.
    pub frame_id: String,
    /// The node.
    pub object_id: String,
    /// Context to adopt it into.
    pub execution_context_id: String,
}

/// `Page.adoptNode` result.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptedNode {
    /// The node in the target context (`None` when detached).
    #[serde(default)]
    pub remote_object: Option<RemoteObject>,
}
command!(AdoptNode, "Page.adoptNode", AdoptedNode);

/// `Page.setFileInputFiles`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetFileInputFiles {
    /// Frame owning the input.
    pub frame_id: String,
    /// The `<input type=file>`.
    pub object_id: String,
    /// Absolute paths.
    pub files: Vec<String>,
}
command!(SetFileInputFiles, "Page.setFileInputFiles", Empty);

/// `Page.insertText`.
#[derive(Debug, Clone, Serialize)]
pub struct InsertText {
    /// Text inserted at the caret.
    pub text: String,
}
command!(InsertText, "Page.insertText", Empty);

// -- Page: input ----------------------------------------------------------------

/// `Page.dispatchMouseEvent`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchMouseEvent {
    /// `mousedown`, `mousemove` or `mouseup`.
    #[serde(rename = "type")]
    pub kind: String,
    /// DOM button code (0 left, 1 middle, 2 right).
    pub button: u64,
    /// X (CSS pixels).
    pub x: f64,
    /// Y (CSS pixels).
    pub y: f64,
    /// Modifier bit mask.
    pub modifiers: u64,
    /// Click count.
    pub click_count: u64,
    /// Bit mask of pressed buttons.
    pub buttons: u64,
}
command!(DispatchMouseEvent, "Page.dispatchMouseEvent", Empty);

/// `Page.dispatchKeyEvent`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchKeyEvent {
    /// `keydown` or `keyup`.
    #[serde(rename = "type")]
    pub kind: String,
    /// `key` value.
    pub key: String,
    /// Virtual key code.
    pub key_code: u64,
    /// Key location.
    pub location: u64,
    /// `code` value.
    pub code: String,
    /// Auto-repeat.
    pub repeat: bool,
    /// Modifier bit mask.
    pub modifiers: u64,
    /// Text inserted by the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}
command!(DispatchKeyEvent, "Page.dispatchKeyEvent", Empty);

/// `Page.dispatchWheelEvent`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchWheelEvent {
    /// X (CSS pixels).
    pub x: f64,
    /// Y (CSS pixels).
    pub y: f64,
    /// Horizontal delta.
    pub delta_x: f64,
    /// Vertical delta.
    pub delta_y: f64,
    /// Z delta.
    pub delta_z: f64,
    /// Modifier bit mask.
    pub modifiers: u64,
}
command!(DispatchWheelEvent, "Page.dispatchWheelEvent", Empty);

/// `Page.dispatchTapEvent`.
#[derive(Debug, Clone, Serialize)]
pub struct DispatchTapEvent {
    /// X (CSS pixels).
    pub x: f64,
    /// Y (CSS pixels).
    pub y: f64,
    /// Modifier bit mask.
    pub modifiers: u64,
}
command!(DispatchTapEvent, "Page.dispatchTapEvent", Empty);

/// `Page.dispatchTouchEvent`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchTouchEvent {
    /// `touchStart`, `touchMove`, `touchEnd` or `touchCancel`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Touch points.
    pub touch_points: Vec<crate::input::TouchPoint>,
    /// Modifier bit mask.
    pub modifiers: u64,
}

/// `Page.dispatchTouchEvent` result.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchDispatched {
    /// The page called `preventDefault()`.
    #[serde(default)]
    pub default_prevented: bool,
}
command!(
    DispatchTouchEvent,
    "Page.dispatchTouchEvent",
    TouchDispatched
);

// -- Page: screencast -------------------------------------------------------------

/// `Page.startScreencast`.
#[derive(Debug, Clone, Serialize)]
pub struct StartScreencast {
    /// Frame width.
    pub width: u64,
    /// Frame height.
    pub height: u64,
    /// JPEG quality (0-100).
    pub quality: u64,
}
command!(StartScreencast, "Page.startScreencast", Empty);

/// `Page.stopScreencast`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StopScreencast {}
command!(StopScreencast, "Page.stopScreencast", Empty);

/// `Page.screencastFrameAck`: lets the browser send the next frame.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ScreencastFrameAck {}
command!(ScreencastFrameAck, "Page.screencastFrameAck", Empty);

// -- Runtime -------------------------------------------------------------------

/// `Runtime.evaluate`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluate {
    /// Context to run in.
    pub execution_context_id: String,
    /// JavaScript expression.
    pub expression: String,
    /// Serialize the result instead of returning a handle.
    pub return_by_value: bool,
}

/// `Runtime.evaluate` result.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluated {
    /// The value or handle.
    #[serde(default)]
    pub result: Option<RemoteObject>,
    /// Set when the expression threw.
    #[serde(default)]
    pub exception_details: Option<ExceptionDetails>,
}
command!(Evaluate, "Runtime.evaluate", Evaluated);

// -- Network -------------------------------------------------------------------

/// `Network.setRequestInterception`.
#[derive(Debug, Clone, Serialize)]
pub struct SetRequestInterception {
    /// Pause requests until they are continued, fulfilled or aborted.
    pub enabled: bool,
}
command!(
    SetRequestInterception,
    "Network.setRequestInterception",
    Empty
);

/// `Network.setExtraHTTPHeaders` (page-level headers).
#[derive(Debug, Clone, Serialize)]
pub struct SetExtraHttpHeaders {
    /// Headers added to the page's requests.
    pub headers: Vec<HttpHeader>,
}
command!(SetExtraHttpHeaders, "Network.setExtraHTTPHeaders", Empty);

/// `Network.getResponseBody`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetResponseBody {
    /// Request whose response body to read.
    pub request_id: String,
}

/// `Network.getResponseBody` result.
#[derive(Debug, Clone, Deserialize)]
pub struct ResponseBody {
    /// Base64-encoded body.
    #[serde(default)]
    pub base64body: String,
    /// The body was evicted from the cache.
    #[serde(default)]
    pub evicted: bool,
}
command!(GetResponseBody, "Network.getResponseBody", ResponseBody);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn params_serialize_in_camel_case() {
        let value = serde_json::to_value(Evaluate {
            execution_context_id: "c1".into(),
            expression: "1+1".into(),
            return_by_value: true,
        })
        .unwrap();
        assert_eq!(
            value,
            json!({"executionContextId": "c1", "expression": "1+1", "returnByValue": true})
        );
        assert_eq!(serde_json::to_value(NewPage::default()).unwrap(), json!({}));
        assert_eq!(
            serde_json::to_value(SetBrowserProxy {
                kind: "socks".into(),
                host: "h".into(),
                port: 1,
                bypass: vec![],
                username: None,
                password: Some("p".into()),
            })
            .unwrap(),
            json!({"type": "socks", "host": "h", "port": 1, "bypass": [], "password": "p"})
        );
        assert_eq!(
            serde_json::to_value(SetViewportSize {
                viewport_size: None
            })
            .unwrap(),
            json!({"viewportSize": null})
        );
        assert_eq!(<Navigate as Command>::METHOD, "Page.navigate");
        assert_eq!(
            serde_json::to_value(SetOnlineOverride {
                browser_context_id: Some("ctx".into()),
                online_override: Some(OnlineOverride::Offline),
            })
            .unwrap(),
            json!({"browserContextId": "ctx", "override": "offline"})
        );
        assert_eq!(
            serde_json::to_value(SetOnlineOverride {
                browser_context_id: None,
                online_override: None,
            })
            .unwrap(),
            json!({"override": null})
        );
        assert_eq!(
            serde_json::to_value(SetHttpCredentials {
                browser_context_id: None,
                credentials: Some(HttpCredentials::new("a", "b").for_origin("https://x.test")),
            })
            .unwrap(),
            json!({"credentials": {"username": "a", "password": "b", "origin": "https://x.test"}})
        );
    }

    #[test]
    fn input_and_browser_commands_keep_the_wire_shape() {
        assert_eq!(
            serde_json::to_value(DispatchMouseEvent {
                kind: "mousedown".into(),
                button: 0,
                x: 1.5,
                y: 2.0,
                modifiers: 8,
                click_count: 1,
                buttons: 1,
            })
            .unwrap(),
            json!({"type": "mousedown", "button": 0, "x": 1.5, "y": 2.0,
                   "modifiers": 8, "clickCount": 1, "buttons": 1})
        );
        assert_eq!(
            serde_json::to_value(DispatchKeyEvent {
                kind: "keydown".into(),
                key: "a".into(),
                key_code: 65,
                location: 0,
                code: "KeyA".into(),
                repeat: false,
                modifiers: 0,
                text: None,
            })
            .unwrap(),
            json!({"type": "keydown", "key": "a", "keyCode": 65, "location": 0,
                   "code": "KeyA", "repeat": false, "modifiers": 0})
        );
        assert_eq!(
            serde_json::to_value(DispatchWheelEvent {
                x: 0.0,
                y: 0.0,
                delta_x: 0.0,
                delta_y: -600.0,
                delta_z: 0.0,
                modifiers: 0,
            })
            .unwrap(),
            json!({"x": 0.0, "y": 0.0, "deltaX": 0.0, "deltaY": -600.0,
                   "deltaZ": 0.0, "modifiers": 0})
        );
        assert_eq!(
            serde_json::to_value(DispatchTouchEvent {
                kind: "touchStart".into(),
                touch_points: vec![crate::input::TouchPoint { x: 1.0, y: 2.0 }],
                modifiers: 0,
            })
            .unwrap(),
            json!({"type": "touchStart", "touchPoints": [{"x": 1.0, "y": 2.0}], "modifiers": 0})
        );
        let touched: TouchDispatched =
            serde_json::from_value(json!({"defaultPrevented": true})).unwrap();
        assert!(touched.default_prevented);
        assert!(
            !serde_json::from_value::<TouchDispatched>(json!({}))
                .unwrap()
                .default_prevented
        );
        assert_eq!(
            serde_json::to_value(StartScreencast {
                width: 800,
                height: 600,
                quality: 80
            })
            .unwrap(),
            json!({"width": 800, "height": 600, "quality": 80})
        );
        assert_eq!(serde_json::to_value(StopScreencast {}).unwrap(), json!({}));
        assert_eq!(
            <ScreencastFrameAck as Command>::METHOD,
            "Page.screencastFrameAck"
        );
        assert_eq!(
            serde_json::to_value(GrantPermissions {
                browser_context_id: None,
                origin: "*".into(),
                permissions: vec![crate::permission::Permission::Geolocation],
            })
            .unwrap(),
            json!({"origin": "*", "permissions": ["geo"]})
        );
        assert_eq!(
            serde_json::to_value(SetDownloadOptions {
                browser_context_id: None,
                download_options: None,
            })
            .unwrap(),
            json!({"downloadOptions": null})
        );
    }

    #[test]
    fn responses_deserialize() {
        let evaluated: Evaluated = serde_json::from_value(json!({
            "result": {"type": "number", "unserializableValue": "NaN"}
        }))
        .unwrap();
        let result = evaluated.result.unwrap();
        assert_eq!(result.kind.as_deref(), Some("number"));
        assert_eq!(result.unserializable_value.as_deref(), Some("NaN"));
        assert!(evaluated.exception_details.is_none());

        let quads: ContentQuads = serde_json::from_value(json!({"quads": [{
            "p1": {"x": 0, "y": 0}, "p2": {"x": 10, "y": 0},
            "p3": {"x": 10, "y": 10}, "p4": {"x": 0, "y": 10}
        }]}))
        .unwrap();
        assert_eq!(quads.quads[0].center().x, 5.0);

        let _: Empty = serde_json::from_value(json!({})).unwrap();
        let _: Empty = serde_json::from_value(Value::Null).unwrap();
        let body: ResponseBody =
            serde_json::from_value(json!({"base64body": "aGk=", "evicted": false})).unwrap();
        assert_eq!(body.base64body, "aGk=");
    }
}
