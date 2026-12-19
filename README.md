# camoufox-rust

Rust launcher and toolbox for the [Camoufox](https://camoufox.com) anti-detect
browser. Manages the browser binaries, generates statistically realistic
Firefox fingerprints, and prepares/launches the browser with full fingerprint,
locale, geolocation and WebGL spoofing — plus a native automation driver,
persona persistence and authenticated proxy support.

Inspired by [camoufox-js](https://github.com/apify/camoufox-js) and [Camoufox](https://github.com/daijro/camoufox).

## Workspace layout

Each crate has its own README with the detailed docs (also shown on
crates.io):

| Crate | What it does | Docs |
| --- | --- | --- |
| [`camoufox`](crates/camoufox/README.md) | Facade: `LaunchOptions` → `PreparedLaunch` → `launch()`, fingerprints, GeoIP, proxies and proxy auth, persistent profiles | [README](crates/camoufox/README.md) · [docs.rs](https://docs.rs/camoufox) |
| [`camoufox-juggler`](crates/camoufox-juggler/README.md) | Native automation over Firefox's Juggler protocol: pages, locators, frames, input, network, screenshots, Cloudflare, orchestration, page and browser pools, metrics | [README](crates/camoufox-juggler/README.md) · [docs.rs](https://docs.rs/camoufox-juggler) |
| [`camoufox-cli`](crates/camoufox-cli/README.md) | The `camoufox` binary: fetch, prepare, launch, verify, personas and metrics | [README](crates/camoufox-cli/README.md) · [docs.rs](https://docs.rs/camoufox-cli) |
| [`camoufox-automation`](crates/camoufox-automation/README.md) | Scheduled browser automations scripted in Rhai (`camoufox auto`) | [README](crates/camoufox-automation/README.md) |
| [`camoufox-store`](crates/camoufox-store/README.md) | Persona and session persistence: memory, file, SQLite, MySQL, S3 | [README](crates/camoufox-store/README.md) · [docs.rs](https://docs.rs/camoufox-store) |
| [`camoufox-core`](crates/camoufox-core/README.md) | Pure domain: errors, OS types, fingerprint generation, config, locale (embedded CLDR), persona model, rotation policies | [README](crates/camoufox-core/README.md) · [docs.rs](https://docs.rs/camoufox-core) |
| [`camoufox-pkgman`](crates/camoufox-pkgman/README.md) | Browser downloads: GitHub releases, version constraints, installs, addons | [README](crates/camoufox-pkgman/README.md) · [docs.rs](https://docs.rs/camoufox-pkgman) |
| [`camoufox-geoip`](crates/camoufox-geoip/README.md) | Public IP (proxy-aware) and MaxMind geolocation | [README](crates/camoufox-geoip/README.md) · [docs.rs](https://docs.rs/camoufox-geoip) |
| [`camoufox-webgl`](crates/camoufox-webgl/README.md) | Weighted WebGL fingerprint sampling from an embedded dataset | [README](crates/camoufox-webgl/README.md) · [docs.rs](https://docs.rs/camoufox-webgl) |
| [`camoufox-virtdisplay`](crates/camoufox-virtdisplay/README.md) | Xvfb virtual displays (Linux) | [README](crates/camoufox-virtdisplay/README.md) · [docs.rs](https://docs.rs/camoufox-virtdisplay) |
| [`examples`](examples) | 25 runnable programs (`cargo run --example <name>`), not published | [table below](#examples) |

## Quick start

```bash
cargo install camoufox-cli
camoufox fetch                                     # download the browser
camoufox launch https://example.com --headless --screenshot out.png
```

As a library:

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

Where to go next:

- Every CLI command: [camoufox-cli](crates/camoufox-cli/README.md)
- Launch options, proxies, handing off to Playwright: [camoufox](crates/camoufox/README.md)
- Automation (locators, frames, input, network, Cloudflare, pools,
  orchestration, metrics): [camoufox-juggler](crates/camoufox-juggler/README.md)
- Persisting personas and sessions: [camoufox-store](crates/camoufox-store/README.md)
- Scheduled scripted automations: [camoufox-automation](crates/camoufox-automation/README.md)

## Examples

Runnable programs live in the top-level [`examples/`](examples) folder
(the `camoufox-examples` workspace member, never published). Install the
browser once with `camoufox fetch` (or `cargo run -p camoufox-cli -- fetch`),
then run any of them from the repository root with
`cargo run --example <name>`. Arguments are optional; each example falls
back to a sensible default.

| Area | Example | What it shows | Run |
| --- | --- | --- | --- |
| Getting started | [`scrape`](examples/scrape.rs) | `LaunchOptions::builder()`, `wait_for_selector`, reading text and links | `cargo run --example scrape -- https://news.ycombinator.com ".titleline > a"` |
| Getting started | [`screenshot`](examples/screenshot.rs) | PNG/JPEG screenshots, a mobile viewport, dark mode | `cargo run --example screenshot -- https://example.com` |
| Getting started | [`keyboard_mouse`](examples/keyboard_mouse.rs) | clicking, select-all, typing, Enter and wheel scrolling | `cargo run --example keyboard_mouse` |
| Getting started | [`frames`](examples/frames.rs) | finding an iframe's frame, locators and `evaluate` inside it | `cargo run --example frames` |
| Getting started | [`record_video`](examples/record_video.rs) | recording a session to `.avi` (built in) or `.mp4`/`.webm` (with ffmpeg) | `cargo run --example record_video -- https://example.com session.avi` |
| Getting started | [`drag_and_drop`](examples/drag_and_drop.rs) | `locator.drag_to` and `page.drag_and_drop_with` on a kanban board | `cargo run --example drag_and_drop` |
| Network | [`proxy`](examples/proxy.rs) | `ProxyConfig::parse` with credentials, `geoip_auto()` | `cargo run --example proxy -- "http://user:pass@proxy.example:3128"` |
| Network | [`basic_auth`](examples/basic_auth.rs) | `HttpCredentials` for a page behind HTTP basic auth | `cargo run --example basic_auth -- https://httpbin.org/basic-auth/user/pass user pass` |
| Network | [`offline`](examples/offline.rs) | `page.set_offline` and what the page sees | `cargo run --example offline -- https://example.com` |
| Network | [`intercept`](examples/intercept.rs) | blocking requests, fulfilling one locally, passing the rest | `cargo run --example intercept -- https://example.com` |
| Network | [`har`](examples/har.rs) | recording a page load to a `.har` file | `cargo run --example har -- https://example.com session.har` |
| Network | [`session_state`](examples/session_state.rs) | saving cookies and local storage, restoring them in another browser | `cargo run --example session_state -- https://example.com` |
| Scale | [`page_pool`](examples/page_pool.rs) | visiting many URLs with a few reused pages | `cargo run --example page_pool -- https://example.com https://example.org` |
| Scale | [`orchestrator`](examples/orchestrator.rs) | one persona per domain, concurrent sessions, persistent rotation | `cargo run --example orchestrator -- example.com example.org` |
| Scale | [`browser_pool`](examples/browser_pool.rs) | reusing whole browsers across orchestrated sessions | `cargo run --example browser_pool` |
| Scale | [`persona_metrics`](examples/persona_metrics.rs) | recording outcomes, resting/retiring personas, reading metrics | `cargo run --example persona_metrics -- shop.example news.example` |
| Scale | [`cloudflare`](examples/cloudflare.rs) | getting through Cloudflare challenges | `cargo run --example cloudflare -- https://protected.example` |
| Advanced | [`crawler`](examples/crawler.rs) | multi-domain crawl: orchestrator, sticky personas, browser + page pools, Cloudflare, metrics, auto-resting personas, health restarts | `cargo run --example crawler -- https://example.com/ https://example.org/` |
| Advanced | [`parallel_tabs`](examples/parallel_tabs.rs) | many isolated pages in parallel from one browser, per-page timeout, retries with backoff | `cargo run --example parallel_tabs -- https://example.com https://example.org` |
| Advanced | [`rewrite_requests`](examples/rewrite_requests.rs) | rewriting URLs and headers, mocking a JSON API, failing fonts, recording it all to HAR | `cargo run --example rewrite_requests -- https://example.com` |
| Advanced | [`upload_download`](examples/upload_download.rs) | file chooser interception + upload, catching and saving the resulting download (offline) | `cargo run --example upload_download` |
| Advanced | [`popups_dialogs`](examples/popups_dialogs.rs) | answering prompt/confirm dialogs, catching `window.open` popups, filling shadow DOM inputs (offline) | `cargo run --example popups_dialogs` |
| Advanced | [`proxy_rotation`](examples/proxy_rotation.rs) | a browser per proxy from a list, health probe, fingerprint aligned with each exit IP | `cargo run --example proxy_rotation -- proxies.txt https://example.com` |
| Advanced | [`fingerprint_audit`](examples/fingerprint_audit.rs) | launching several stored personas and checking every surface matches the fingerprint | `cargo run --example fingerprint_audit -- 3` |
| Advanced | [`resilient_scrape`](examples/resilient_scrape.rs) | telling `JugglerError` cases apart: retry timeouts, relaunch dead browsers, skip script errors | `cargo run --example resilient_scrape -- https://example.com https://example.invalid` |

Scheduled automations written in Rhai live in
[`examples/automation`](examples/automation) (see
[camoufox-automation](crates/camoufox-automation/README.md)).

`frames`, `drag_and_drop`, `keyboard_mouse`, `upload_download` and
`popups_dialogs` need no network (they load inline pages); the nightly
`Integration` workflow runs them on Linux, macOS and Windows.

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
    `examples/`, prebuilt CLI binaries for Linux,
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
49. **Fully typed protocol** — cookies (`Cookie`, `cookie_list`,
    `add_cookies`, `clear_cookies`), interception, dialogs, bindings,
    workers, media, zoom and cache all go through `protocol::commands`
50. **Video recording** — `page.record_video(path, VideoOptions)` writes
    the screencast to `.avi` (built-in Motion-JPEG writer) or, through
    ffmpeg, to `.mp4`/`.webm`/`.gif`; `VideoWriter` encodes frames you
    collect yourself

Ideas for future releases:

- Per-persona proxy assignment, with proxies benched like personas
