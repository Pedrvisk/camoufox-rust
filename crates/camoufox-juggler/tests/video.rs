//! End-to-end check of recording screencast frames to a video file.
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`
//! (the nightly CI workflow does this).

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::VideoOptions;

mod common;
use common::browser_installed;

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn records_an_animated_page_to_avi() {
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
    page.goto(
        "data:text/html,<body style='margin:0'><div id=b style='width:80px;height:80px;background:red'></div>\
         <script>let x=0;setInterval(()=>{x=(x+7)%300;b.style.marginLeft=x+'px'},30)</script>",
    )
    .await
    .expect("goto");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.avi");
    let recording = page
        .record_video(&path, VideoOptions::default().with_size(640, 360))
        .await
        .expect("record_video");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let video = recording.stop().await.expect("stop");

    assert!(video.captured >= 2, "too few frames: {video:?}");
    // About 2 s at 10 fps; frames faster than that are merged.
    println!("{video:?}");
    assert!(video.frames >= 10, "video too short: {video:?}");
    assert!(
        video.frames <= 60,
        "timestamps off, video too long: {video:?}"
    );
    assert!(video.width > 0 && video.height > 0, "{video:?}");
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"AVI ");
    browser.close().await.expect("close");
}
