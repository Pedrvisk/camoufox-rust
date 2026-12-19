# Automation examples

Scheduled automations written in Rhai, run by `camoufox auto` (CLI feature
`automation`). How they work, the full script API and every command are in the
[camoufox-automation README](../../crates/camoufox-automation/README.md).

| File | Shows |
|---|---|
| [`hello_http.rhai`](hello_http.rhai) | The smallest automation: one API call, no browser |
| [`daily_screenshot.rhai`](daily_screenshot.rhai) | Cron with a time zone, screenshot and HTML |
| [`price_watch.rhai`](price_watch.rhai) | State between runs, a webhook only when the price drops |
| [`telegram_notify.rhai`](telegram_notify.rhai) | Scraped headlines posted to a Telegram group |
| [`login_with_secret.rhai`](login_with_secret.rhai) | Login with an encrypted secret and a persona |
| [`scrape_to_api.rhai`](scrape_to_api.rhai) | A table sent to an API as JSON, plus a multipart upload |
| [`cloudflare_check.rhai`](cloudflare_check.rhai) | Proxy, fingerprint OS and `solve_cloudflare` |
| [`multi_page_monitor.rhai`](multi_page_monitor.rhai) | Several tabs and an iframe watched at once, element screenshots of what changed |
| [`login_2fa.rhai`](login_2fa.rhai) | Two-factor login with `totp()` or one-use backup codes |
| [`weekly_report.rhai`](weekly_report.rhai) | Weekly report to a webhook: numbers, chart picture and CSV download |

```bash
camoufox auto run examples/automation/hello_http.rhai   # run once now
camoufox auto serve --watch examples/automation         # run all on schedule
```

[← Back to the main README](../../README.md)
