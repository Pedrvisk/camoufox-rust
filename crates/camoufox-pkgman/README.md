# camoufox-pkgman

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-pkgman)

Package manager for the Camoufox browser.

Finds Camoufox releases on GitHub, picks a version compatible with this
library, downloads and unpacks it (atomically, with progress), and
provisions the default addons. Used by `camoufox fetch`.

## Usage

```rust
// Download (or update) the browser and return its install directory.
let dir = camoufox_pkgman::install().await?;
println!("installed in {}", dir.display());

// Where the browser lives, without downloading anything.
println!("{}", camoufox_pkgman::install_dir().display());
```

## Environment

- `CAMOUFOX_INSTALL_DIR`: install somewhere other than the per-user cache
  directory (`~/.cache/camoufox`, `~/Library/Caches/camoufox`,
  `%LOCALAPPDATA%\camoufox\camoufox\Cache`).
- `PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD`: never download (pre-provisioned CI).

Release discovery uses the public GitHub API (60 requests/hour per IP
without a token; `GITHUB_TOKEN` raises the limit).

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
