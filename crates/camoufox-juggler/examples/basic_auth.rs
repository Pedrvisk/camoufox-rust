//! Open a page behind HTTP basic auth.
//!
//! ```bash
//! cargo run -p camoufox-juggler --example basic_auth -- https://httpbin.org/basic-auth/user/pass user pass
//! ```

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::HttpCredentials;

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let url = args
        .next()
        .unwrap_or_else(|| "https://httpbin.org/basic-auth/user/pass".into());
    let username = args.next().unwrap_or_else(|| "user".into());
    let password = args.next().unwrap_or_else(|| "pass".into());

    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;

    // Answer the 401 challenge; `.for_origin(..)` limits it to one site.
    page.set_http_credentials(Some(&HttpCredentials::new(username, password)))
        .await?;
    page.goto(&url).await?;
    println!("{}", page.evaluate("document.body.innerText").await?);

    browser.close().await?;
    Ok(())
}
