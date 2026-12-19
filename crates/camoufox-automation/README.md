# camoufox-automation

Scheduled browser automations for [camoufox-rust](../../README.md), written
in [Rhai](https://rhai.rs).

[← Back to the main README](../../README.md) · [Examples](../../examples/automation/)

An automation is **one `.rhai` file**. Its first statement is a `config(#{ ... })`
block with the schedule, retries, persona and other settings. The rest of the file
is the script that drives the browser and calls APIs. You add the file with the
CLI, and `camoufox auto serve` runs it on schedule. Every run is saved with a
timeline of its steps, its screenshots, its HTTP calls and any error, so you can
check what happened later.

```rhai
config(#{
    schedule: "0 0 9 * * MON-FRI",       // 09:00 on weekdays
    timezone: "America/Sao_Paulo",
    retries: 1,
});

let page = browser.new_page();
page.navigate("https://example.com");
page.screenshot("home");
emit("title", page.evaluate("document.title"));
```

## Contents

- [Getting started](#getting-started)
- [How it works](#how-it-works)
- [The `config()` block](#the-config-block)
- [Script API](#script-api)
- [HTTP calls](#http-calls)
- [Secrets](#secrets)
- [State between runs](#state-between-runs)
- [Running on a schedule](#running-on-a-schedule)
- [Run history](#run-history)
- [Exporting the history](#exporting-the-history)
- [Dry runs](#dry-runs)
- [Webhooks](#webhooks)
- [Running as a service](#running-as-a-service)
- [Old runs](#old-runs)
- [CLI reference](#cli-reference)
- [Examples](#examples)
- [MySQL or MariaDB](#mysql-or-mariadb)
- [Using it from Rust](#using-it-from-rust)

## Getting started

The automation commands live behind the CLI's `automation` feature, which is
off by default:

```bash
cargo install camoufox-cli --features automation
camoufox fetch                      # download the Camoufox browser once
```

To create, test and schedule your first automation:

```bash
# 1. Create a file from a template (screenshot, extract, login, api)
camoufox auto init my_site --template screenshot

# 2. Edit my_site.rhai, then check it: syntax, config and schedule
camoufox auto validate my_site.rhai
camoufox auto next my_site.rhai     # the next 5 start times

# 3. Run it once now and watch each step
camoufox auto run my_site.rhai --headed

# 4. Save it and start the scheduler
camoufox auto add my_site.rhai
camoufox auto serve
```

To keep a folder of scripts in sync instead of adding them one by one, run
`camoufox auto serve --watch ./automations`. New or edited `.rhai` files in that
folder are picked up within seconds.

## How it works

```
my_site.rhai ──auto add──▶ store (SQLite) ◀──── auto serve (scheduler)
                              │                       │ at each start time
                              │                       ▼
                              │                 runs the script:
                              │                 browser · http_request · secrets · state
                              ▼                       │
                  history: runs, steps, files ◀───────┘
                  (auto history / show-run / logs / artifacts)
```

- **Reading the config.** `config()` is read without running the rest of the
  script, so `validate`, `add` and `next` never open a browser or call an API.
- **Storing.** `auto add` saves the script in the store and keeps every version.
  Running `add` again with the same file updates it. Editing the file does
  nothing until you add it again, unless the daemon watches its folder.
- **Running.** Each run executes the script on its own thread. The browser starts
  on the first `browser.new_page()`, so scripts that only call APIs never launch
  one. A run ends when the script ends, calls `fail(...)`, hits an error or goes
  past its `timeout`.
- **Recording.** Every page action, `log`, `emit` and HTTP call is written to the
  run's timeline with its duration. When a run fails, a screenshot of the page is
  saved. Secret values are masked everywhere.
- **Storage location.** Data lives in `~/.cache/camoufox/automation` (set
  `CAMOUFOX_AUTOMATION_DIR` to change it). That folder holds `automation.sqlite`,
  the encryption key `secret.key` and the run files under `artifacts/`.

## The `config()` block

`config()` must be the first statement of the file. Every key is optional, and
unknown keys are reported as errors so a typo never goes unnoticed. Durations
can be a number of seconds or text such as `"45s"`, `"5m"`, `"1h30m"` or `"2d"`.

| Key | Default | Meaning |
|---|---|---|
| `id` | file name | Stable id used by the CLI (`a-z`, `0-9`, `_`, `-`) |
| `name`, `description` | | Shown in `auto list` and `auto show` |
| `enabled` | `true` | Whether the scheduler runs it (`auto enable/disable` too) |
| `schedule` | | Cron expression, seconds optional: `"0 */30 8-20 * * MON-FRI"` |
| `every` | | Fixed interval counted from the end of the last run: `"45m"` |
| `once` | | A single run at a local time: `"2027-01-10T09:00"` |
| `timezone` | `UTC` | IANA zone for `schedule` and `once`, such as `"America/Sao_Paulo"` |
| `jitter` | `0` | Random delay added to each start: `"5m"` |
| `missed` | `"skip"` | What to do with starts missed while the daemon was down: `"skip"`, `"run_once"` or `"catch_up"` |
| `missed_max_age` | `"6h"` | `run_once`: ignore a missed start older than this |
| `missed_max` | `10` | `catch_up`: run at most this many missed starts |
| `overlap` | `"skip"` | When a start comes while the last run is still going: `"skip"`, `"queue"` (run right after) or `"allow"` |
| `timeout` | `"10m"` | The run is stopped after this |
| `retries` | `0` | Extra attempts after a failure or timeout |
| `retry_backoff` | `"1m"` | Delay before the first retry, doubled each time |
| `persona` | | Stored persona to browse as (same fingerprint and cookies each run) |
| `store` | `file` | Persona store, the same spec as `camoufox --store` |
| `os` | random | Fingerprint OS when no persona is given: `windows`, `macos`, `linux` |
| `headless` | `true` | `false` shows the window (`auto run --headed` also does this) |
| `proxy` | | `http://user:pass@host:port`, `socks5://…` |
| `solve_cloudflare` | `false` | Turns on humanized input and COOP off for `page.solve_cloudflare()` |
| `vars` | `#{}` | Values the script reads as `vars.name`; `auto run --var name=value` overrides them |
| `on_failure`, `on_success`, `on_recovered` | | Webhooks, see [Webhooks](#webhooks) |
| `keep_runs` | `200` | Keep at most this many runs |
| `keep_days` | `30` | Delete successful runs older than this many days |
| `keep_failed_days` | `90` | Delete failed runs older than this many days |
| `screenshot_on_error` | `true` | Save a screenshot when the run fails |
| `max_operations` | unlimited | Rhai operation budget, in addition to `timeout` |

Use only one of `schedule`, `every` or `once`. An automation with none of them
runs only when you start it with `auto run`.

Cron fields are `sec min hour day month weekday`. A five-field expression starts
at the minute. Some examples:

| Expression | Runs |
|---|---|
| `0 0 9 * * *` | Every day at 09:00 |
| `0 0 9,18 * * MON-FRI` | 09:00 and 18:00 on weekdays |
| `0 */15 8-20 * * *` | Every 15 minutes from 08:00 to 20:45 |
| `0 0 0 1 * *` | At midnight on the first day of each month |

## Script API

Scripts are plain Rhai: variables, `if`, `for`, functions, arrays (`[]`) and
maps (`#{}`). On top of that, a script has the following.

**Globals**

| Function | What it does |
|---|---|
| `browser.new_page()` | Opens a tab (launches Camoufox on first use) and returns a page |
| `browser.pages()` | The open tabs, popups included, as an array of pages |
| `browser.wait_for_popup()`, `browser.wait_for_popup(ms)` | Waits for the next tab the site opens itself (`target=_blank`, `window.open`) and returns it (default 30 s) |
| `browser.wait_for_download()`, `browser.wait_for_download(ms)` | Waits for the next finished download and saves it in the run's files, see [Uploads and downloads](#uploads-and-downloads) (default 60 s) |
| `vars` | The `vars` map from `config()` (with `--var` overrides) |
| `log(text)`, `warn(text)` | Adds a line to the run's timeline (`print` works too) |
| `emit(key, value)` | Saves a value in the run's outputs (`auto show-run`) |
| `fail(message)` | Stops the run and marks it failed |
| `sleep(ms)` | Waits |
| `human_sleep(min_ms, max_ms)` | Waits a random time in that range |
| `secret(name)` | Reads a stored secret, see [Secrets](#secrets) |
| `state_get(key)`, `state_set(key, value)` | Values kept between runs, see [State](#state-between-runs) |
| `http_request(#{...})` | Any HTTP call, see [HTTP calls](#http-calls) |
| `now()`, `now_ms()` | Current time as RFC 3339 text, or as Unix milliseconds |
| `run_id()` | This run's id |
| `dry_run()` | `true` in a [dry run](#dry-runs) |
| `totp(key)`, `totp(key, digits, period_secs)` | The current 2FA code for a base32 key, see [Two-factor codes](#two-factor-codes) |

The value of the script's last expression is saved as the run's result.

**Page**

| Method | What it does |
|---|---|
| `page.navigate(url)`, `page.navigate(url, timeout_ms)` | Opens a URL and waits for it to load (`goto` is a reserved word in Rhai) |
| `page.reload()` | Reloads |
| `page.url()`, `page.content()` | Current URL and HTML |
| `page.evaluate(js)` | Runs JavaScript and returns its value (numbers, text, arrays, maps) |
| `page.wait_for_selector(css)`, `page.wait_for_selector(css, ms)` | Waits until an element appears |
| `page.wait_for_network_idle()`, `page.wait_for_network_idle(ms)` | Waits until no request is in flight or started for 500 ms (default limit 30 s). Call it right after the action that starts the traffic; WebSockets don't count |
| `page.locator(css)` | An element handle, see below |
| `page.frame(css)` | The iframe matching `css`, see [Frame](#frames-iframes) |
| `page.frames()` | Every iframe of the page, as frames |
| `page.wait_for_frame(url_part)`, `page.wait_for_frame(url_part, ms)` | Waits for an iframe whose URL contains `url_part` |
| `page.bring_to_front()` | Makes this tab the active one |
| `page.is_closed()` | Whether the tab was closed |
| `page.press(key)`, `page.type_text(text)` | Keyboard input on the focused element |
| `page.set_viewport_size(w, h)` | Window size |
| `page.cookies()` | The page's cookies |
| `page.solve_cloudflare()`, `page.solve_cloudflare(secs)` | Solves a Cloudflare challenge if shown and returns what happened |
| `page.screenshot(name)` | Saves a PNG in the run's files |
| `page.save_html(name)` | Saves the HTML in the run's files |
| `page.close()` | Closes the tab |

**Locator**, returned by `page.locator(css)`

| Method | What it does |
|---|---|
| `.nth(i)`, `.first()`, `.last()` | Picks one of the matches |
| `.timeout(ms)` | Changes how long actions wait for the element |
| `.click()`, `.dblclick()`, `.hover()` | Mouse actions |
| `.fill(text)`, `.type_text(text)`, `.press(key)` | Typing |
| `.inner_text()`, `.text_content()`, `.input_value()`, `.get_attribute(name)` | Reading |
| `.count()`, `.is_visible()` | Checks |
| `.wait_for()`, `.wait_for(state)` | Waits for `"visible"`, `"hidden"`, `"attached"` or `"detached"` |
| `.screenshot(name)` | Saves a PNG of just this element in the run's files, scrolling it into view |
| `.set_input_files(path)`, `.set_input_files([paths])` | Puts files in an `<input type=file>`, see [Uploads and downloads](#uploads-and-downloads) |
| `.selector()` | The CSS selector |

### Frames (iframes)

Page methods look in the page itself. To work inside an iframe, get it with
`page.frame(css)` (by the `<iframe>` element) or `page.wait_for_frame(url_part)`
(by its URL). A frame has the same lookups as a page, and its locators work like
any other:

| Method | What it does |
|---|---|
| `frame.locator(css)`, `frame.wait_for_selector(css[, ms])` | Elements inside the iframe |
| `frame.frame(css)` | An iframe inside this iframe |
| `frame.evaluate(js)`, `frame.content()`, `frame.url()` | JavaScript, HTML and URL of the iframe |

```rhai
let checkout = page.frame("iframe#payment");
checkout.locator("input[name=card]").fill(secret("card_number"));
checkout.locator("button[type=submit]").click();
```

### Tabs and popups

Every `browser.new_page()` is a separate tab, so a script can open several
pages and read them one after the other (see
[`multi_page_monitor.rhai`](../../examples/automation/multi_page_monitor.rhai)).
Tabs the site opens itself are caught too:

```rhai
page.locator("a[target=_blank]").click();
let popup = browser.wait_for_popup();
popup.wait_for_selector("h1");
log(popup.url());
popup.close();
page.bring_to_front();
```

### Uploads and downloads

`locator.set_input_files(...)` fills an `<input type=file>` directly, with no
file picker. Give a path, an array of paths, or `"@name"` for a file this run
already saved (a screenshot or a download). Relative paths are read from the
folder `camoufox auto` runs in, so absolute paths in `vars` are safer.

Downloads are always on. `browser.wait_for_download()` waits for the next
download to finish (start it first, for example by clicking the link), moves it
into the run's files and returns
`#{ name, artifact, path, url, bytes }`. `name` is the server's file name;
`artifact` is the name to use with `"@..."` in `set_input_files` or in an
`http_request` multipart upload:

```rhai
page.locator("button.export").click();
let csv = browser.wait_for_download();
http_request(#{ method: "POST", url: vars.hook, multipart: #{ file: `@${csv.artifact}` } });
```

Downloads that finish while nobody waits are kept in order, so a script can
click first and wait later.

### Two-factor codes

`totp(key)` returns the current 6-digit code (30 s step) for the base32 key the
site shows when you turn on two-factor authentication, usually as the text
under the QR code. Store the key as a secret and the code is computed at login
time, the same as an authenticator app would show:

```rhai
page.locator("input[name=otp]").fill(totp(secret("portal_totp_key")));
```

`totp(key, 8, 60)` gives 8 digits on a 60 s step for sites that use other
settings. For one-use backup codes instead, keep them in a secret and remember
how many were used with `state_set`; see
[`login_2fa.rhai`](../../examples/automation/login_2fa.rhai).

## HTTP calls

There is a single function for every integration: `http_request`. Telegram,
WhatsApp providers, Slack, Discord, your own API or a spreadsheet webhook all work
the same way, and it can call any URL.

```rhai
let r = http_request(#{
    method: "POST",                     // GET (default), POST, PUT, PATCH, DELETE…
    url: "https://api.example.com/items",
    headers: #{ Authorization: `Bearer ${secret("api_token")}` },
    query: #{ page: 1 },                // added to the URL
    json: #{ name: "x", tags: ["a"] },  // or body: "raw text", or form: #{...}
    timeout: "15s",                     // default 30s
});

if !r.ok { fail(`API answered ${r.status}: ${r.text}`); }
log(r.json.id);
```

The options are `method`, `url`, `headers`, `query`, and one body: `json`, `body`
(text), `form` (URL-encoded) or `multipart`. The `timeout` option is optional. In
`multipart`, a value that starts with `@` attaches a file: `"@home"` is the
screenshot this run saved as `home`, and any other value after `@` is read as a
path.

The function returns `#{ status, ok, headers, json, text }`. `json` is `()` when
the body is not JSON. A non-2xx answer does not stop the script: check `r.ok`.
Each call is saved in the timeline with its URL, status, duration and the start of
the response, with secrets masked.

Sending a Telegram message, for example:

```rhai
http_request(#{
    method: "POST",
    url: `https://api.telegram.org/bot${secret("telegram_token")}/sendMessage`,
    json: #{ chat_id: vars.chat_id, text: "Done!" },
});
```

## Secrets

Tokens and passwords are stored encrypted (ChaCha20-Poly1305) and read with
`secret("name")`, so they never sit in a script.

```bash
camoufox auto secret set telegram_token      # asks for the value
echo "$TOKEN" | camoufox auto secret set api_token
camoufox auto secret list                    # names only
camoufox auto secret rm api_token
```

Once a script reads a secret, its value is replaced by `***` in logs, outputs,
errors and saved HTTP calls. The key is in `secret.key` in the data folder. Set
`CAMOUFOX_AUTOMATION_KEY` (base64, 32 bytes) to keep it elsewhere, for example on
a server. If the key is lost, the secrets have to be set again.

## State between runs

`state_set(key, value)` saves any value (number, text, array, map) for this
automation, and `state_get(key)` reads it back in a later run. It returns `()`
when nothing was saved yet. This is how a script notices changes:

```rhai
let price = /* read from the page */ 99.9;
let last = state_get("last_price");
if last == () || price < last {
    http_request(#{ method: "POST", url: vars.notify_url, json: #{ price: price } });
}
state_set("last_price", price);
```

## Running on a schedule

```bash
camoufox auto serve                         # until Ctrl+C
camoufox auto serve --watch ./automations   # also sync this folder
camoufox auto serve --concurrency 4         # runs at the same time (default 2)
```

The daemon prints one line per event:

```
2026-12-19 09:00:00 scheduler started: 3 automation(s), 3 enabled, concurrency 2
2026-12-19 09:00:00 daily_screenshot: started (schedule, attempt 1)
2026-12-19 09:00:04 daily_screenshot: succeeded in 3.8s (run daily_screenshot-20261219090000-1a2b)
2026-12-19 09:30:00 price_watch: failed in 12.0s: no price in '' (run price_watch-…)
2026-12-19 09:30:00 price_watch: retry 1/2 in 1m
```

- You can add, update, enable or disable automations from another terminal while
  it runs. Changes are picked up within seconds.
- Only one daemon can use a data folder at a time (`daemon.lock`).
- When the daemon was down, each automation's `missed` setting decides what
  happens. Runs that a crash cut off are marked `interrupted`.
- On Ctrl+C, it stops starting new runs and waits for the running ones to finish.

To keep it running in the background, see [Running as a service](#running-as-a-service).

## Run history

```bash
camoufox auto history                       # latest runs of all automations
camoufox auto history price_watch --status failed -n 50
camoufox auto show-run <run-id>             # summary, timeline, outputs, files, error
camoufox auto show-run <run-id> --json
camoufox auto logs <run-id> --follow        # follow a run that is going on
camoufox auto artifacts <run-id> -o ./out   # copy its screenshots and HTML
camoufox auto pin <run-id>                  # never delete this one
```

A run is `queued`, `running`, `succeeded`, `failed`, `timed_out`, `cancelled` or
`interrupted`. It also records its trigger (`schedule`, `manual`, `retry`,
`catch_up`), its attempt number, the automation version that ran, and the persona
used. Old runs are deleted according to `keep_runs`, `keep_days` and
`keep_failed_days`. Pinned runs are never deleted.

## Exporting the history

`auto history` and `auto show-run` can print JSON or CSV instead of a table, to
load into a spreadsheet, a script or another database:

```bash
camoufox auto history --json -n 0 > runs.json            # every run (-n 0 = all)
camoufox auto history price_watch --csv > price_watch.csv
camoufox auto history --status failed --since 7d --csv   # failures of the last week
camoufox auto history --since 2026-12-01 --until 2026-12-08 --json
camoufox auto show-run <run-id> --json                   # run + timeline + files
camoufox auto show-run <run-id> --csv > timeline.csv     # the timeline, one event per row
```

- `--since` and `--until` take a date (`2026-12-01`), a date and time
  (`2026-12-01T08:00`, both in your local time zone), an RFC 3339 time
  (`2026-12-01T08:00:00Z`) or an age back from now (`7d`, `12h`, `1h30m`). They
  filter on when the run was created; `--until` excludes that instant.
- JSON is the same record the store keeps: `history --json` prints an array of
  runs, `show-run --json` an object with `run`, `events` and `artifacts`.
- CSV has a header row and follows RFC 4180 (cells with commas, quotes or line
  breaks are quoted). Run columns: `id`, `automation_id`, `status`, `trigger`,
  `attempt`, `version`, `scheduled_for`, `created_at`, `started_at`,
  `finished_at`, `duration_ms`, `persona_id`, `pinned`, `error`, `outputs`,
  `result`. Timeline columns: `run_id`, `seq`, `at`, `kind`, `level`, `message`,
  `duration_ms`, `data`. Nested values (`outputs`, `result`, `data`) are JSON text.
- Times are always UTC (`2026-12-19T09:00:00.000Z`) in both formats, so exports
  from different machines line up.
- Secrets are masked in exports just like on screen: the store never holds them.

From Rust, the same CSV comes from `camoufox_automation::export::runs_csv` and
`events_csv`, and the runs themselves are `Serialize`.

## Dry runs

`auto run --dry-run` runs the script, browser steps included, but sends nothing
out. Use it to try a script that posts to an API or fires webhooks without
spamming them:

```bash
camoufox auto run price_watch.rhai --dry-run
```

In a dry run:

- `http_request` sends nothing. The timeline gets a `dry run: would send POST
  https://…` line, and its details (`auto show-run --json`) hold the method, the
  final URL with its query, the headers and the start of the body, with secrets
  masked. The script gets a stand-in answer:
  `#{ status: 200, ok: true, dry_run: true, headers: #{}, json: (), text: "" }`.
  Code that reads fields of `r.json` should check `dry_run()` first.
- `on_success`, `on_failure` and `on_recovered` webhooks are not sent. The
  timeline shows each one that would have gone out, with its payload.
- `state_set` keeps values for this run only, so the next real run still sees
  the stored state. `state_get` reads the stored state, or what this run set.
- The run is saved in the history like any other (its first timeline line says
  `dry run started`), but it does not count as the automation's last run, so it
  never triggers `on_recovered` later.

From Rust, set `RunOptions { dry_run: true, .. }`.

## Webhooks

```rhai
config(#{
    on_failure:   #{ webhook: "https://example.com/hooks/failed", hmac_secret: "hook_key" },
    on_recovered: #{ webhook: "https://example.com/hooks/ok-again" },
    on_success:   #{ webhook: "https://example.com/hooks/done" },
});
```

Each URL receives a JSON POST when a run ends:

- `on_failure` fires when a run fails or times out and no retry follows. With
  `retries: 2`, it fires only after the last attempt.
- `on_recovered` fires when a run succeeds right after a failed one.
- `on_success` fires after every successful run.

```json
{
  "event": "failure",
  "automation": { "id": "price_watch", "name": null, "version": 3 },
  "run": {
    "id": "price_watch-20261219093000-5f1c",
    "status": "failed",
    "trigger": "retry",
    "attempt": 3,
    "scheduled_for": "2026-12-19T09:30:00Z",
    "started_at": "2026-12-19T09:33:00Z",
    "finished_at": "2026-12-19T09:33:12Z",
    "duration_ms": 12000,
    "error": "no price in '' (line 24)",
    "failed_step": "read text .price >> nth=0",
    "outputs": {}
  },
  "view": "camoufox auto show-run price_watch-20261219093000-5f1c"
}
```

With `hmac_secret`, which is the name of a stored secret, the header
`X-Camoufox-Signature: sha256=<hex>` holds the HMAC-SHA256 of the body keyed with
that secret. Your endpoint can check it to know the call is genuine. A delivery is
tried up to 3 times, and the result is saved in the run's timeline. Secrets are
masked in the body as everywhere else.

To get the failure in Telegram or any chat, point the webhook at a small endpoint
of yours, or send the message from the script itself with `http_request`.

## Running as a service

`auto service install` keeps `auto serve` running in the background and starts it
when you log in. It uses systemd on Linux, launchd on macOS and Task Scheduler on
Windows:

```bash
camoufox auto service print --watch ~/automations      # see what would be installed
camoufox auto service install --watch ~/automations --concurrency 3
camoufox auto service uninstall
```

- **Linux** writes `~/.config/systemd/user/camoufox-auto.service` and enables it.
  Logs: `journalctl --user -u camoufox-auto -f`. On a server, run
  `loginctl enable-linger $USER` so it keeps running after you log out.
- **macOS** writes `~/Library/LaunchAgents/dev.camoufox.auto.plist` and loads it.
  The log goes to `daemon.log` in the data folder.
- **Windows** creates the `camoufox-auto` task, which runs at logon.

The `CAMOUFOX_AUTOMATION_*` and `CAMOUFOX_INSTALL_DIR` variables set when you run
`install` are copied into the service. `--no-start` only writes the file.

## Old runs

Every automation keeps at most `keep_runs` runs (default 200). Successful runs
older than `keep_days` (30) and failed ones older than `keep_failed_days` (90) are
deleted together with their screenshots. The daemon does this when it starts and
every 6 hours. `camoufox auto prune [id]` does it right away. Pinned runs and runs
still going are never deleted.

`auto prune` can also clean up by age, ignoring the `keep_*` settings, and show
what it would delete first:

```bash
camoufox auto prune --dry-run                                # what the keep_* settings would delete now
camoufox auto prune --older-than 30d --dry-run               # list runs older than 30 days, delete nothing
camoufox auto prune --older-than 30d                         # delete them, with their files
camoufox auto prune price_watch --older-than 7d --status failed
```

- `--older-than <age>` (`30d`, `12h`, `1h30m`) deletes every finished run created
  more than that long ago, whatever its status, unless `--status` narrows it.
- `--status` (`succeeded`, `failed`, `timed_out`, `cancelled`, `interrupted`)
  works with or without `--older-than`.
- `--dry-run` prints each run it would delete and the total size of its files.
- The output ends with how many runs and files were deleted and how much space
  that freed. Pin a run (`auto pin`) to keep it through any prune.

## CLI reference

All commands take `--store <spec>`: `sqlite`, `sqlite:<path>`, `memory` or
`mysql://user:pass@host/db` (see [MySQL or MariaDB](#mysql-or-mariadb)). The
default is `$CAMOUFOX_AUTOMATION_STORE`, otherwise SQLite in the data folder.

| Command | What it does |
|---|---|
| `auto init <name> [-t screenshot\|extract\|login\|api] [--dir .]` | New `.rhai` file from a template |
| `auto validate <file\|id>` | Checks syntax, `config()` and schedule |
| `auto next <file\|id> [-n 5]` | Next start times |
| `auto add <files…>` | Adds or updates automations |
| `auto list` | Automations with their next and last run |
| `auto show <id> [--script]` | Settings and script (`--script > file.rhai` exports it) |
| `auto enable <id>`, `auto disable <id>` | Turns scheduling on or off |
| `auto rm <id>` | Removes an automation and its history |
| `auto run <file\|id> [--headed] [--var k=v] [--dry-run]` | Runs now and prints each step; exits with code 2 on failure. `--dry-run` sends no HTTP call or webhook, see [Dry runs](#dry-runs) |
| `auto serve [--watch dir] [--concurrency N]` | The scheduler |
| `auto history [id] [--status s] [-n 20] [--since w] [--until w] [--json\|--csv]` | Past runs; `-n 0` = all. See [Exporting the history](#exporting-the-history) |
| `auto show-run <run-id> [--json\|--csv]` | Everything a run recorded; `--csv` prints its timeline |
| `auto logs <run-id> [--follow]` | A run's timeline |
| `auto artifacts <run-id> [-o dir]` | Copies a run's files |
| `auto pin <run-id>`, `auto unpin <run-id>` | Keeps a run forever, or not |
| `auto prune [id] [--older-than age] [--status s] [--dry-run]` | Deletes old runs now, by the `keep_*` settings or by age, see [Old runs](#old-runs) |
| `auto service install\|uninstall\|print` | Background service (systemd, launchd, Task Scheduler) |
| `auto secret set\|list\|rm` | Secrets |

| Variable | Meaning |
|---|---|
| `CAMOUFOX_AUTOMATION_DIR` | Data folder (default `~/.cache/camoufox/automation`) |
| `CAMOUFOX_AUTOMATION_STORE` | Store spec (default SQLite in the data folder) |
| `CAMOUFOX_AUTOMATION_KEY` | Secrets key, base64 (default `secret.key` in the data folder) |

## Examples

Ready-to-edit scripts are in [`examples/automation/`](../../examples/automation/):

| File | Shows |
|---|---|
| [`hello_http.rhai`](../../examples/automation/hello_http.rhai) | The smallest automation: one API call, no browser |
| [`daily_screenshot.rhai`](../../examples/automation/daily_screenshot.rhai) | Cron with a time zone, screenshot and HTML, `missed: "run_once"` |
| [`price_watch.rhai`](../../examples/automation/price_watch.rhai) | Reading a price, `state_get/state_set`, a webhook only when it drops, jitter and retries |
| [`telegram_notify.rhai`](../../examples/automation/telegram_notify.rhai) | Scraping headlines and posting them to a Telegram group with `http_request` |
| [`login_with_secret.rhai`](../../examples/automation/login_with_secret.rhai) | Logging in with `secret()`, a persona and human-like pauses |
| [`scrape_to_api.rhai`](../../examples/automation/scrape_to_api.rhai) | Scraping a table, sending JSON to an API, uploading a screenshot with multipart |
| [`cloudflare_check.rhai`](../../examples/automation/cloudflare_check.rhai) | A proxy, a fingerprint OS and `solve_cloudflare` |
| [`multi_page_monitor.rhai`](../../examples/automation/multi_page_monitor.rhai) | Several pages in their own tabs, an iframe, `wait_for_network_idle`, element screenshots of what changed, a webhook with the list |
| [`login_2fa.rhai`](../../examples/automation/login_2fa.rhai) | Login with two-factor authentication: a `totp()` code from a secret, or one-use backup codes tracked in state |
| [`weekly_report.rhai`](../../examples/automation/weekly_report.rhai) | A weekly cron report: dashboard numbers compared with last week, the chart's picture and the CSV export sent to a webhook |

Try one with `camoufox auto run examples/automation/hello_http.rhai`.

## MySQL or MariaDB

SQLite is the default and needs no setup. To keep automations and run history in
MySQL or MariaDB instead, for example to share them between machines, build the
CLI with the `automation-mysql` feature and point the store at the database:

```bash
cargo install camoufox-cli --features automation-mysql
export CAMOUFOX_AUTOMATION_STORE="mysql://user:pass@db.example.com:3306/camoufox"
camoufox auto list            # tables are created on first use
```

`--store mysql://…` works too, for one command. Screenshots and other run files
stay on disk in the data folder of the machine that ran the automation. Secrets
are encrypted before they reach the database, so every machine that runs them
needs the same key: copy `secret.key` or set `CAMOUFOX_AUTOMATION_KEY`. Run only
one `auto serve` per database, since the daemon lock is a local file.

## Using it from Rust

The CLI is a thin layer over `AutomationService`:

```rust,no_run
use camoufox_automation::runner::RunOptions;
use camoufox_automation::scheduler::{serve, SchedulerOptions};
use camoufox_automation::AutomationService;

# async fn demo() -> camoufox_core::error::Result<()> {
let svc = AutomationService::open_default().await?;
let (record, _) = svc.add_file("price_watch.rhai".as_ref()).await?;
let run = svc.run_now(&record.id, RunOptions::default()).await?;
println!("{} {:?}", run.status.as_str(), run.error);

// Or run the scheduler inside your own program.
serve(svc, SchedulerOptions::default(), async {
    tokio::signal::ctrl_c().await.ok();
})
.await?;
# Ok(())
# }
```

[← Back to the main README](../../README.md)
