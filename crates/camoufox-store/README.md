# camoufox-store

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-store)

Pluggable persistence for camoufox-rust personas and sessions.

Keep identities (fingerprint + metadata) and browser sessions (cookies and
local storage) across runs, in memory, JSON files, SQLite, MySQL or
S3-compatible storage.

```toml
[dependencies]
camoufox-store = "0.10"                                        # SQLite only
# camoufox-store = { version = "0.10", features = ["mysql", "s3"] }
```

## Personas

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

## Backends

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

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
