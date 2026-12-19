//! End-to-end check of the page pool.
//!
//! Ignored by default: run `camoufox fetch`, then `cargo test -- --ignored`.

use camoufox::builder::{HeadlessMode, LaunchOptions};
use camoufox_juggler::pool::{PagePool, PoolOptions};

#[tokio::test]
#[ignore = "needs the Camoufox browser; run `camoufox fetch`, then `cargo test -- --ignored`"]
async fn pool_reuses_pages_and_resets_them() {
    let options = LaunchOptions::builder()
        .headless(HeadlessMode::On)
        .build()
        .unwrap();
    let mut browser = camoufox_juggler::launch_with_juggler(&options)
        .await
        .expect("launch");
    {
        let pool = PagePool::new(
            &browser,
            PoolOptions {
                max_pages: 1,
                ..Default::default()
            },
        );
        let first = pool.acquire().await.unwrap();
        let target = first.target_id.clone();
        first
            .goto("data:text/html,<title>one</title>")
            .await
            .unwrap();
        drop(first);
        assert_eq!(pool.idle_count(), 1);

        let second = pool.acquire().await.unwrap();
        assert_eq!(second.target_id, target, "the idle page is reused");
        assert_eq!(second.uses(), 2);
        assert_eq!(second.url().as_deref(), Some("about:blank"));
        second.discard().await;
        assert_eq!(pool.idle_count(), 0);
        pool.drain().await;
    }
    browser.close().await.unwrap();
}
