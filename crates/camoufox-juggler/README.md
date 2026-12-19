# camoufox-juggler

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-juggler)

Native Rust client for Firefox's Juggler automation protocol, built for Camoufox.

Drive Camoufox without Playwright: launch the browser over a pipe, open
pages, wait for elements, type and click, intercept the network, take
screenshots, solve Cloudflare challenges, and run many personas in
parallel with page and browser pools.

```toml
[dependencies]
camoufox = "0.10"
camoufox-juggler = "0.10"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use camoufox::builder::{HeadlessMode, LaunchOptions};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let options = LaunchOptions::builder().headless(HeadlessMode::On).build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.goto("https://example.com").await?;
    println!("{}", page.locator("h1").inner_text().await?);
    browser.close().await?;
    Ok(())
}
```

Install the browser first with `camoufox fetch` (from
[camoufox-cli](https://crates.io/crates/camoufox-cli)).

## Contents

- [Selectors (auto-waiting locators)](#selectors-auto-waiting-locators)
- [Frames (iframes)](#frames-iframes)
- [Input (mouse, keyboard, touch, wheel)](#input-mouse-keyboard-touch-wheel)
- [Network events & request interception](#network-events--request-interception)
- [Online/offline & HTTP authentication](#onlineoffline--http-authentication)
- [Emulation (touch & media)](#emulation-touch--media)
- [Window management, bindings, permissions & headers](#window-management-bindings-permissions--headers)
- [DOM helpers](#dom-helpers)
- [Downloads](#downloads)
- [Popups](#popups)
- [WebSocket injection](#websocket-injection)
- [Screencast](#screencast)
- [File chooser interception](#file-chooser-interception)
- [Workers](#workers)
- [Console & crash observability](#console--crash-observability)
- [HAR export](#har-export)
- [Fingerprint verification](#fingerprint-verification)
- [Health checks and restarts](#health-checks-and-restarts)
- [Multi-browser orchestration](#multi-browser-orchestration)
- [Per-persona metrics](#per-persona-metrics)
- [Cloudflare challenges](#cloudflare-challenges)
- [Transport notes](#transport-notes)

## Selectors (auto-waiting locators)

`page.locator(css)` returns a lazy handle that re-queries the page on every
action and waits (default 30s) until the element is actionable: attached,
visible, enabled and, for text input, editable. Actions use real input
events (mouse at the element's center after scrolling it into view,
`Page.insertText` for text).

```rust
use std::time::Duration;
use camoufox_juggler::ElementState;

page.locator("input[name=q]").fill("camoufox").await?;
page.locator("button[type=submit]").click().await?;

let results = page.locator(".result");
println!("{} results", results.count().await?);
println!("first: {}", results.first().inner_text().await?);
println!("href: {:?}", results.nth(2).get_attribute("href").await?);

page.wait_for_selector("#done").await?;
page.locator(".spinner")
    .with_timeout(Duration::from_secs(5))
    .wait_for(ElementState::Hidden)
    .await?;
```

Also available: `dblclick`, `hover`, `focus`, `type_text`, `press`,
`text_content`, `input_value`, `is_visible`, `is_enabled` and `last()`.
`set_input_files(&[path])` fills an `<input type=file>` without a file
chooser, and `screenshot(path)` saves a PNG of just that element.

To wait until a page's late XHR/fetch calls are done, call
`page.wait_for_network_idle(Duration::from_millis(500), timeout)` right
after the action that starts them: it returns once no request was in flight
or started for the quiet window (WebSockets don't count).
Selectors are CSS (`document.querySelectorAll`) and resolve in the main
frame; use `frame.locator(css)` for iframes.

## Frames (iframes)

Page methods target the main frame. A `Frame` handle runs the same work
inside an iframe, and its locators click at the right spot of the
top-level viewport:

```rust
use std::time::Duration;

// By the <iframe> element that hosts it…
let checkout = page.frame_for_element("iframe#checkout").await?.unwrap();
checkout.locator("input[name=card]").fill("4242 4242 4242 4242").await?;

// …or by URL, waiting for it to load.
let widget = page.wait_for_frame("widget.example", Duration::from_secs(10)).await?;
let title = widget.evaluate("document.title").await?;

for info in page.frames() {        // main frame first, then tree order
    println!("{} parent={:?} url={:?}", info.id, info.parent_id, info.url);
}
```

`Frame` also has `content`, `wait_for_selector`, `parent`, `child_frames`,
`frame_for_element` (nested iframes) and `is_detached`; `page.main_frame()`,
`page.frame(id)` and `page.frame_by_url(..)` return handles too.

## Input (mouse, keyboard, touch, wheel)

```rust
// Mouse
page.click(320.0, 240.0).await?;
page.double_click(320.0, 240.0).await?;
page.click_with(10.0, 10.0, MouseButton::Right, Modifiers::SHIFT).await?;

// Keyboard
page.type_text("hello world").await?;
page.press_key_with("a", Modifiers::CTRL).await?; // select all (Modifiers::META on macOS)

// Scrolling
page.wheel(320.0, 240.0, 0.0, -600.0).await?; // scroll up (returns while still scrolling)
page.wheel_and_wait(320.0, 240.0, 0.0, 600.0).await?; // waits until the smooth scroll ends

// Touch
page.tap(320.0, 240.0).await?;
page.touch_event(TouchEventType::Start, &[TouchPoint { x: 100.0, y: 100.0 }]).await?;

// Drag & drop (fires dragstart / dragover / drop / dragend)
page.drag_and_drop((100.0, 100.0), (400.0, 300.0)).await?;
page.locator("#card").drag_to(&page.locator("#done-column")).await?;
```

## Network events & request interception

```rust
use camoufox_juggler::NetworkEvent;

// Observe traffic
let mut events = page.network_events();

// Intercept: block ad domains, pass everything else through
page.set_request_interception(true).await?;
while let Some(event) = events.next().await? {
    if let NetworkEvent::RequestWillBeSent(request) = event {
        if request.is_intercepted {
            if request.url.contains("ads.example") {
                page.take_intercepted_request(&request).abort().await?;
            } else {
                let route = page.take_intercepted_request(&request);
                route.continue_request(Default::default()).await?;
            }
        }
    }
}
```

## Online/offline & HTTP authentication

```rust
use camoufox_juggler::{HttpCredentials, OnlineOverride};

// Cut the network for the page's context (navigator.onLine === false,
// requests fail), then bring it back.
page.set_offline(true).await?;
page.set_offline(false).await?;
// Or force a state explicitly; None restores the real one.
page.set_online_override(Some(OnlineOverride::Online)).await?;

// Answer HTTP basic/digest auth challenges, optionally for one origin.
page.set_http_credentials(Some(
    &HttpCredentials::new("user", "pass").for_origin("https://intranet.example"),
)).await?;
page.set_http_credentials(None).await?; // stop answering

// The same calls exist on the browser for any context:
browser.set_offline(None, true).await?;
browser.set_http_credentials(None, Some(&HttpCredentials::new("u", "p"))).await?;
```

These settings apply to the whole browser context, so pages sharing a
context share them.

## Emulation (touch & media)

```rust
use camoufox_juggler::emulation::{EmulatedMedia, MediaType, ReducedMotion};

// Make the page's context behave as a touch device.
page.set_touch_override(Some(true)).await?;

// Dark mode / print styles / accessibility emulation.
page.emulate_media(&EmulatedMedia::dark_mode()).await?;
page.emulate_media(&EmulatedMedia::print()).await?;
page.emulate_media(
    &EmulatedMedia::default()
        .with_media_type(MediaType::Screen)
        .with_reduced_motion(ReducedMotion::Reduce),
).await?;

// Back to browser defaults.
page.emulate_media(&EmulatedMedia::reset()).await?;
page.set_touch_override(None).await?;
```

## Window management, bindings, permissions & headers

```rust
use camoufox_juggler::Permission;

// Viewport / zoom / tab focus.
page.set_viewport_size(1280, 720).await?;
page.set_zoom(1.5).await?;
page.bring_to_front().await?;

// Expose a function into the page and await its calls.
let mut calls = page.binding_calls();
page.add_binding("rustReady").await?;
page.evaluate("rustReady({ state: 'loaded', url: location.href })").await?;
if let Some(call) = calls.next().await {
    println!("page says: {}", call.payload["state"]);
}

// Grant geolocation + notifications for an origin.
browser.grant_permissions(
    None, // default context
    "https://example.com",
    &[Permission::Geolocation, Permission::DesktopNotification],
).await?;

// Extra headers (context-wide) and cache control.
browser.set_extra_http_headers(None, &[("X-Custom".into(), "1".into())]).await?;
browser.clear_cache().await?;
browser.set_cache_disabled(None, true).await?;
```

## DOM helpers

```rust
// Element geometry by selector (None when it matches nothing).
if let Some(quads) = page.element_quads("button#submit").await? {
    let (x, y, width, height) = quads[0].bounding_box();
    println!("button at ({x}, {y}) {width}x{height}");
    let center = quads[0].center();
    page.click(center.x, center.y).await?;
}

// Or by object id, with scroll-into-view first.
if let Some(object_id) = page.query_object_id("iframe.widget").await? {
    page.scroll_into_view(&object_id).await?;
    let description = page.describe_node(&object_id).await?;
    if let Some(frame_id) = description.content_frame_id {
        println!("iframe's frame: {frame_id}");
    }
}
```

## Downloads

```rust
use camoufox_juggler::{DownloadBehavior, DownloadEvent};

// Save downloads to a directory and watch them.
browser.set_download_options(Some(&DownloadBehavior::SaveToDisk("downloads".into()))).await?;
let mut downloads = browser.download_events();
while let Some(event) = downloads.next().await {
    match event {
        DownloadEvent::Created(created) => {
            println!("download started: {}", created.suggested_file_name);
        }
        DownloadEvent::Finished(finished) => {
            println!("download finished: {}", finished.uuid);
            break;
        }
    }
}

// Abort everything instead:
browser.set_download_options(Some(&DownloadBehavior::Cancel)).await?;
```

## Popups

```rust
let mut popups = browser.popup_events();
page.evaluate("window.open('https://example.com')").await?;
if let Some(popup) = popups.next().await {
    println!("popup opened: {:?}", popup.url());
}
```

## WebSocket injection

```rust
// Before the page opens its sockets:
page.enable_websocket_injection().await?;
page.goto("https://example.com/chat").await?;

// Send a frame as the page (client → server):
page.send_websocket_message("wss://example.com/chat", r#"{"type":"ping"}"#).await?;

// Inspect live sockets (url, readyState):
for (url, state) in page.live_websockets().await? {
    println!("{url}: readyState={state}");
}
```

## Screencast

```rust
// Subscribe before starting so no frame is missed.
let mut frames = page.screencast_frames();
page.start_screencast(1280, 720, 90).await?;

while let Some(frame) = frames.next().await {
    // frame.data: JPEG bytes; frame.device_width/height; frame.timestamp
    std::fs::write("frame.jpg", &frame.data)?;
    break; // one frame is enough for this demo
}
page.stop_screencast().await?;
```

### Recording a video

`page.record_video(path, options)` starts the screencast and writes every
frame to a file until `stop()`. Frames are placed by their timestamps, so
a still page repeats the last frame and the video plays in real time.

```rust
use camoufox_juggler::VideoOptions;

let recording = page
    .record_video("session.avi", VideoOptions::default().with_fps(15))
    .await?;
page.goto("https://example.com").await?;
let video = recording.stop().await?;
println!("{} frames, {:?}", video.frames, video.duration);
```

- `.avi` is written by the crate itself (Motion-JPEG, no extra tools).
- `.mp4`, `.webm`, `.mkv` or `.gif` are encoded by `ffmpeg`, which must be
  on `PATH` (or set `VideoOptions::with_ffmpeg`).
- `VideoWriter` is the encoder on its own, for frames you collect from
  `screencast_frames()` yourself.

## File chooser interception

```rust
page.set_intercept_file_chooser(true).await?;

// Trigger a click on the <input type=file> element…
page.click(50.0, 120.0).await?;

// …then feed files instead of the OS dialog.
let chooser = page.wait_for_file_chooser(Duration::from_secs(5)).await?;
chooser.set_files(&["C:\\uploads\\avatar.png"]).await?;
```

## Workers

```rust
use camoufox_juggler::WorkerEvent;

let mut events = page.worker_events();
page.goto("https://example.com/app-with-workers").await?;

while let Some(event) = events.next().await {
    match event {
        WorkerEvent::Created(info) => {
            println!("worker created: {} ({})", info.worker_id, info.url);
        }
        WorkerEvent::Message { worker_id, message } => {
            println!("worker {worker_id} says: {message}");
        }
        WorkerEvent::Destroyed { worker_id } => {
            println!("worker destroyed: {worker_id}");
        }
    }
}
```

## Console & crash observability

```rust
let mut console = page.console_messages();
page.goto("https://example.com").await?;

while let Some(message) = console.next().await {
    if message.level == camoufox_juggler::ConsoleLevel::Error {
        println!(
            "console error at {}:{}: {}",
            message.url, message.line, message.text()
        );
    }
}

// Tab crash / close observability:
if page.is_crashed() { /* renderer died */ }
page.wait_for_close(std::time::Duration::from_secs(30)).await?;
```

## HAR export

```rust
use camoufox_juggler::har::HarLog;

let mut har = HarLog::new();
let mut events = page.network_events();
while let Some(event) = events.next().await? {
    if let camoufox_juggler::NetworkEvent::ResponseReceived(response) = &event {
        if let Ok(body) = page.response_body(&response.request_id).await {
            har.attach_body(&response.request_id, body);
        }
    }
    har.record(&event);
}
har.write_to(std::path::Path::new("session.har")).await?;
```

## Fingerprint verification

```rust
let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
let page = browser.new_page().await?;
page.goto("about:blank").await?;
let report = camoufox_juggler::verify_fingerprint(&page, &browser.prepared.config).await?;
assert!(report.passed());
println!("{}", report.render());
```

## Health checks and restarts

```rust
use std::time::Duration;

// Plain browser: Healthy { latency } / Unresponsive { reason } / Dead { reason }
let health = browser.health_check(Duration::from_secs(5)).await;
let page_health = page.health_check(Duration::from_secs(5)).await;

// Orchestrated session: a hung or crashed browser is killed and relaunched
// with the same persona (open new pages after a restart).
if session.ensure_healthy(Duration::from_secs(5)).await? {
    println!("restarted ({} so far)", session.restarts());
}
```

## Multi-browser orchestration

Inside a session, `session.page_pool(PoolOptions::default())` reuses a few
pages across many URLs instead of opening a new context for each one
(`camoufox_juggler::pool`, also usable with a plain `JugglerBrowser`).

```rust
use camoufox_juggler::orchestrator::{Orchestrator, OrchestratorOptions};
use camoufox_core::rotation::RotationPolicy;

let orchestrator = Orchestrator::new(OrchestratorOptions {
    base_options: LaunchOptions::default(),
    store_spec: "sqlite".into(),
    policy: RotationPolicy::PerDomain,
    concurrency: 4,
}).await?;

// Each domain gets its own browser + persona; the rotation state
// (use counters, domain assignments) persists in the store.
let sessions = vec![
    orchestrator.launch_for_domain("a.example").await?,
    orchestrator.launch_for_domain("b.example").await?,
];
for session in sessions {
    // session.browser / session.persona / session.domain
    session.close().await?;
}
```

### Browser pools

A launch takes seconds; with a browser pool, closed sessions hand their
browser back and the next session of the same persona reuses it. Pages and
browser contexts are closed between sessions, and an idle browser is
health-checked before it is handed out.

```rust
use camoufox_juggler::orchestrator::{BrowserPoolOptions, Orchestrator};

let orchestrator = Orchestrator::with_browser_pool(options, BrowserPoolOptions {
    max_idle: 4,                                   // idle browsers kept
    max_uses: 20,                                  // sessions per browser
    idle_timeout: Some(Duration::from_secs(300)),  // close stale browsers
    ..Default::default()
}).await?;

let session = orchestrator.launch_for_domain("a.example").await?;
// … session.reused_browser() / session.browser_uses() …
session.close().await?;          // back to the pool instead of closed

orchestrator.close_idle().await; // shut the pooled browsers down
```

### Per-persona proxies

Give the orchestrator a proxy list and every persona is pinned to one
proxy: new personas go to the proxy with the fewest personas, and a persona
keeps its proxy across sessions and runs (the pin is stored with the
rotation state). Proxies collect metrics like personas and can be benched
by their own retirement policy; a persona whose proxy is benched moves to
another one.

```rust
use camoufox_juggler::orchestrator::{proxy_key, RetireAction, RetirementPolicy};

orchestrator.set_proxy_list(&std::fs::read_to_string("proxies.txt")?)?;
orchestrator.set_proxy_retirement_policy(Some(RetirementPolicy {
    max_block_rate: 0.5,
    min_visits: 10,
    action: RetireAction::Rest(Duration::from_secs(3600)),
}));

let mut session = orchestrator.launch_for_domain("shop.example").await?;
println!("via {:?}", session.proxy.as_ref().map(proxy_key));
// … session.record(outcome) counts for the persona and its proxy …
session.close().await?;

println!("{:?}", orchestrator.proxy_assignments().await); // persona -> proxy
println!("{:?}", orchestrator.resting_proxies().await);
orchestrator.reinstate_proxy("http://203.0.113.10:8000").await?;
```

Proxies are stored by `proxy_key`: `scheme://host:port`, with `user@` in
front when there is a username. Passwords are never written to the store.

## Per-persona metrics

```rust
use camoufox_juggler::metrics::VisitOutcome;
use camoufox_juggler::cloudflare::{solve, CloudflareOptions};

let mut session = orchestrator.launch_for_domain("shop.example").await?;
let page = session.browser.new_page().await?;
page.goto("https://shop.example/").await?;
let outcome = solve(&page, &CloudflareOptions::default()).await?;
session.record(outcome.into());          // or VisitOutcome::Ok / ::Blocked
session.close().await?;                  // persisted with the rotation state

for (persona, m) in orchestrator.metrics().await {
    println!("{persona}: {} visits, {:.0}% blocked, {:.0}% challenges passed",
        m.visits, m.block_rate() * 100.0, m.challenge_pass_rate() * 100.0);
}
```

Personas whose block rate climbs can be benched automatically: rested for
a while or retired for good. Benched personas are skipped when a session
picks its persona, and a fresh one is generated if nothing else is left.

```rust
use camoufox_juggler::orchestrator::{RetireAction, RetirementPolicy};

orchestrator.set_retirement_policy(Some(RetirementPolicy {
    max_block_rate: 0.3,   // blocked on more than 30% of visits…
    min_visits: 20,        // …once it has at least 20 visits
    action: RetireAction::Rest(Duration::from_secs(6 * 3600)), // or ::Retire
}));
println!("{:?} {:?}", orchestrator.resting().await, orchestrator.retired().await);
orchestrator.reinstate("persona-shop.example").await?; // back into rotation
```

The same numbers from the command line:

```bash
camoufox persona metrics --store sqlite
# PERSONA                  SESSIONS  VISITS  BLOCKED CHALLENGES  PASSED RESTARTS LAST USED  STATUS
# persona-shop.example           12      40      35%          6     83%        1 2026-12-19 resting until 2026-12-19 20:00 UTC
```

## Cloudflare challenges

`camoufox_juggler::cloudflare` detects Cloudflare challenges (the
"Just a moment..." interstitial and embedded Turnstile widgets) and gets
through them: managed interstitials usually clear on their own once the
fingerprint passes the passive checks, and interactive challenges get
their Turnstile checkbox clicked with a humanized cursor.

```rust
use camoufox_juggler::cloudflare::{solve, CloudflareOptions, CloudflareOutcome};
use std::time::Duration;

let options = CloudflareOptions {
    timeout: Duration::from_secs(45),
    ..Default::default()
};
match solve(&page, &options).await? {
    CloudflareOutcome::Cleared { .. } => println!("through"),
    CloudflareOutcome::TimedOut { .. } => println!("blocked"),
    CloudflareOutcome::NoChallenge => println!("clean page"),
}
```

From the CLI:

```bash
camoufox launch https://protected.example --solve-cloudflare --cf-timeout 45
```

`--solve-cloudflare` enables cursor humanization and disables COOP for
the best pass rate. Notes:

- Headful runs (or `HeadlessMode::Virtual` on Linux) pass noticeably
  more often than plain headless; Turnstile is known to silently fail
  inside Docker containers.
- Widgets rendered inside shadow DOM are not covered.
- Success is never guaranteed — Cloudflare adapts. The solver never
  fabricates tokens; it only waits and clicks as a human would.

## Transport notes

- The Juggler pipe transport works on Unix (FDs 3/4, moved into place in a
  `pre_exec` hook) and Windows (the pipes are handed over as CRT fds 3/4
  through `STARTUPINFO.lpReserved2`, the same mechanism Node/libuv uses).
- Typed commands live in `protocol::commands` (send them with
  `Connection::call`); events decode through `protocol::events`. Every
  command the crate sends is typed; `Connection::send_command` remains for
  methods not covered.
- Set `RUST_LOG=camoufox_juggler=debug` (or `trace` for every protocol
  command) to follow what a browser and its pages do.

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
