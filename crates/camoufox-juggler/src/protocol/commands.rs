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
//! Every command the crate sends has a struct here: input dispatch,
//! screencast, permissions, downloads, cookies, interception, dialogs,
//! bindings and workers included. Other methods can still be sent untyped with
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

/// `Page.dispatchKeyEvent`. Modifier state comes from the modifier keys
/// pressed before (there is no `modifiers` field).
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

// -- Browser: cookies and cache ---------------------------------------------------

/// A cookie as `Browser.getCookies` returns it and `Browser.setCookies`
/// takes it.
///
/// Fields the protocol leaves out stay `None` and are not sent. Fields this
/// struct does not name are kept in `extra`, so a cookie read from the
/// browser can be written back unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    /// Cookie name.
    pub name: String,
    /// Cookie value.
    pub value: String,
    /// URL the cookie is set for (setCookies only; implies domain and path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Domain (a leading dot matches subdomains).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Expiry as seconds since the Unix epoch; `-1` or `None` for a session cookie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
    /// Not readable from JavaScript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_only: Option<bool>,
    /// Sent only over HTTPS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secure: Option<bool>,
    /// `Strict`, `Lax` or `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    /// Other fields the browser reported (`size`, `session`, ...).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl Cookie {
    /// A cookie for `url` (domain and path are derived by the browser).
    pub fn for_url(
        name: impl Into<String>,
        value: impl Into<String>,
        url: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            url: Some(url.into()),
            ..Self::default()
        }
    }

    /// A cookie for `domain` and `path`.
    pub fn for_domain(
        name: impl Into<String>,
        value: impl Into<String>,
        domain: impl Into<String>,
        path: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            domain: Some(domain.into()),
            path: Some(path.into()),
            ..Self::default()
        }
    }
}

/// `Browser.getCookies`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetCookies {
    /// Context to read (default context when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
}

/// `Browser.getCookies` result.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Cookies {
    /// Every cookie in the context.
    #[serde(default)]
    pub cookies: Vec<Cookie>,
}
command!(GetCookies, "Browser.getCookies", Cookies);

/// `Browser.setCookies`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetCookies {
    /// Context to write (default context when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// Cookies to add or replace.
    pub cookies: Vec<Cookie>,
}
command!(SetCookies, "Browser.setCookies", Empty);

/// `Browser.clearCookies`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearCookies {
    /// Context to clear (default context when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
}
command!(ClearCookies, "Browser.clearCookies", Empty);

/// `Browser.clearCache`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ClearCache {}
command!(ClearCache, "Browser.clearCache", Empty);

/// `Browser.setCacheDisabled`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetCacheDisabled {
    /// Context (default context when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// Bypass the HTTP cache.
    pub cache_disabled: bool,
}
command!(SetCacheDisabled, "Browser.setCacheDisabled", Empty);

/// `Browser.setTouchOverride`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetTouchOverride {
    /// Context (default context when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<String>,
    /// Touch support; sent as `null` when `None`, which clears the override.
    pub has_touch: Option<bool>,
}
command!(SetTouchOverride, "Browser.setTouchOverride", Empty);

// -- Page: scripts, bindings, dialogs, workers, media -------------------------------

/// One entry of [`SetInitScripts`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitScript {
    /// JavaScript run before any page script.
    pub script: String,
    /// Isolated world to run in (the main world when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_name: Option<String>,
}

/// `Page.setInitScripts` (replaces the page's init scripts).
#[derive(Debug, Clone, Default, Serialize)]
pub struct SetInitScripts {
    /// The scripts, in order.
    pub scripts: Vec<InitScript>,
}
command!(SetInitScripts, "Page.setInitScripts", Empty);

/// `Page.addBinding`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddBinding {
    /// Isolated world to install into (the main world when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_name: Option<String>,
    /// Name of the `window.<name>` function.
    pub name: String,
    /// Script run after the function is installed (may be empty).
    pub script: String,
}
command!(AddBinding, "Page.addBinding", Empty);

