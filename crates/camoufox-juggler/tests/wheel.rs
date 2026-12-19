//! End-to-end check of mouse-wheel scrolling.
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`.

use camoufox::builder::{HeadlessMode, LaunchOptions};

mod common;
use common::browser_installed;

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn wheel_and_wait_scrolls_the_page() {
    assert!(
        browser_installed(),
        "Camoufox not installed: run `camoufox fetch` first"
    );
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()
        .unwrap();
    let mut browser = camoufox_juggler::launch_with_juggler(&options)
        .await
        .expect("launch");
    let page = browser.new_page().await.expect("new page");
    page.goto("data:text/html,<p>top</p><div style='height:5000px'></div>")
        .await
        .expect("goto");

    // Firefox applies the OS wheel speed and acceleration, so the distance
    // differs per platform (about 500 to 1300 px for 800 here): check the
    // direction and that the position was read after the scroll.
    page.wheel_and_wait(200.0, 200.0, 0.0, 800.0).await.unwrap();
    let down = page.evaluate("window.scrollY").await.unwrap();
    let down = down.as_f64().expect("scrollY is a number");
    assert!(
        down > 100.0,
        "scrolled down to {down}, expected a real scroll"
    );

    page.wheel_and_wait(200.0, 200.0, 0.0, -400.0)
        .await
        .unwrap();
    let up = page.evaluate("window.scrollY").await.unwrap();
    let up = up.as_f64().expect("scrollY is a number");
    assert!(up < down, "scrolled back up to {up} from {down}");

    browser.close().await.unwrap();
}
