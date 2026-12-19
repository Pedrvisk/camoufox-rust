# camoufox-core

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-core)

Core domain types for camoufox-rust.

Pure, I/O-free building blocks shared by every camoufox crate: error
types, OS and screen mappings, fingerprint generation (backed by
[`veilus-fingerprint`](https://crates.io/crates/veilus-fingerprint),
browserforge-compatible and constrained to coherent desktop Firefox
profiles), config validation and chunking, statistical locale selection
from embedded CLDR data, and the persona data model.

```rust
use camoufox_core::fingerprint::FingerprintRequest;
use camoufox_core::persona::PersonaRecord;

// Deterministic identity: the same seed always yields the same fingerprint.
let persona = PersonaRecord::generate("work", &FingerprintRequest {
    seed: Some(42),
    ..Default::default()
})?;
println!("{}", persona.fingerprint.fingerprint.navigator.user_agent);
```

## Persona rotation policies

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

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
