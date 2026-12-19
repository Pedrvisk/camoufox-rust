# Changelog

All notable changes to camoufox-rust. Versions apply to every crate in the
workspace.

## [Unreleased]

## [0.11.0] - 2026-12-19

This release adds the optional `camoufox-automation` crate (scheduled Rhai
automations with `camoufox auto` in the CLI), video recording, per-persona
proxies, browser pools, persona retirement and a fully typed protocol. It
has small breaking changes: automation timestamps are `jiff` types instead
of `chrono`, and `RotationBookkeeping` gained fields, so struct literals
need `..Default::default()` (see "Changed").

### Added (automation)

- New optional crate `camoufox-automation` for scheduled automations
  written in Rhai. An automation is one `.rhai` file whose first statement
  is `config(#{ ... })` (schedule, time zone, retries, timeout, persona,
  vars, webhooks); it is read without running the script.
- Schedules: cron with optional seconds and an IANA time zone, fixed
  intervals (`every`) and single runs (`once`), with `next`/`upcoming`
  previews and missed-slot listing.
- Automation store with a SQLite backend (`automation.sqlite` in
  `~/.cache/camoufox/automation`, or `CAMOUFOX_AUTOMATION_DIR`): scripts
  with versions, runs, run events, artifacts, per-automation script state
  and retention pruning.
- Encrypted secrets (ChaCha20-Poly1305, key in `secret.key` or
  `CAMOUFOX_AUTOMATION_KEY`) for tokens that scripts read with `secret()`.
- `camoufox auto` in the CLI behind the new `automation` feature (off by
  default): `validate`, `add`, `list`, `show`, `enable`, `disable`, `rm`,
  `next` and `secret set|list|rm`.
- Script runner: each run executes the Rhai script on a blocking thread
  with `browser` (Camoufox launched on the first `new_page()`), `vars`,
  page actions (`navigate`, `reload`, `evaluate`, `screenshot`,
  `save_html`, `wait_for_selector`, `press`, `type_text`,
  `solve_cloudflare`, …), locators (`click`, `fill`, `inner_text`,
  `get_attribute`, `count`, `nth`, `wait_for`, …), `log`/`warn`, `emit`,
  `fail`, `sleep`/`human_sleep`, `secret`, `state_get`/`state_set` and a
  single generic `http_request(#{ method, url, headers, query, json, body,
  form, multipart, timeout })`. (`goto` is reserved in Rhai, so pages use
  `navigate`.)
- Every run is saved: status, trigger, timings, a timeline of each step,
  log line and HTTP call (with duration), outputs, return value, error with
  script line, screenshots (plus one automatically on failure). Secret
  values are masked everywhere. Runs have a timeout and can be cancelled.
- CLI: `auto init <name> --template screenshot|extract|login|api`,
  `auto run <file|id> [--headed] [--var k=v]` (live timeline, exit code 2
  on failure), `auto history`, `auto show-run [--json]`,
  `auto logs [--follow]`, `auto artifacts`, `auto pin|unpin`.
- Scheduler: `camoufox auto serve [--watch <dir>] [--concurrency N]` runs
  every enabled automation on its schedule until Ctrl+C. It handles
  `jitter`, missed runs after downtime (`missed: "skip" | "run_once" |
  "catch_up"` with `missed_max_age` / `missed_max`), overlapping starts
  (`overlap: "skip" | "queue" | "allow"`), retries with exponential
  backoff (`retries`, `retry_backoff`) and a global concurrency limit.
  Automations added from another terminal are picked up within seconds;
  `--watch` keeps a folder of `.rhai` files in sync. A `daemon.lock` stops
  two daemons sharing one data directory, and runs cut off by a crash are
  marked `interrupted` on the next start.
- Webhooks: `on_failure` (after the last attempt), `on_recovered` and
  `on_success` POST a JSON summary of the run (automation, run id, status,
  error, failed step, outputs, the command to view it), optionally signed
  with HMAC-SHA256 in `X-Camoufox-Signature`; 3 delivery attempts, result
  saved in the run's timeline.
- Retention: the daemon deletes old runs and their files at start and every
  6 hours (`keep_runs`, `keep_days`, `keep_failed_days`); `auto prune [id]`
  does it on demand.
- `camoufox auto service install|uninstall|print`: runs `auto serve` in the
  background with systemd (user unit), launchd or Task Scheduler.