/// `Page.handleDialog`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandleDialog {
    /// Dialog from `Page.dialogOpened`.
    pub dialog_id: String,
    /// Accept (OK) or dismiss (Cancel).
    pub accept: bool,
    /// Text typed into a `prompt()` before accepting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_text: Option<String>,
}
command!(HandleDialog, "Page.handleDialog", Empty);

/// `Page.setInterceptFileChooserDialog`.
#[derive(Debug, Clone, Serialize)]
pub struct SetInterceptFileChooserDialog {
    /// Surface file choosers as events instead of opening the OS dialog.
    pub enabled: bool,
}
command!(
    SetInterceptFileChooserDialog,
    "Page.setInterceptFileChooserDialog",
    Empty
);

/// `Page.sendMessageToWorker`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessageToWorker {
    /// Frame that owns the worker.
    pub frame_id: String,
    /// Worker from `Page.workerCreated`.
    pub worker_id: String,
    /// Payload (conventionally a JSON string).
    pub message: String,
}
command!(SendMessageToWorker, "Page.sendMessageToWorker", Empty);

/// `Page.setEmulatedMedia`. Each `None` field is left unchanged.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetEmulatedMedia {
    /// `screen`, `print` or `""` (reset).
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// `light`, `dark` or `no-preference`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_scheme: Option<String>,
    /// `reduce` or `no-preference`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reduced_motion: Option<String>,
    /// `active` or `none`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forced_colors: Option<String>,
    /// `more`, `less`, `custom` or `no-preference`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contrast: Option<String>,
}
command!(SetEmulatedMedia, "Page.setEmulatedMedia", Empty);

/// `Page.setZoom`.
#[derive(Debug, Clone, Serialize)]
pub struct SetZoom {
    /// Zoom factor (0.3 to 5).
    pub zoom: f64,
}
command!(SetZoom, "Page.setZoom", Empty);

/// `Page.setCacheDisabled` (page-level; used while intercepting).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPageCacheDisabled {
    /// Bypass the HTTP cache for this page.
    pub cache_disabled: bool,
}
command!(SetPageCacheDisabled, "Page.setCacheDisabled", Empty);

// -- Network: interception -----------------------------------------------------------

/// `Network.resumeInterceptedRequest`. `None` fields keep the original.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeInterceptedRequest {
    /// Paused request.
    pub request_id: String,
    /// Replacement URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Replacement method.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Replacement headers (the whole list).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<Vec<HttpHeader>>,
    /// Replacement body, base64-encoded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post_data: Option<String>,
}
command!(
    ResumeInterceptedRequest,
    "Network.resumeInterceptedRequest",
    Empty
);

/// `Network.fulfillInterceptedRequest`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FulfillInterceptedRequest {
    /// Paused request.
    pub request_id: String,
    /// HTTP status code.
    pub status: u16,
    /// Reason phrase (`OK`, `Not Found`, ...).
    pub status_text: String,
    /// Response headers.
    pub headers: Vec<HttpHeader>,
    /// Body, base64-encoded.
    pub base64body: String,
    /// `Content-Type` shortcut.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
}
command!(
    FulfillInterceptedRequest,
    "Network.fulfillInterceptedRequest",
    Empty
);

