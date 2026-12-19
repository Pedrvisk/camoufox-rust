//! Advanced: rotate through a list of proxies, one browser per proxy, each
//! with a fingerprint whose timezone/locale/geolocation match the proxy's
//! exit IP. Dead proxies are skipped after a quick health probe.
//!
//! ```bash
//! cargo run --example proxy_rotation -- proxies.txt https://example.com
//! # proxies.txt: one proxy per line, e.g. http://user:pass@host:3128 or socks5://host:1080
//! ```

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox::ProxyConfig;

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let list = args
        .next()
        .ok_or("usage: proxy_rotation <proxies.txt> [url]")?;
    let url = args.next().unwrap_or_else(|| "https://example.com".into());
    let proxies: Vec<String> = std::fs::read_to_string(&list)?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(String::from)
        .collect();
    if proxies.is_empty() {
        return Err(format!("no proxies in {list}").into());
    }

    let mut ok = 0;
    for (index, raw) in proxies.iter().enumerate() {
        let label = format!("proxy #{}", index + 1); // never print credentials
        match visit_through(raw, &url).await {
            Ok((ip, timezone, title)) => {
                ok += 1;
                println!("{label}: exit {ip}, timezone {timezone} → {title}");
            }
            Err(error) => eprintln!("{label}: skipped ({error})"),
        }
    }
    println!("{ok}/{} proxies worked", proxies.len());
    Ok(())
}

async fn visit_through(raw: &str, url: &str) -> Result<(String, String, String), Error> {
    let proxy = ProxyConfig::parse(raw)?;
    // Health probe: the exit IP must resolve quickly, or the proxy is dead.
    let ip = tokio::time::timeout(
        Duration::from_secs(15),
        camoufox_geoip::public_ip(Some(raw)),
    )
    .await
    .map_err(|_| "no answer within 15s")??;

    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .proxy(proxy)
        .geoip_ip(ip.clone()) // align the fingerprint with this exit IP
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let result = async {
        let page = browser.new_page().await?;
        page.goto(url).await?;
        let timezone = page
            .evaluate("Intl.DateTimeFormat().resolvedOptions().timeZone")
            .await?;
        let title = page.evaluate("document.title").await?;
        Ok::<_, Error>((
            ip,
            timezone.as_str().unwrap_or_default().to_string(),
            title.as_str().unwrap_or_default().to_string(),
        ))
    }
    .await;
    let _ = browser.close().await;
    result
}
