//! Record a browsing session to a video file.
//!
//! `.avi` (Motion-JPEG) needs nothing else; `.mp4`, `.webm` or `.gif` go
//! through `ffmpeg`, which must be on PATH.
//!
//! ```bash
//! cargo run --example record_video -- https://example.com session.avi
//! cargo run --example record_video -- https://example.com session.mp4
//! ```

use std::time::Duration;

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::VideoOptions;

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let url = args.next().unwrap_or_else(|| "https://example.com".into());
    let out = args.next().unwrap_or_else(|| "session.avi".into());

    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()?;
    let mut browser = camoufox_juggler::launch_with_juggler(&options).await?;
    let page = browser.new_page().await?;
    page.set_viewport_size(1280, 720).await?;

    let recording = page
        .record_video(&out, VideoOptions::default().with_fps(15))
        .await?;

    page.goto(&url).await?;
    // Scroll down and back up so the video shows some motion.
    for _ in 0..6 {
        page.evaluate("window.scrollBy({top: 300, behavior: 'smooth'})")
            .await?;
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    page.evaluate("window.scrollTo({top: 0, behavior: 'smooth'})")
        .await?;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let video = recording.stop().await?;
    println!(
        "saved {} ({}x{}, {} frames from {} captured, {:.1}s)",
        video.path.display(),
        video.width,
        video.height,
        video.frames,
        video.captured,
        video.duration.as_secs_f64()
    );
    browser.close().await?;
    Ok(())
}
