//! Reusable page pools.
//!
//! Opening a page costs a browser context plus a target attach. A
//! [`PagePool`] keeps finished pages and hands them out again, so a worker
//! loop over many URLs pays that cost once per page instead of once per
//! URL:
//!
//! ```no_run
//! # async fn demo(browser: camoufox_juggler::JugglerBrowser) -> camoufox_juggler::Result<()> {
//! use camoufox_juggler::pool::{PagePool, PoolOptions};
//!
//! let pool = PagePool::new(&browser, PoolOptions { max_pages: 4, ..Default::default() });
//! for url in ["https://a.example", "https://b.example"] {
//!     let page = pool.acquire().await?;   // reused when one is idle
//!     page.goto(url).await?;
//!     println!("{:?}", page.evaluate("document.title").await?);
//! }                                        // dropped → back to the pool
//! pool.drain().await;                      // close the idle pages
//! # Ok(())
//! # }
//! ```
//!
//! A reused page keeps its browser context, so cookies and storage carry
//! over between uses (the same persona is browsing). Call
//! [`PooledPage::discard`] to close a page instead of returning it, e.g.
//! after a block or a login you don't want to share.

use std::sync::{Arc, Mutex};

use crate::browser::JugglerBrowser;
use crate::error::Result;
use crate::page::JugglerPage;

/// How a [`PagePool`] sizes and recycles its pages.
#[derive(Debug, Clone)]
pub struct PoolOptions {
    /// Pages checked out at once (`0` = unlimited); `acquire` waits for a
    /// slot beyond it.
    pub max_pages: usize,
    /// Idle pages kept for reuse; extra returned pages are closed.
    pub max_idle: usize,
    /// Uses after which a page is closed instead of reused (`0` = never).
    pub max_uses: u32,
    /// URL a reused page is sent to before it is handed out again (`None`
    /// keeps whatever it showed last).
    pub reset_url: Option<String>,
}

impl Default for PoolOptions {
    fn default() -> Self {
        Self {
            max_pages: 0,
            max_idle: 4,
            max_uses: 50,
            reset_url: Some("about:blank".into()),
        }
    }
}

/// Idle entries with their use counts; the reuse policy, kept free of I/O.
#[derive(Debug)]
struct Idle<T> {
    entries: Vec<(T, u32)>,
}

impl<T> Default for Idle<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T> Idle<T> {
    /// The most recently returned usable entry; unusable ones are handed
    /// back in `stale` for closing.
    fn take(&mut self, usable: impl Fn(&T) -> bool, stale: &mut Vec<T>) -> Option<(T, u32)> {
        while let Some((item, uses)) = self.entries.pop() {
            if usable(&item) {
                return Some((item, uses));
            }
            stale.push(item);
        }
        None
    }

    /// Keeps `item` for reuse, or returns it when it should be closed.
    fn put(&mut self, item: T, uses: u32, options: &PoolOptions) -> Option<T> {
        let worn_out = options.max_uses > 0 && uses >= options.max_uses;
        if worn_out || self.entries.len() >= options.max_idle {
            return Some(item);
        }
        self.entries.push((item, uses));
        None
    }
}

struct Shared {
    options: PoolOptions,
    idle: Mutex<Idle<Arc<JugglerPage>>>,
    slots: Option<Arc<tokio::sync::Semaphore>>,
}

/// A pool of reusable pages of one browser.
pub struct PagePool<'b> {
    browser: &'b JugglerBrowser,
    shared: Arc<Shared>,
}

impl<'b> PagePool<'b> {
    /// A pool creating its pages in `browser`.
    pub fn new(browser: &'b JugglerBrowser, options: PoolOptions) -> Self {
        let slots = (options.max_pages > 0)
            .then(|| Arc::new(tokio::sync::Semaphore::new(options.max_pages)));
        Self {
            browser,
            shared: Arc::new(Shared {
                options,
                idle: Mutex::new(Idle::default()),
                slots,
            }),
        }
    }

