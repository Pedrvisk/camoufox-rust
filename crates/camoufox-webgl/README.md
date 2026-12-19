# camoufox-webgl

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-webgl)

Realistic WebGL fingerprints for camoufox-rust.

Samples a WebGL vendor/renderer pair (and its full `webgl:*` config)
weighted by real-world market share for the target OS, from an SQLite
dataset embedded in the crate.

## Usage

```rust
use camoufox_core::os::OsName;

let sample = camoufox_webgl::sample_webgl(OsName::Win, None, None)?;
println!("{} entries, WebGL2: {}", sample.config.len(), sample.webgl2_enabled);

// Every vendor/renderer pair available per OS.
let pairs = camoufox_webgl::get_possible_pairs()?;
```

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
