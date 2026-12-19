//! End-to-end checks of network emulation: online/offline overrides, HTTP
//! basic auth credentials.
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`
//! (the nightly CI workflow does this).

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_core::os::SupportedOs;

fn browser_installed() -> bool {
    use std::path::PathBuf;
    let install = std::env::var_os("CAMOUFOX_INSTALL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default();
            home.join(".cache").join("camoufox")
        });
    install.join("camoufox-bin").exists() || install.join("camoufox").exists()
}

async fn launch() -> camoufox_juggler::JugglerBrowser {
    assert!(
        browser_installed(),
        "Camoufox not installed: run `camoufox fetch` first"
    );
    let options = LaunchOptions::builder()
        .os(SupportedOs::Linux)
        .headless(HeadlessMode::On)
        .build()
        .unwrap();
    camoufox_juggler::launch_with_juggler(&options)
        .await
        .expect("launch")
}

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn offline_override_flips_navigator_online() {
    let mut browser = launch().await;
    let page = browser.new_page().await.expect("new page");
    page.goto("data:text/html,<p>hi</p>").await.expect("goto");

    let online = || async { page.evaluate("navigator.onLine").await.unwrap() };
    assert_eq!(online().await, serde_json::json!(true));

    page.set_offline(true).await.unwrap();
    assert_eq!(online().await, serde_json::json!(false));

    page.set_offline(false).await.unwrap();
    assert_eq!(online().await, serde_json::json!(true));

    browser.close().await.unwrap();
}

/// Serves one page behind HTTP basic auth (`user` / `pass`) on localhost.
async fn basic_auth_server() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buffer[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
                // base64("user:pass")
                let response = if request.contains("authorization: basic dxnlcjpwyxnz") {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 13\r\n\
                     Connection: close\r\n\r\n<p>secret</p>"
                } else {
                    "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"\r\n\
                     Content-Type: text/html\r\nContent-Length: 11\r\nConnection: close\r\n\r\n\
                     <p>nope</p>"
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{address}/")
}

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn http_credentials_answer_basic_auth() {
    let url = basic_auth_server().await;
    let mut browser = launch().await;
    let page = browser.new_page().await.expect("new page");

    let body = || async {
        page.evaluate("document.body.innerText")
            .await
            .unwrap()
            .as_str()
            .unwrap_or_default()
            .to_string()
    };

    page.set_http_credentials(Some(&[camoufox_juggler::HttpCredentials::new(
        "user", "pass",
    )]))
    .await
    .unwrap();
    page.goto(&url).await.expect("goto");
    assert_eq!(body().await, "secret");

    // Credentials are per context: a fresh page (own context) gets the 401.
    let other = browser.new_page().await.expect("new page");
    other.goto(&url).await.expect("goto");
    assert_eq!(
        other.evaluate("document.body.innerText").await.unwrap(),
        serde_json::json!("nope")
    );

    browser.close().await.unwrap();
}
