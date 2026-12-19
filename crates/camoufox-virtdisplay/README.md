# camoufox-virtdisplay

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-virtdisplay)

Xvfb virtual displays for camoufox-rust (Linux).

Runs Camoufox headful on a headless Linux server: starts Xvfb with
`-displayfd`, hands the display to the browser and cleans it up. Used by
`HeadlessMode::Virtual`, which passes bot checks more often than plain
headless. On other platforms the API exists but does nothing.

## Usage

```rust
let mut display = camoufox_virtdisplay::VirtualDisplay::new(false);
let name = display.get().await?; // e.g. ":99"
println!("DISPLAY={name}");
display.kill();
```

Needs the `Xvfb` binary (`apt-get install xvfb`).

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
