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
| [`examples`](examples) | 26 runnable programs (`cargo run --example <name>`), not published | [table below](#examples) |

## Features

What is new in camoufox-rust since 0.9.1. Each crate README documents the
whole API, including everything that was already there.

- **Scheduled automations** — the new optional `camoufox-automation`
  crate runs Rhai scripts on cron, interval or one-off schedules, with a
  run history, encrypted secrets and `camoufox auto` in the CLI (see
  [its README](crates/camoufox-automation/README.md)): a scheduler daemon
  (`auto serve`, also as a system service) with retries, missed-run and
  overlap policies, webhooks, retention, `--dry-run`, history export to
  JSON/CSV, an optional MySQL store and script commands for tabs,
  iframes, uploads, downloads, element screenshots and TOTP codes
- **Auto-waiting selectors** — `page.locator(css)` re-queries on every
  action and waits until the element is attached, visible, enabled and
  editable before `click`, `fill`, `hover`, `press`, `text_content`…;
  `page.wait_for_selector` and `ElementState` waits
- **Frames** — `page.frames()`, `page.frame_for_element(css)`,
  `page.wait_for_frame(url)` and `Frame` handles with `evaluate`,
  `content` and frame-scoped locators that click inside iframes
- **Popups** — `browser.popup_events()` yields pages opened by content
  (`window.open`, `target=_blank`)
- **One proxy parser** — `ProxyConfig::parse` (built on `url`) handles
  every spelling (credentials, percent-encoding, IPv6, socks5h/socks4a,
  default ports) for the launcher, the auth extension, the driver and
  the CLI
- **`LaunchOptions::builder()`** — chainable, validating builder for the
  30+ launch options
- **Page pools** — `PagePool` / `session.page_pool(..)` reuse idle pages
  across many URLs with caps on pages, idle pages and uses
- **Health checks & restarts** — `browser.health_check`,
  `page.health_check` and `session.ensure_healthy`, which relaunches a
  hung or crashed browser with the same persona
- **Per-persona metrics** — visits, blocks and Cloudflare challenges per
  persona, persisted with the rotation state (`orchestrator.metrics()`)
- **Typed protocol & errors** — `protocol::commands` / `Connection::call`,
  `protocol::events` / `Event::decode`, and `JugglerError` variants that
  carry the method, message and timeout
- **`tracing` logging** — `browser{pid, version}` and `page{target}`
  spans; reactor-driven Unix pipes for the transport
- **Robust install** — atomic, streamed browser installs; proxy
  credentials kept in the launch profile with owner-only permissions;
  cached GeoIP reader; SQLite off the async runtime
- **Examples & releases** — runnable programs in
  `examples/`, prebuilt CLI binaries for Linux,
  macOS and Windows on every GitHub Release
- **Drag & drop** — `page.drag_and_drop(from, to)` and
  `locator.drag_to(&target)` fire real HTML5 drag events through
  Juggler's native drag session (`Page.dispatchMouseEvent`, which drives
  `dispatchDragEvent` in the content process)
- **HTTP basic auth** — `set_http_credentials` on pages and browsers
  (`Browser.setHTTPCredentials`), optionally scoped to one origin
- **Online/offline emulation** — `set_offline` / `set_online_override`
  (`Browser.setOnlineOverride`)
- **Browser pools** — `Orchestrator::with_browser_pool` keeps browsers
  alive between sessions and reuses them for the same persona
  (`BrowserPoolOptions`, `close_idle`, `JugglerBrowser::close_pages`)
- **Live tests on every OS** — the nightly `Integration` workflow runs
  the browser tests on Linux, macOS and Windows
- **Persona retirement** — `RetirementPolicy` rests or retires personas
  whose block rate climbs (`resting`, `retired`, `reinstate`)
- **`camoufox persona metrics`** — per-persona table or JSON from the CLI
- **More examples** — frames, drag & drop, input, offline, basic auth,
  interception, session state, screenshots, page and browser pools,
  persona metrics
- **Fully typed protocol** — every command goes through a
  `protocol::commands` struct: input dispatch, screencast, permissions,
  downloads, cookies (`Cookie`, `cookie_list`, `add_cookies`,
  `clear_cookies`), interception, dialogs, bindings, workers, media, zoom
  and cache
- **Video recording** — `page.record_video(path, VideoOptions)` writes
  the screencast to `.avi` (built-in Motion-JPEG writer) or, through
  ffmpeg, to `.mp4`/`.webm`/`.gif`; `VideoWriter` encodes frames you
  collect yourself
- **Per-persona proxies** — `Orchestrator::set_proxy_list` pins each
  persona to one proxy (least used first, kept across runs); proxies get
  their own metrics and `set_proxy_retirement_policy` benches the ones
  that get blocked, moving their personas elsewhere
- **Network idle, uploads & element shots** —
  `page.wait_for_network_idle`, `locator.set_input_files` (no file
  chooser), `locator.screenshot` and `page.screenshot_area`
- **Reliable scrolling** — `wheel_and_wait` returns once Firefox's
  smooth scroll has ended

## Quick start

```bash
cargo install camoufox-cli
camoufox fetch                                     # download the browser
camoufox launch https://example.com --headless --screenshot out.png
```

As a library:

```toml
[dependencies]
camoufox = "0.11"
camoufox-juggler = "0.11"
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
| Scale | [`persona_proxies`](examples/persona_proxies.rs) | one proxy pinned per persona from a list, benching proxies that get blocked | `cargo run --example persona_proxies -- proxies.txt shop.example news.example` |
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

One click: bump the version and the CHANGELOG on `main`, then run Actions >
**New release** > Run workflow; it tags `v<version>`, creates the GitHub
Release, builds the CLI binaries and publishes the crates.

Publishing a GitHub Release by hand whose tag matches the workspace version (for
example `v0.11.0`) builds the CLI archives and publishes every crate to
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