    /// A page: an idle one when available (reset to
    /// [`PoolOptions::reset_url`]), otherwise a new one.
    pub async fn acquire(&self) -> Result<PooledPage> {
        let permit = match &self.shared.slots {
            Some(slots) => Some(
                slots
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| crate::JugglerError::Disconnected)?,
            ),
            None => None,
        };
        loop {
            let mut stale = Vec::new();
            let reused = self
                .shared
                .idle
                .lock()
                .unwrap()
                .take(|page| page_usable(page), &mut stale);
            close_all(stale);
            let Some((page, uses)) = reused else { break };
            if let Some(url) = &self.shared.options.reset_url {
                if let Err(error) = page.goto(url).await {
                    tracing::debug!(%error, "pooled page failed to reset; replacing it");
                    let _ = page.close().await;
                    continue;
                }
            }
            return Ok(self.wrap(page, uses, permit));
        }
        let page = self.browser.new_page().await?;
        Ok(self.wrap(page, 0, permit))
    }

    /// Idle pages waiting for reuse.
    pub fn idle_count(&self) -> usize {
        self.shared.idle.lock().unwrap().entries.len()
    }

    /// Closes every idle page (checked-out pages are closed when returned
    /// after the pool is gone).
    pub async fn drain(&self) {
        let idle: Vec<_> = std::mem::take(&mut self.shared.idle.lock().unwrap().entries);
        for (page, _) in idle {
            let _ = page.close().await;
        }
    }

    fn wrap(
        &self,
        page: Arc<JugglerPage>,
        uses: u32,
        permit: Option<tokio::sync::OwnedSemaphorePermit>,
    ) -> PooledPage {
        PooledPage {
            page: Some(page),
            uses: uses + 1,
            shared: self.shared.clone(),
            discard: false,
            _permit: permit,
        }
    }
}

/// A page checked out of a [`PagePool`]; dereferences to the page and
/// goes back to the pool when dropped.
pub struct PooledPage {
    page: Option<Arc<JugglerPage>>,
    uses: u32,
    shared: Arc<Shared>,
    discard: bool,
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl PooledPage {
    /// The page handle (clone it to keep using the page after the pooled
    /// handle is gone; it is then still reused by the pool).
    pub fn page(&self) -> &Arc<JugglerPage> {
        self.page.as_ref().expect("page present until drop")
    }

    /// How many times this page has been checked out, this one included.
    pub fn uses(&self) -> u32 {
        self.uses
    }

    /// Closes the page instead of returning it to the pool.
    pub async fn discard(mut self) {
        self.discard = true;
        if let Some(page) = self.page.take() {
            let _ = page.close().await;
        }
    }
}

impl std::ops::Deref for PooledPage {
    type Target = Arc<JugglerPage>;

    fn deref(&self) -> &Self::Target {
        self.page()
    }
}

impl Drop for PooledPage {
    fn drop(&mut self) {
        let Some(page) = self.page.take() else { return };
        if self.discard || !page_usable(&page) {
            close_all(vec![page]);
            return;
        }
        let rejected = self
            .shared
            .idle
            .lock()
            .unwrap()
            .put(page, self.uses, &self.shared.options);
        if let Some(page) = rejected {
            close_all(vec![page]);
        }
    }
}

fn page_usable(page: &JugglerPage) -> bool {
    !page.is_crashed() && !page.is_detached()
}

/// Closes pages in the background (drop can't await).
fn close_all(pages: Vec<Arc<JugglerPage>>) {
    if pages.is_empty() {
        return;
    }
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    runtime.spawn(async move {
        for page in pages {
            let _ = page.close().await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(max_idle: usize, max_uses: u32) -> PoolOptions {
        PoolOptions {
            max_idle,
            max_uses,
            ..Default::default()
        }
    }

    #[test]
    fn idle_reuses_newest_and_skips_unusable() {
        let mut idle = Idle::default();
        let opts = options(4, 0);
        assert!(idle.put("a", 1, &opts).is_none());
        assert!(idle.put("dead", 1, &opts).is_none());
        assert!(idle.put("b", 3, &opts).is_none());

        let mut stale = Vec::new();
        assert_eq!(idle.take(|p| *p != "dead", &mut stale), Some(("b", 3)));
        assert_eq!(idle.take(|p| *p != "dead", &mut stale), Some(("a", 1)));
        assert_eq!(stale, ["dead"]);
        assert_eq!(idle.take(|_| true, &mut stale), None);
    }

    #[test]
    fn idle_caps_size_and_uses() {
        let mut idle = Idle::default();
        let opts = options(1, 3);
        assert!(idle.put("a", 1, &opts).is_none());
        // Pool full: the next page is handed back for closing.
        assert_eq!(idle.put("b", 1, &opts), Some("b"));
        // Worn out pages are never kept.
        let mut idle = Idle::default();
        assert_eq!(idle.put("c", 3, &opts), Some("c"));
        assert!(idle.put("d", 2, &opts).is_none());
    }
}