- Optional MySQL / MariaDB automation store (feature `mysql`; CLI feature
  `automation-mysql`): `--store mysql://user:pass@host/db` or
  `CAMOUFOX_AUTOMATION_STORE`. Tables are created on first use; CI runs the
  store tests against MySQL 8.4.
- Seven example automations in `examples/automation/` (API call, daily
  screenshot, price watcher, Telegram post, login with a secret, scrape to
  an API with multipart upload, Cloudflare check), each checked by the
  tests, and a full guide in `crates/camoufox-automation/README.md`.
- Exporting the run history: `auto history --json` / `--csv` (with
  `--since` / `--until` taking dates or ages, and `-n 0` for every run) and
  `auto show-run --csv` for a run's timeline. CSV follows RFC 4180, times are
  UTC. Library: `camoufox_automation::export`.
- `auto prune --older-than <age>` deletes finished runs by age, ignoring the
  `keep_*` settings; `--status` narrows it and `--dry-run` lists what would go
  with the size of its files. Store trait: `prunable_runs` and `delete_runs`
  (`prune_runs` is now built on them); `RunFilter` gains `since` / `until`.
- More script commands: `page.wait_for_network_idle()`, tabs and popups
  (`browser.pages()`, `browser.wait_for_popup()`, `page.bring_to_front()`,
  `page.is_closed()`), iframes (`page.frame(css)`, `page.frames()`,
  `page.wait_for_frame(url_part)`, with `locator`, `wait_for_selector`,
  `evaluate`, `content` and nested `frame` on a frame), uploads
  (`locator.set_input_files(path | [paths])`, `"@name"` for a file the run
  saved), downloads (`browser.wait_for_download()` saves the file in the
  run's files), element screenshots (`locator.screenshot(name)`) and
  `totp(key)` for 2FA codes (RFC 6238).
- Examples `multi_page_monitor` (several tabs, iframes, element
  screenshots), `login_2fa` (TOTP or one-use backup codes kept in state)
  and `weekly_report` (dashboard numbers, chart picture and CSV export sent
  to a webhook).

### Fixed

- `JugglerPage::screenshot` captured the top of the document instead of
  the viewport once the page was scrolled: `Page.screenshot` clips in
  document coordinates, so the scroll offset is now added.
- `JugglerPage::handle_dialog` removes the dialog from `dialogs()` right
  away instead of waiting for `Page.dialogClosed`, so a loop answering
  dialogs no longer sees the same one twice.
- `JugglerBrowser::set_download_options` now also applies to the browser
  contexts `new_page` creates; before, pages of a non-persistent browser
  produced no download events. New `set_context_download_options` for a
  single context.
- `cloudflare::solve` is `Send` again (it held a `thread_rng` across
  awaits), so it can run inside `tokio::spawn`.
- Keyboard input never reached the page: key events were sent as
  `keyDown`/`keyUp`/`rawKeyDown` with a `modifiers` field, which Juggler
  rejects. They are now `keydown`/`keyup` without it (`press_key`,
  `press_key_with`, `key_down`, `key_up`, `Locator::press`).
- Mouse-wheel scrolling looked broken (`window.scrollY` read 0 right after
  `wheel`): Firefox scrolls smoothly and asynchronously, so the position
  was read before the scroll had run. `wheel` now waits one frame before
  dispatching, as Playwright does, and the new `wheel_and_wait` returns
  only once the scroll has ended. The `keyboard_mouse` example uses it.

### Added

- `JugglerPage::wait_for_network_idle` (no request in flight or started
  for a quiet window, like Playwright's `networkidle`),
  `Locator::set_input_files` (no file chooser needed),
  `Locator::screenshot` (one element) and `JugglerPage::screenshot_area`.
- Advanced examples: `crawler`, `parallel_tabs`, `rewrite_requests`,
  `upload_download`, `popups_dialogs`, `proxy_rotation`,
  `fingerprint_audit`, `resilient_scrape`.
- Drag & drop: `JugglerPage::drag_and_drop` / `drag_and_drop_with` and
  `Locator::drag_to` fire the HTML5 drag events (`dragstart`, `dragover`,
  `drop`, `dragend`) through Juggler's native drag session.
- HTTP authentication: `set_http_credentials` on `JugglerPage` and
  `JugglerBrowser` (`Browser.setHTTPCredentials`), with `HttpCredentials`
  optionally scoped to one origin.
- Online/offline emulation: `set_offline` and `set_online_override` on
  `JugglerPage` and `JugglerBrowser` (`Browser.setOnlineOverride`).
- Browser pools: `Orchestrator::with_browser_pool(options, BrowserPoolOptions)`
  returns closed sessions' browsers to a pool and reuses them for later
  sessions of the same persona (`max_idle`, `max_uses`, `idle_timeout`,
  health check before reuse), with `close_idle`, `idle_browsers`,
  `OrchestratedSession::reused_browser` and `browser_uses`.
- `JugglerBrowser::close_pages` and `open_pages`: close everything opened
  through `new_page` (and its browser contexts) without closing the
  browser.
- Persona retirement: `Orchestrator::set_retirement_policy` with
  `RetirementPolicy` / `RetireAction` rests or retires personas whose block
  rate climbs; benched personas are skipped when picking a persona. Also
  `Orchestrator::resting`, `retired` and `reinstate`, and
  `RotationBookkeeping::load` / `is_benched`.
- `camoufox persona metrics [--store] [--sort] [--json]` prints per-persona
  visits, block rate, challenges, restarts and retirement status.
- Typed protocol commands `SetHttpCredentials`, `SetOnlineOverride`,
  `RemoveBrowserContext`, input dispatch (`DispatchMouseEvent`,
  `DispatchKeyEvent`, `DispatchWheelEvent`, `DispatchTapEvent`,
  `DispatchTouchEvent`), screencast (`StartScreencast`, `StopScreencast`,
  `ScreencastFrameAck`), permissions (`GrantPermissions`,
  `ResetPermissions`) and downloads (`SetDownloadOptions`,
  `CancelDownload`).
- Typed structs for every remaining command: cookies (`GetCookies`,
  `SetCookies`, `ClearCookies` and a `Cookie` struct that keeps unknown
  fields), interception (`ResumeInterceptedRequest`,
  `FulfillInterceptedRequest`, `AbortInterceptedRequest`), dialogs
  (`HandleDialog`, `SetInterceptFileChooserDialog`), bindings and init
  scripts (`AddBinding`, `SetInitScripts`), workers
  (`SendMessageToWorker`), `SetEmulatedMedia`, `SetZoom`,
  `SetTouchOverride`, `ClearCache`, `SetCacheDisabled` and
  `SetPageCacheDisabled`. The crate no longer sends any untyped command.
- Per-persona proxies: `Orchestrator::set_proxies` / `set_proxy_list` pin
  each persona to one proxy (least used first, kept across runs);
  `set_proxy_retirement_policy` rests or retires proxies whose block rate
  climbs, and their personas move to another proxy. Also
  `proxy_assignments`, `proxy_metrics`, `resting_proxies`,
  `retired_proxies`, `reinstate_proxy`, `OrchestratedSession::proxy` and
  `orchestrator::proxy_key` (passwords are never stored). Pooled browsers
  are reused only with the same proxy. New example `persona_proxies`.
- Video recording: `JugglerPage::record_video(path, VideoOptions)` returns a
  `VideoRecording`; `stop()` closes the file and returns a `VideoSummary`
  (frames, captured frames, duration, size). `.avi` is written natively
  as Motion-JPEG; other extensions are encoded by `ffmpeg`. Frames are
  placed by timestamp so playback runs in real time. `VideoWriter` is
  the encoder on its own. New example `record_video`.
- `JugglerPage::cookie_list`, `add_cookies` and `clear_cookies` (typed
  cookies; `cookies`/`set_cookies` still take raw JSON).
- Examples: `frames`, `drag_and_drop`, `keyboard_mouse`, `offline`,
  `basic_auth`, `intercept`, `session_state`, `screenshot`, `page_pool`,
  `browser_pool`, `persona_metrics`.

### Changed

- `camoufox-automation` and the CLI use `jiff` instead of the unmaintained
  `chrono` / `chrono-tz` (RUSTSEC-2026-0543, RUSTSEC-2026-0555). Model
  timestamps are `jiff::Timestamp` and `Run::duration()` returns
  `jiff::SignedDuration`. Stored rows keep the same text format, so
  existing SQLite and MySQL stores work unchanged; the time zone database
  is bundled, so `timezone` works on systems without tzdata.
- README: the Roadmap is gone; a Features section near the top lists only
  what is new since 0.9.1 (the crate READMEs document the whole API).
- Docs split per crate: every crate has its own `README.md` (also its
  crates.io page) with the detailed docs and links back to the main
  README, which is now an overview with a crate table, quick start and the
  examples.
- The examples moved from `crates/camoufox-juggler/examples` to a
  top-level `examples/` folder (the unpublished `camoufox-examples`
  workspace member); run them with `cargo run --example <name>`.
- `camoufox persona list` no longer shows the orchestrator's internal
  bookkeeping record.
- `RotationBookkeeping` gained `persona_proxies`, `proxy_metrics`,
  `proxies_retired`, `proxies_resting` and `proxy_rest_baseline`.
- `RotationBookkeeping` gained `retired`, `resting` and `rest_baseline`
  fields; code building it with a struct literal needs
  `..Default::default()`.
- `Permission` now serializes to Firefox's permission names (`geo`, …).
- The nightly `Integration` workflow runs the live browser tests on macOS
  and Windows as well as Linux; the live tests find the browser through
  `camoufox_pkgman::install_dir()` on every OS.

## [0.10.0] - 2026-12-19

This release follows the December 2026 code review: bug fixes, robustness
work, a friendlier API, a typed protocol layer and operational features
(see the Roadmap in the README). It contains breaking API changes
(see "Breaking changes").

### Fixed

- macOS: locate the Camoufox binary and `properties.json` inside the
  `.app` bundle (thanks @LeonAlvarez, #1).
- Proxy-auth extension parsed its config twice and never answered the
  challenge; the proxy bypass list was ignored.
- Extra HTTP headers were sent as `[name, value]` pairs instead of
  `{name, value}` objects.
- S3 store URLs had a double slash and no query separator; listing now
  paginates and unescapes keys.
- The orchestrator's rotation record could be picked as a persona,
  `concurrency` was ignored, and launch arguments were passed twice.
- Temporary profiles leaked and browsers were orphaned on failed
  launches; events could be lost between page commands; user.js values
  were not escaped.
- Detached iframes left stale execution contexts behind.

### Added

- `page.locator(css)` and `page.wait_for_selector` with auto-waiting
  actions.
- Frame API: `page.frames()`, `frame_for_element`, `wait_for_frame` and
  `Frame` handles with frame-scoped locators.
- `ProxyConfig::parse` (one parser for every proxy spelling) and
  `LaunchOptions::builder()`.
- Popups via `browser.popup_events()`.
- `PagePool` for reusing pages, also as `session.page_pool(..)`.
- Health checks (`browser.health_check`, `page.health_check`) and
  `session.ensure_healthy` / `session.restart`.
- Per-persona metrics (`session.record`, `orchestrator.metrics()`).
- Typed protocol layer: `protocol::commands` with `Connection::call` and
  `protocol::events` with `Event::decode`.
- Runnable examples in `examples`.
- Release workflow for CLI binaries (Linux x86_64/arm64, macOS
  arm64/x86_64, Windows) and a manual crates.io publish workflow.

### Changed

- Atomic browser install with streamed downloads; the GeoIP reader is
  cached; SQLite runs off the async runtime; SOCKS proxies work for GeoIP.
- Proxy credentials live in the launch profile with owner-only
  permissions.
- Unix pipes are reactor-driven (`tokio::net::unix::pipe`); frames up to
  256 MiB are accepted.
- Logging uses `tracing` with `browser` and `page` spans.
- `page.rs` is split into `page/` modules.
- MSRV is Rust 1.89; dependencies upgraded; `cargo audit` runs in CI.

### Breaking changes

- `JugglerError` variants: `Command { method, message, data }`,
  `Evaluation { message, value }` and `Timeout { operation, after }`
  replace string payloads, and the enum is `#[non_exhaustive]`.
- `Connection::new` takes any `AsyncRead`/`AsyncWrite`;
  `PipeTransport` fields use `PipeReader`/`PipeWriter`.
- The untyped helpers in `protocol` (`navigate`, `evaluate`,
  `proxy_options`, `http_headers`, …) are replaced by
  `protocol::commands`.
- `ProxyConfig` moved to `camoufox::proxy` (still re-exported from
  `camoufox::builder`); `proxyauth::provision` takes the profile
  directory.
- `log` is replaced by `tracing` (events still reach `log` when no
  subscriber is installed).
- `camoufox-store` enables only `sqlite` by default.

## [0.9.1] and earlier

See the git history.
