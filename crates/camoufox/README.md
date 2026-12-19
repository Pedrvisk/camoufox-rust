# camoufox

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox)

Rust launcher for the Camoufox anti-detect browser: launch options, fingerprints, GeoIP and proxies.

`camoufox` turns `LaunchOptions` into a ready-to-run browser: it picks a
realistic Firefox fingerprint, matches locale, timezone and geolocation to
your (proxy) IP, samples WebGL, sets up proxy authentication and hands you
everything a driver needs, or launches the process itself. For automation
use [camoufox-juggler](https://crates.io/crates/camoufox-juggler).

```toml
[dependencies]
camoufox = "0.10"
camoufox-core = "0.10"
```

## Preparing and launching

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

## Persistent profiles

With `persistent_profile`, pages run in the default browser context, so
cookies, local storage and history land in the profile directory and
survive restarts. Firefox caps cookie expiry at ~400 days; session restore
clamps far-future cookies to stay under the cap.

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
