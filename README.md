# camoufox-rust

Rust launcher and toolbox for the [Camoufox](https://camoufox.com) anti-detect
browser. Manages the browser binaries, generates statistically realistic
Firefox fingerprints, and prepares/launches the browser with full fingerprint,
locale, geolocation and WebGL spoofing — plus a native automation driver,
persona persistence and authenticated proxy support.

Inspired by [camoufox-js](https://github.com/apify/camoufox-js) and [Camoufox](https://github.com/daijro/camoufox).

## Workspace layout

| Crate                  | Role                                                                                                                                                         |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `camoufox-core`        | Pure domain: errors, OS types, fingerprint generation, config validation/seeding/chunking, statistical locale selection (embedded CLDR data), mapping tables, persona data model |
| `camoufox-pkgman`      | GitHub release discovery, version constraints, download with progress, zip extraction, default addon provisioning (uBlock Origin)                            |
| `camoufox-geoip`       | Public IP resolution (proxy-aware), MaxMind GeoLite2-City geolocation                                                                                        |
| `camoufox-webgl`       | Weighted WebGL fingerprint sampling from an embedded SQLite database                                                                                         |
| `camoufox-virtdisplay` | Xvfb `-displayfd` virtual display management (Linux)                                                                                                         |
| `camoufox-store`       | Pluggable persistence for personas and sessions: memory, file, SQLite, MySQL and S3 providers                                                                |
| `camoufox-juggler`     | Native Rust client for Firefox's Juggler automation protocol (pipe transport, browser/page sessions, fingerprint verification)                               |
| `camoufox`             | Facade: `LaunchOptions` → `PreparedLaunch` → `launch()`, proxy-auth WebExtension, persistent profiles                                                         |
| `camoufox-cli`         | The `camoufox` binary: fetch/prepare/test/launch/verify + persona management                                                                                 |

Fingerprint generation is backed by
[`veilus-fingerprint`](https://crates.io/crates/veilus-fingerprint) (Bayesian
networks, browserforge-compatible), constrained to coherent desktop Firefox
profiles.

## CLI

```bash
# Download browser binaries, GeoIP database and addons
camoufox fetch

# Print install dir / installed version
camoufox path
camoufox version

# Resolve launch options and print everything a driver needs (JSON)
camoufox prepare --os linux [--headless] [--with-config] [--persona <id>]

# Launch the browser directly (no automation driver)
camoufox test [--headless] [--proxy-server http://user:pass@host:port]

# Launch driven by the native Juggler driver
camoufox launch https://example.com --headless \
  [--persona <id>] [--seed <n>] [--profile <dir>] \
  [--verify] [--screenshot out.png] [--dump-html page.html] \
  [--har session.har] \
  [--save-session] [--restore-session] \
  [--solve-cloudflare [--cf-timeout 30]] \
  [--proxy-server http://user:pass@host:port]

# Verify the fingerprint injection end-to-end (exits non-zero on mismatch)
camoufox verify [--os linux] [--persona <id>] [--seed <n>]

# Manage persisted personas (stable identities keyed by seed)
camoufox persona generate <id> --seed 42 [--name "work"] [--store sqlite]
camoufox persona list [--store sqlite]
camoufox persona show <id>
camoufox persona delete <id>
camoufox persona where
camoufox persona metrics [--store sqlite] [--sort block-rate|visits|last-used|id] [--json]
```

### Persona stores

`--store` accepts a spec (or set it globally via `CAMOUFOX_PERSONA_STORE`):

| Spec                        | Backend                                                |
| --------------------------- | ------------------------------------------------------ |
| `memory`                    | in-process (throwaway)                                 |
| `file` / `file:<dir>`       | JSON documents (default: `~/.cache/camoufox/personas`) |
| `sqlite` / `sqlite:<path>`  | single-file SQLite database                            |
| `mysql:<dsn>`               | shared MySQL database (`mysql://user:pass@host/db`)    |
| `s3://bucket/prefix?region=sa-east-1&endpoint=…` | S3-compatible object storage (AWS/MinIO/R2, SigV4) |

Custom backends implement the `camoufox_store::StorageProvider` trait.

The CLI ships every backend. As a library, `camoufox-store` enables only
`sqlite` by default; opt into the others with its features:

```toml
camoufox-store = { version = "0.10", features = ["mysql", "s3"] }
```

## Examples

Runnable programs live in
[`crates/camoufox-juggler/examples`](crates/camoufox-juggler/examples).
Install the browser once with `camoufox fetch` (or
`cargo run -p camoufox-cli -- fetch`), then run any of them with
`cargo run -p camoufox-juggler --example <name>`. Arguments are optional;
each example falls back to a sensible default.

| Area | Example | What it shows | Run |
| --- | --- | --- | --- |
| Getting started | [`scrape`](crates/camoufox-juggler/examples/scrape.rs) | `LaunchOptions::builder()`, `wait_for_selector`, reading text and links | `cargo run -p camoufox-juggler --example scrape -- https://news.ycombinator.com ".titleline > a"` |
| Getting started | [`screenshot`](crates/camoufox-juggler/examples/screenshot.rs) | PNG/JPEG screenshots, a mobile viewport, dark mode | `cargo run -p camoufox-juggler --example screenshot -- https://example.com` |
| Getting started | [`keyboard_mouse`](crates/camoufox-juggler/examples/keyboard_mouse.rs) | clicking, select-all, typing, Enter and wheel scrolling | `cargo run -p camoufox-juggler --example keyboard_mouse` |
| Getting started | [`frames`](crates/camoufox-juggler/examples/frames.rs) | finding an iframe's frame, locators and `evaluate` inside it | `cargo run -p camoufox-juggler --example frames` |
| Getting started | [`drag_and_drop`](crates/camoufox-juggler/examples/drag_and_drop.rs) | `locator.drag_to` and `page.drag_and_drop_with` on a kanban board | `cargo run -p camoufox-juggler --example drag_and_drop` |
| Network | [`proxy`](crates/camoufox-juggler/examples/proxy.rs) | `ProxyConfig::parse` with credentials, `geoip_auto()` | `cargo run -p camoufox-juggler --example proxy -- "http://user:pass@proxy.example:3128"` |
| Network | [`basic_auth`](crates/camoufox-juggler/examples/basic_auth.rs) | `HttpCredentials` for a page behind HTTP basic auth | `cargo run -p camoufox-juggler --example basic_auth -- https://httpbin.org/basic-auth/user/pass user pass` |
| Network | [`offline`](crates/camoufox-juggler/examples/offline.rs) | `page.set_offline` and what the page sees | `cargo run -p camoufox-juggler --example offline -- https://example.com` |
| Network | [`intercept`](crates/camoufox-juggler/examples/intercept.rs) | blocking requests, fulfilling one locally, passing the rest | `cargo run -p camoufox-juggler --example intercept -- https://example.com` |
| Network | [`har`](crates/camoufox-juggler/examples/har.rs) | recording a page load to a `.har` file | `cargo run -p camoufox-juggler --example har -- https://example.com session.har` |
| Network | [`session_state`](crates/camoufox-juggler/examples/session_state.rs) | saving cookies and local storage, restoring them in another browser | `cargo run -p camoufox-juggler --example session_state -- https://example.com` |
| Scale | [`page_pool`](crates/camoufox-juggler/examples/page_pool.rs) | visiting many URLs with a few reused pages | `cargo run -p camoufox-juggler --example page_pool -- https://example.com https://example.org` |
| Scale | [`orchestrator`](crates/camoufox-juggler/examples/orchestrator.rs) | one persona per domain, concurrent sessions, persistent rotation | `cargo run -p camoufox-juggler --example orchestrator -- example.com example.org` |
| Scale | [`browser_pool`](crates/camoufox-juggler/examples/browser_pool.rs) | reusing whole browsers across orchestrated sessions | `cargo run -p camoufox-juggler --example browser_pool` |
| Scale | [`persona_metrics`](crates/camoufox-juggler/examples/persona_metrics.rs) | recording outcomes, resting/retiring personas, reading metrics | `cargo run -p camoufox-juggler --example persona_metrics -- shop.example news.example` |
| Scale | [`cloudflare`](crates/camoufox-juggler/examples/cloudflare.rs) | getting through Cloudflare challenges | `cargo run -p camoufox-juggler --example cloudflare -- https://protected.example` |

`frames`, `drag_and_drop` and `keyboard_mouse` need no network (they load
inline pages); the nightly `Integration` workflow runs them on Linux, macOS
and Windows.

## Library

```rust
use camoufox::builder::{prepare, LaunchOptions, HeadlessMode};
use camoufox_core::os::SupportedOs;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let options = LaunchOptions::builder()
        .os(SupportedOs::Linux)
        .headless(HeadlessMode::On)
        .locale("en-US")
        .build()?;
    // Every field is also public, so a struct literal with
    // `..Default::default()` works too.

    // Option A: prepare and hand off to any Playwright driver
    let prepared = prepare(&options).await?;
    println!("executable: {}", prepared.executable_path.display());
    // prepared.env holds the CAMOU_CONFIG_* chunks + FONTCONFIG_PATH
    // prepared.firefox_user_prefs goes into the profile's user.js
    // prepared.spoofs_window_dimensions == true → use viewport: null

    // Option B: launch the browser process directly
    // let mut browser = camoufox::launch::launch(&options).await?;

    // Option C: native automation — no Playwright at all
    // let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    // let page = browser.new_page().await?;
    // page.goto("https://example.com").await?;

    Ok(())
}
```

### Fingerprint verification

```rust
let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
let page = browser.new_page().await?;
page.goto("about:blank").await?;
let report = camoufox_juggler::verify_fingerprint(&page, &browser.prepared.config).await?;
assert!(report.passed());
println!("{}", report.render());
```

### Personas with pluggable persistence

```rust
use camoufox_store::{open, PersonaStore};
use camoufox_core::FingerprintRequest;

let store = PersonaStore::new(open("sqlite:/var/lib/camoufox/personas.sqlite")?);
// Deterministic identity, generated once and reused across runs
let record = store
    .get_or_generate("work-account", Some("Work"), FingerprintRequest {
        seed: Some(42),
        ..Default::default()
    })
    .await?;

let options = LaunchOptions {
    persona: Some(record),
    persistent_profile: Some("/var/lib/camoufox/profile-work".into()),
    ..Default::default()
};
```

### Network events & request interception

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

### Persona rotation policies

```rust
use camoufox_core::rotation::{RotationContext, RotationPolicy, RotationState};

let policy = RotationPolicy::Any {
    policies: vec![
        RotationPolicy::PerDomain,                       // sticky per-site identity
        RotationPolicy::TimeBased { max_age_secs: 86400 }, // rotate daily
        RotationPolicy::UsageBased { max_uses: 100 },     // …or after 100 launches
    ],
};
let decision = policy.decide(&RotationContext {
    current: current_persona.as_ref(),
    pool: &personas,
    state: &rotation_state,
    domain: Some("example.com"),
    persona_domains: &domain_assignments,
});
```

### Multi-browser orchestration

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

#### Browser pools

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

### Per-persona metrics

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

### Health checks and restarts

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

### HAR export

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

### Input (mouse, keyboard, touch, wheel)

```rust
// Mouse
page.click(320.0, 240.0).await?;
page.double_click(320.0, 240.0).await?;
page.click_with(10.0, 10.0, MouseButton::Right, Modifiers::SHIFT).await?;

// Keyboard
page.type_text("hello world").await?;
page.press_key_with("a", Modifiers::CTRL).await?; // select all (Modifiers::META on macOS)

// Scrolling
page.wheel(320.0, 240.0, 0.0, -600.0).await?; // scroll up

// Touch
page.tap(320.0, 240.0).await?;
page.touch_event(TouchEventType::Start, &[TouchPoint { x: 100.0, y: 100.0 }]).await?;

// Drag & drop (fires dragstart / dragover / drop / dragend)
page.drag_and_drop((100.0, 100.0), (400.0, 300.0)).await?;
page.locator("#card").drag_to(&page.locator("#done-column")).await?;
```

### Downloads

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

### Popups

```rust
let mut popups = browser.popup_events();
page.evaluate("window.open('https://example.com')").await?;
if let Some(popup) = popups.next().await {
    println!("popup opened: {:?}", popup.url());
}
```

### WebSocket injection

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

### Screencast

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

### File chooser interception

```rust
page.set_intercept_file_chooser(true).await?;

// Trigger a click on the <input type=file> element…
page.click(50.0, 120.0).await?;

// …then feed files instead of the OS dialog.
let chooser = page.wait_for_file_chooser(Duration::from_secs(5)).await?;
chooser.set_files(&["C:\\uploads\\avatar.png"]).await?;
```

### Workers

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

### Emulation (touch & media)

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

### Online/offline & HTTP authentication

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

### Selectors (auto-waiting locators)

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
Selectors are CSS (`document.querySelectorAll`) and resolve in the main
frame; use `frame.locator(css)` for iframes.

### Frames (iframes)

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

### DOM helpers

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

### Console & crash observability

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

### Window management, bindings, permissions & headers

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

## Proxies

`ProxyConfig::parse` accepts every common spelling and is the single parser
used by the launcher, the proxy-auth extension, the Juggler driver and the
CLI:

```rust
use camoufox::ProxyConfig;

// host:port defaults to http://; user:pass@ is lifted into the fields
// (percent-decoded); socks5h/socks4a and IPv6 hosts are understood.
let proxy = ProxyConfig::parse("socks5://user:p%40ss@10.0.0.1:1080")?
    .with_bypass("localhost,*.internal");
assert_eq!(proxy.server, "socks5://10.0.0.1:1080");
assert_eq!(proxy.password.as_deref(), Some("p@ss"));

let endpoint = proxy.endpoint()?; // scheme, host, port, effective credentials
let url = proxy.to_url();         // credentials re-embedded, percent-encoded
```

Supported schemes are `http` (the default, port 80), `https` (port 443),
`socks5`/`socks5h` and `socks4`/`socks4a` (a port is required). Explicit
`username`/`password` fields win over credentials embedded in `server`.

### Authenticated proxies

Firefox ignores credentials in `--proxy-server`. Two native paths make
`user:pass@host:port` work:

- **Juggler driver** — credentials go to `Browser.setBrowserProxy`; the
  protocol answers the proxy auth prompts itself.
- **Direct launch** (`camoufox test`) — a generated proxy-auth WebExtension
  (`camoufox::proxyauth`) configures the proxy through `proxy.onRequest` and
  answers the auth challenge through `webRequest.onAuthRequired`. No external
  driver needed.
  The extension is written inside the launch's profile directory with
  owner-only permissions (`0700`/`0600` on Unix), so the credentials are
  removed together with temporary profiles.

## Environment

- `CAMOUFOX_INSTALL_DIR` — relocate the browser install directory
- `CAMOUFOX_PERSONA_STORE` — default persona store spec
- `PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD` — skip downloads (CI with pre-provisioned binaries)
- `CAMOUFOX_DEBUG` — verbose public-IP resolution failures
- `RUST_LOG` — log filter for the CLI (e.g. `RUST_LOG=camoufox_juggler=debug`, or `trace` to see every protocol command)
- `AWS_ACCESS_KEY_ID` / `AWS_SECRET_ACCESS_KEY` / `AWS_REGION` — S3 store credentials

No authentication is needed for browser downloads: release discovery and
downloads hit the public GitHub API (60 requests/hour per IP unauthenticated).

## Releasing

Publishing a GitHub Release whose tag matches the workspace version (for
example `v0.10.0`) builds the CLI archives and publishes every crate to
crates.io automatically. Crates already published at that version are
skipped, so the "Publish to crates.io" workflow can be re-run safely.

## Build & test

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets  # 0 warnings
cargo audit                             # dependency advisories (see .cargo/audit.toml)
```

Requires Rust 1.89+ (checked in CI). The browser binaries (~600MB) are
downloaded on demand into the per-user cache directory.

Integration tests launch the real browser, so they are `#[ignore]`d by
default. Run them with:

```bash
cargo run -p camoufox-cli -- fetch
cargo test --workspace -- --ignored
```

The `Integration` workflow runs them nightly (and on demand) on Linux,
macOS and Windows.

## Notes

- The Juggler pipe transport works on Unix (FDs 3/4, moved into place in a
  `pre_exec` hook) and Windows (the pipes are handed over as CRT fds 3/4
  through `STARTUPINFO.lpReserved2`, the same mechanism Node/libuv uses).
- Firefox caps cookie expiry at ~400 days; session restore clamps far-future
  cookies to stay under the cap.
- With a persistent profile (`persistent_profile`), pages run in the default
  browser context so cookies/local storage/history land in the profile
  directory and survive restarts.

## Roadmap

Implemented in this release:

1. **Native Juggler/CDP driver** — `camoufox-juggler` speaks Firefox's
   Juggler protocol over its pipe transport (NUL-delimited JSON),
   closing the automation loop with zero Playwright dependency
2. **Fingerprint injection verification** — `camoufox verify` /
   `verify_fingerprint` asserts the running browser's `navigator.userAgent`,
   platform, oscpu, screen dimensions, … match the generated fingerprint
   (live integration test included)
3. **Cookie/storage persistence API** — persistent profiles (`user.js`
   re-materialized each launch, default-context pages) plus session
   snapshots (cookies + local storage) saved/restored per persona
4. **Authenticated proxy support** — credentials via
   `Browser.setBrowserProxy` (driver path) or a generated proxy-auth
   WebExtension (driverless path)
5. **Fingerprint cache** — personas persisted keyed by seed through
   pluggable storage providers (file / SQLite / MySQL / S3 / custom),
   enabling stable personas across runs
6. **Windows support for the Juggler pipe transport** — the transport
   creates anonymous pipes and delivers them as CRT file descriptors 3/4
   through `STARTUPINFO.lpReserved2` (the MSVCRT fd-inheritance blob
   libuv writes when Node spawns Firefox), so `launch_with_juggler`
   works on Windows as well as Unix
7. **Network events & request interception** — `page.network_events()`
   streams typed `Network.*` events (requests, responses, failures,
   timings) and `page.set_request_interception(true)` routes requests
   through `InterceptedRequest` handles: continue (with URL/method/
   header/body overrides), fulfill (synthetic responses) or abort
8. **Persona rotation policies** — `camoufox_core::rotation` decides when
   to move to a fresh identity: per-domain (sticky site↔persona binding,
   fresh persona per new site), time-based (max persona age) and
   usage-based (max launches per persona), combinable with `Any`
9. **WebSocket monitoring** — `NetworkEvent::WebSocket*` variants surface
   socket lifecycle (created/opened/closed) and frames (sent/received,
   opcode + payload) from `Page.webSocket*` events
10. **HAR export** — `camoufox_juggler::har::HarLog` records network events
    into a HAR 1.2 document (pages, entries, request/response headers,
    bodies, query strings, WebSocket messages); the CLI's
    `camoufox launch --har session.har` records traffic automatically
11. **Multi-browser orchestration** — `camoufox_juggler::orchestrator`
    runs a pool of persona-driven browsers: per-domain session launching,
    rotation-policy-driven persona selection, and rotation state (use
    counters + domain assignments) persisted in the persona store
12. **Input APIs** — `JugglerPage` dispatches synthesized input events:
    mouse (`click`, `double_click`, `mouse_down/move/up`), keyboard
    (`press_key`, `type_text`, `key_down/up` with modifier support),
    touch (`tap`, `touch_event`) and scrolling (`wheel`), through
    `Page.dispatch*Event` / `Page.insertText`
13. **Download management** — `browser.set_download_options` configures
    `saveToDisk`/`cancel` behavior, `browser.download_events()` streams
    `downloadCreated`/`downloadFinished` and `browser.cancel_download`
    aborts in-flight downloads
14. **WebSocket message injection** — `page.enable_websocket_injection()`
    installs a hook that registers live sockets;
    `page.send_websocket_message(url, text)` (or `send_websocket_binary`)
    sends client→server frames as the page, and `page.live_websockets()`
    lists open sockets with their readyState
15. **Screencast streaming** — `page.start_screencast(width, height,
    quality)` starts JPEG frame capture; `page.screencast_frames()`
    delivers decoded frames (with device dimensions and timestamps),
    auto-acked through `Page.screencastFrameAck` so capture keeps flowing
16. **File chooser interception** — `page.set_intercept_file_chooser(true)`
    intercepts `<input type=file>` clicks; `page.wait_for_file_chooser()`
    returns a `FileChooser` handle whose `set_files(&[paths])` feeds
    absolute local paths into the input (`Page.setFileInputFiles`)
17. **Worker messaging** — `page.workers()` lists live web workers,
    `page.worker_events()` streams created/destroyed/message events
    (workers are torn down when their frame navigates), and
    `page.send_message_to_worker(id, msg)` tunnels messages through
    `Page.sendMessageToWorker` (the channel Playwright uses to drive a
    full Juggler session inside workers; payloads are conventionally JSON
    strings)
18. **Touch capability override** — `browser.set_touch_override(ctx,
    has_touch)` / `page.set_touch_override(has_touch)` toggle a context's
    touch capability (`Browser.setTouchOverride`), making content behave
    as a touch device (`pointer: coarse`, DOM touch events) — the missing
    piece for full mobile emulation alongside the input APIs
19. **Emulated media & color scheme** — `page.emulate_media(&media)`
    emulates media type (`screen`/`print`), color scheme, reduced motion,
    forced colors and contrast (`Page.setEmulatedMedia`), with
    `EmulatedMedia` presets (`dark_mode`, `print`, `reset`) and builder
    methods
20. **DOM helpers** — `page.query_object_id(selector)` resolves elements
    to remote object ids; `page.content_quads` / `page.element_quads`
    fetch layout geometry (`Page.getContentQuads`, with
    `bounding_box`/`center` helpers for click targeting);
    `page.scroll_into_view`, `page.describe_node` (owner/content frame)
    and `page.adopt_node` (cross-context node adoption)
21. **Console capture** — `page.console_messages()` streams
    `Runtime.console` events as typed `ConsoleMessage`s: level
    (log/info/warning/error/debug/trace/…), rendered arguments, source
    URL/line/column; Juggler's internal `warn` is normalized to
    `warning` (Playwright parity)
22. **Crash/close observability** — `page.is_crashed()` /
    `page.wait_for_crash(timeout)` surface `Page.crashed` (tab crashes),
    and `page.wait_for_close(timeout)` waits for target detachment
    (`Browser.detachedFromTarget`)
23. **Window management** — `page.set_viewport_size(w, h)` /
    `page.reset_viewport()` (`Page.setViewportSize`), `page.set_zoom(z)`
    (`Page.setZoom`, validated against the browser's 0.3–5.0 range) and
    `page.bring_to_front()` (`Page.bringToFront`)
24. **Page bindings** — `page.add_binding(name)` exposes
    `window.<name>` into every execution context (`Page.addBinding`);
    invocations stream through `page.binding_calls()` as `BindingCall`s
    (name + first-argument payload); `add_binding_with_script` supports
    custom worlds and setup scripts for promise-based wrappers
25. **Context permissions** — `browser.grant_permissions(ctx, origin,
    &[Permission])` grants Firefox's supported set (geolocation,
    desktop notifications, local/loopback network) per origin or `'*'`
    (`Browser.grantPermissions`); `browser.reset_permissions(ctx)`
    clears them
26. **Extra HTTP headers & cache control** — context-level
    `browser.set_extra_http_headers(ctx, headers)` and page-level
    `page.set_extra_http_headers(headers)`
    (`Browser.setExtraHTTPHeaders` / `Network.setExtraHTTPHeaders`),
    plus `browser.clear_cache()` and `browser.set_cache_disabled(ctx,
    disabled)`
27. **Cloudflare challenge solving** — `camoufox_juggler::cloudflare`
    detects interstitial and Turnstile challenges from main-frame
    markers, waits for automatic fingerprint clearance, and clicks the
    Turnstile checkbox with a bezier humanized cursor (viewport-
    coordinate mouse events, no cross-origin frame access); the CLI's
    `camoufox launch --solve-cloudflare` wires it end-to-end

28. **Auto-waiting selectors** — `page.locator(css)` re-queries on every
    action and waits until the element is attached, visible, enabled and
    editable before `click`, `fill`, `hover`, `press`, `text_content`…;
    `page.wait_for_selector` and `ElementState` waits
29. **Frames** — `page.frames()`, `page.frame_for_element(css)`,
    `page.wait_for_frame(url)` and `Frame` handles with `evaluate`,
    `content` and frame-scoped locators that click inside iframes
30. **Popups** — `browser.popup_events()` yields pages opened by content
    (`window.open`, `target=_blank`)
31. **One proxy parser** — `ProxyConfig::parse` (built on `url`) handles
    every spelling (credentials, percent-encoding, IPv6, socks5h/socks4a,
    default ports) for the launcher, the auth extension, the driver and
    the CLI
32. **`LaunchOptions::builder()`** — chainable, validating builder for the
    30+ launch options
33. **Page pools** — `PagePool` / `session.page_pool(..)` reuse idle pages
    across many URLs with caps on pages, idle pages and uses
34. **Health checks & restarts** — `browser.health_check`,
    `page.health_check` and `session.ensure_healthy`, which relaunches a
    hung or crashed browser with the same persona
35. **Per-persona metrics** — visits, blocks and Cloudflare challenges per
    persona, persisted with the rotation state (`orchestrator.metrics()`)
36. **Typed protocol & errors** — `protocol::commands` / `Connection::call`,
    `protocol::events` / `Event::decode`, and `JugglerError` variants that
    carry the method, message and timeout
37. **`tracing` logging** — `browser{pid, version}` and `page{target}`
    spans; reactor-driven Unix pipes for the transport
38. **Robust install** — atomic, streamed browser installs; proxy
    credentials kept in the launch profile with owner-only permissions;
    cached GeoIP reader; SQLite off the async runtime
39. **Examples & releases** — runnable programs in
    `crates/camoufox-juggler/examples`, prebuilt CLI binaries for Linux,
    macOS and Windows on every GitHub Release
40. **Drag & drop** — `page.drag_and_drop(from, to)` and
    `locator.drag_to(&target)` fire real HTML5 drag events through
    Juggler's native drag session (`Page.dispatchMouseEvent`, which drives
    `dispatchDragEvent` in the content process)
41. **HTTP basic auth** — `set_http_credentials` on pages and browsers
    (`Browser.setHTTPCredentials`), optionally scoped to one origin
42. **Online/offline emulation** — `set_offline` / `set_online_override`
    (`Browser.setOnlineOverride`)
43. **Browser pools** — `Orchestrator::with_browser_pool` keeps browsers
    alive between sessions and reuses them for the same persona
    (`BrowserPoolOptions`, `close_idle`, `JugglerBrowser::close_pages`)
44. **Live tests on every OS** — the nightly `Integration` workflow runs
    the browser tests on Linux, macOS and Windows
45. **More typed protocol** — input dispatch, screencast, permissions and
    downloads go through `protocol::commands` structs
46. **Persona retirement** — `RetirementPolicy` rests or retires personas
    whose block rate climbs (`resting`, `retired`, `reinstate`)
47. **`camoufox persona metrics`** — per-persona table or JSON from the CLI
48. **More examples** — frames, drag & drop, input, offline, basic auth,
    interception, session state, screenshots, page and browser pools,
    persona metrics

Ideas for future releases:

- Typed structs for the last untyped commands (cookies, interception,
  dialogs, bindings, workers)
- Record screencast frames to a video file
- Per-persona proxy assignment, with proxies benched like personas
