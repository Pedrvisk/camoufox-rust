# camoufox-geoip

[← camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · [all crates](https://github.com/Pedrvisk/camoufox-rust#workspace-layout) · [examples](https://github.com/Pedrvisk/camoufox-rust/tree/main/examples) · [docs.rs](https://docs.rs/camoufox-geoip)

GeoIP for camoufox-rust.

Resolves the public IP a browser will appear from (through its proxy, if
any) and turns it into a matching locale, timezone and coordinates using
the MaxMind GeoLite2-City database, so the fingerprint agrees with the
exit IP.

## Usage

```rust
// The exit IP, through an optional proxy.
let ip = camoufox_geoip::public_ip(Some("http://user:pass@proxy:3128")).await?;
// Downloads the GeoLite2 database on first use.
let geo = camoufox_geoip::get_geolocation(&ip).await?;
println!("{ip}: {} {} ({}, {})", geo.locale.as_string(), geo.timezone, geo.latitude, geo.longitude);
```

Set `CAMOUFOX_DEBUG` to log why public-IP lookups failed.

---

Part of [camoufox-rust](https://github.com/Pedrvisk/camoufox-rust#readme) · MPL-2.0
