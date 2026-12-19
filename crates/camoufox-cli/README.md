# camoufox-cli

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-cli)

The `camoufox` command-line tool.

Download the browser, launch it with realistic fingerprints, drive it,
manage personas and their stores, and check fingerprints from your shell.

```bash
cargo install camoufox-cli
camoufox fetch
camoufox launch https://example.com --headless --screenshot out.png
```

Prebuilt binaries for Linux, macOS and Windows are attached to every
[GitHub Release](https://github.com/Pedrvisk/camoufox-rust/releases).

## Commands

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

## Logging

`RUST_LOG` sets the log filter, e.g. `RUST_LOG=camoufox_juggler=debug`, or
`trace` to see every protocol command.

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