/// `Network.abortInterceptedRequest`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AbortInterceptedRequest {
    /// Paused request.
    pub request_id: String,
    /// Firefox error code, e.g. `NS_ERROR_FAILURE` or `NS_ERROR_ABORT`.
    pub error_code: String,
}
command!(
    AbortInterceptedRequest,
    "Network.abortInterceptedRequest",
    Empty
);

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
                text: None,
            })
            .unwrap(),
            json!({"type": "keydown", "key": "a", "keyCode": 65, "location": 0,
                   "code": "KeyA", "repeat": false})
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

    #[test]
    fn cookie_round_trips_unknown_fields() {
        let raw = json!({
            "name": "sid", "value": "1", "domain": ".example.com", "path": "/",
            "expires": -1.0, "size": 4, "httpOnly": true, "secure": false,
            "session": true, "sameSite": "Lax"
        });
        let cookie: Cookie = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(cookie.http_only, Some(true));
        assert_eq!(cookie.extra["size"], 4);
        assert_eq!(serde_json::to_value(&cookie).unwrap(), raw);
        assert_eq!(
            serde_json::to_value(Cookie::for_url("a", "b", "https://x.test/")).unwrap(),
            json!({"name": "a", "value": "b", "url": "https://x.test/"})
        );
        assert_eq!(
            serde_json::to_value(SetCookies {
                browser_context_id: Some("ctx".into()),
                cookies: vec![Cookie::for_domain("a", "b", "x.test", "/")],
            })
            .unwrap(),
            json!({"browserContextId": "ctx", "cookies": [{"name": "a", "value": "b", "domain": "x.test", "path": "/"}]})
        );
        assert_eq!(
            serde_json::to_value(GetCookies::default()).unwrap(),
            json!({})
        );
    }

    #[test]
    fn interception_commands_wire_shape() {
        assert_eq!(
            serde_json::to_value(ResumeInterceptedRequest {
                request_id: "r1".into(),
                method: Some("POST".into()),
                ..Default::default()
            })
            .unwrap(),
            json!({"requestId": "r1", "method": "POST"})
        );
        assert_eq!(
            serde_json::to_value(FulfillInterceptedRequest {
                request_id: "r1".into(),
                status: 404,
                status_text: "Not Found".into(),
                headers: vec![],
                base64body: String::new(),
                content_type: None,
            })
            .unwrap(),
            json!({"requestId": "r1", "status": 404, "statusText": "Not Found", "headers": [], "base64body": ""})
        );
        assert_eq!(
            serde_json::to_value(AbortInterceptedRequest {
                request_id: "r1".into(),
                error_code: "NS_ERROR_ABORT".into(),
            })
            .unwrap(),
            json!({"requestId": "r1", "errorCode": "NS_ERROR_ABORT"})
        );
    }

    #[test]
    fn page_commands_wire_shape() {
        assert_eq!(
            serde_json::to_value(HandleDialog {
                dialog_id: "d1".into(),
                accept: true,
                prompt_text: Some("hi".into()),
            })
            .unwrap(),
            json!({"dialogId": "d1", "accept": true, "promptText": "hi"})
        );
        assert_eq!(
            serde_json::to_value(AddBinding {
                world_name: None,
                name: "ping".into(),
                script: String::new(),
            })
            .unwrap(),
            json!({"name": "ping", "script": ""})
        );
        assert_eq!(
            serde_json::to_value(SendMessageToWorker {
                frame_id: "f".into(),
                worker_id: "w".into(),
                message: "{}".into(),
            })
            .unwrap(),
            json!({"frameId": "f", "workerId": "w", "message": "{}"})
        );
        assert_eq!(
            serde_json::to_value(SetInitScripts {
                scripts: vec![InitScript {
                    script: "1".into(),
                    world_name: None,
                }],
            })
            .unwrap(),
            json!({"scripts": [{"script": "1"}]})
        );
        assert_eq!(
            serde_json::to_value(SetTouchOverride::default()).unwrap(),
            json!({"hasTouch": null})
        );
        assert_eq!(
            serde_json::to_value(SetEmulatedMedia {
                media_type: Some("print".into()),
                ..Default::default()
            })
            .unwrap(),
            json!({"type": "print"})
        );
        assert_eq!(
            serde_json::to_value(SetCacheDisabled {
                browser_context_id: None,
                cache_disabled: true,
            })
            .unwrap(),
            json!({"cacheDisabled": true})
        );
    }
}
