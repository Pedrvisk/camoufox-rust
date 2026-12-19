//! The browser seen by scripts, behind two small synchronous traits so the
//! engine can be tested without a browser.
//!
//! Scripts run on a blocking thread; the Juggler implementation bridges
//! each call to the async driver with `Handle::block_on`.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use camoufox::builder::LaunchOptions;
use camoufox_juggler::locator::{ElementState, Locator};
use camoufox_juggler::page::JugglerPage;
use camoufox_juggler::JugglerBrowser;
use tokio::runtime::Handle;

/// Result of a driver call; errors are plain messages.
pub type DriverResult<T> = std::result::Result<T, String>;

/// An element query: a CSS selector, optionally the n-th match
/// (negative counts from the end).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// CSS selector.
    pub selector: String,
    /// Which match (`None` = the first that fits the action).
    pub nth: Option<i64>,
    /// Wait budget for the element (`None` = driver default).
    pub timeout: Option<Duration>,
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.nth {
            Some(n) => write!(f, "{} >> nth={n}", self.selector),
            None => write!(f, "{}", self.selector),
        }
    }
}

/// Starts pages (and the browser, on first use).
pub trait BrowserDriver: Send + Sync {
    /// Opens a new tab.
    fn new_page(&self) -> DriverResult<Arc<dyn PageDriver>>;
    /// Persona the browser runs as, once launched.
    fn persona_id(&self) -> Option<String>;
    /// The most recently opened page still open (error screenshots).
    fn last_page(&self) -> Option<Arc<dyn PageDriver>>;
    /// Closes the browser (idempotent).
    fn close(&self);
}

/// One tab.
#[allow(missing_docs)]
pub trait PageDriver: Send + Sync {
    fn navigate(&self, url: &str, timeout: Option<Duration>) -> DriverResult<()>;
    fn reload(&self) -> DriverResult<()>;
    fn url(&self) -> String;
    fn content(&self) -> DriverResult<String>;
    fn evaluate(&self, expression: &str) -> DriverResult<serde_json::Value>;
    fn screenshot(&self, path: &Path) -> DriverResult<()>;
    fn press(&self, key: &str) -> DriverResult<()>;
    fn type_text(&self, text: &str) -> DriverResult<()>;
    fn set_viewport_size(&self, width: u32, height: u32) -> DriverResult<()>;
    fn cookies(&self) -> DriverResult<serde_json::Value>;
    fn solve_cloudflare(&self, timeout: Duration) -> DriverResult<String>;
    fn close(&self) -> DriverResult<()>;

    fn click(&self, target: &Target) -> DriverResult<()>;
    fn dblclick(&self, target: &Target) -> DriverResult<()>;
    fn hover(&self, target: &Target) -> DriverResult<()>;
    fn fill(&self, target: &Target, text: &str) -> DriverResult<()>;
    fn type_into(&self, target: &Target, text: &str) -> DriverResult<()>;
    fn press_on(&self, target: &Target, key: &str) -> DriverResult<()>;
    fn inner_text(&self, target: &Target) -> DriverResult<String>;
    fn text_content(&self, target: &Target) -> DriverResult<Option<String>>;
    fn input_value(&self, target: &Target) -> DriverResult<String>;
    fn get_attribute(&self, target: &Target, name: &str) -> DriverResult<Option<String>>;
    fn is_visible(&self, target: &Target) -> DriverResult<bool>;
    fn count(&self, target: &Target) -> DriverResult<usize>;
    /// `state`: `visible`, `hidden`, `attached` or `detached`.
    fn wait_for(&self, target: &Target, state: &str) -> DriverResult<()>;
}

/// Launches Camoufox through the Juggler driver on the first `new_page`.
pub struct JugglerBrowserDriver {
    handle: Handle,
    options: LaunchOptions,
    browser: Mutex<Option<JugglerBrowser>>,
    pages: Mutex<Vec<Arc<JugglerPageDriver>>>,
}

impl JugglerBrowserDriver {
    /// A driver that launches with `options` when first needed.
    pub fn new(handle: Handle, options: LaunchOptions) -> Self {
        Self {
            handle,
            options,
            browser: Mutex::new(None),
            pages: Mutex::new(Vec::new()),
        }
    }
}

impl BrowserDriver for JugglerBrowserDriver {
    fn new_page(&self) -> DriverResult<Arc<dyn PageDriver>> {
        let mut guard = self.browser.lock().unwrap();
        if guard.is_none() {
            let browser = self
                .handle
                .block_on(camoufox_juggler::launch_with_juggler(&self.options))
                .map_err(|e| format!("could not launch Camoufox: {e}"))?;
            *guard = Some(browser);
        }
        let browser = guard.as_ref().expect("launched");
        let page = self
            .handle
            .block_on(browser.new_page())
            .map_err(|e| e.to_string())?;
        let page = Arc::new(JugglerPageDriver {
            handle: self.handle.clone(),
            page,
        });
        self.pages.lock().unwrap().push(page.clone());
        Ok(page)
    }

    fn persona_id(&self) -> Option<String> {
        self.options.persona.as_ref().map(|p| p.id.clone())
    }

    fn last_page(&self) -> Option<Arc<dyn PageDriver>> {
        self.pages
            .lock()
            .unwrap()
            .last()
            .cloned()
            .map(|p| p as Arc<dyn PageDriver>)
    }

    fn close(&self) {
        self.pages.lock().unwrap().clear();
        let browser = self.browser.lock().unwrap().take();
        if let Some(mut browser) = browser {
            let _ = self.handle.block_on(async {
                tokio::time::timeout(Duration::from_secs(15), browser.close()).await
            });
        }
    }
}

/// A Juggler page.
pub struct JugglerPageDriver {
    handle: Handle,
    page: Arc<JugglerPage>,
}

impl JugglerPageDriver {
    fn locator(&self, target: &Target) -> Locator {
        let mut locator = self.page.locator(&target.selector);
        if let Some(n) = target.nth {
            locator = locator.nth(n);
        }
        if let Some(t) = target.timeout {
            locator = locator.with_timeout(t);
        }
        locator
    }

    fn run<T, E: std::fmt::Display>(
        &self,
        f: impl std::future::Future<Output = std::result::Result<T, E>>,
    ) -> DriverResult<T> {
        self.handle.block_on(f).map_err(|e| e.to_string())
    }
}

fn state(name: &str) -> DriverResult<ElementState> {
    Ok(match name {
        "visible" => ElementState::Visible,
        "hidden" => ElementState::Hidden,
        "attached" => ElementState::Attached,
        "detached" => ElementState::Detached,
        other => {
            return Err(format!(
                "unknown state '{other}' (visible, hidden, attached, detached)"
            ))
        }
    })
}

impl PageDriver for JugglerPageDriver {
    fn navigate(&self, url: &str, timeout: Option<Duration>) -> DriverResult<()> {
        match timeout {
            Some(t) => self.run(self.page.goto_with_timeout(url, t)).map(|_| ()),
            None => self.run(self.page.goto(url)).map(|_| ()),
        }
    }
    fn reload(&self) -> DriverResult<()> {
        self.run(self.page.reload())
    }
    fn url(&self) -> String {
        self.page.url().unwrap_or_default()
    }
    fn content(&self) -> DriverResult<String> {
        self.run(self.page.content())
    }
    fn evaluate(&self, expression: &str) -> DriverResult<serde_json::Value> {
        self.run(self.page.evaluate(expression))
    }
    fn screenshot(&self, path: &Path) -> DriverResult<()> {
        self.run(self.page.screenshot(path))
    }
    fn press(&self, key: &str) -> DriverResult<()> {
        self.run(self.page.press_key(key))
    }
    fn type_text(&self, text: &str) -> DriverResult<()> {
        self.run(self.page.type_text(text))
    }
    fn set_viewport_size(&self, width: u32, height: u32) -> DriverResult<()> {
        self.run(self.page.set_viewport_size(width, height))
    }
    fn cookies(&self) -> DriverResult<serde_json::Value> {
        self.run(self.page.cookies()).map(serde_json::Value::Array)
    }
    fn solve_cloudflare(&self, timeout: Duration) -> DriverResult<String> {
        let options = camoufox_juggler::CloudflareOptions {
            timeout,
            ..Default::default()
        };
        let outcome = self.run(camoufox_juggler::cloudflare::solve(&self.page, &options))?;
        Ok(match outcome {
            camoufox_juggler::CloudflareOutcome::NoChallenge => "none".into(),
            camoufox_juggler::CloudflareOutcome::Cleared { .. } => "cleared".into(),
            camoufox_juggler::CloudflareOutcome::TimedOut { .. } => "timed_out".into(),
        })
    }
    fn close(&self) -> DriverResult<()> {
        self.run(self.page.close())
    }

    fn click(&self, t: &Target) -> DriverResult<()> {
        self.run(self.locator(t).click())
    }
    fn dblclick(&self, t: &Target) -> DriverResult<()> {
        self.run(self.locator(t).dblclick())
    }
    fn hover(&self, t: &Target) -> DriverResult<()> {
        self.run(self.locator(t).hover())
    }
    fn fill(&self, t: &Target, text: &str) -> DriverResult<()> {
        self.run(self.locator(t).fill(text))
    }
    fn type_into(&self, t: &Target, text: &str) -> DriverResult<()> {
        self.run(self.locator(t).type_text(text))
    }
    fn press_on(&self, t: &Target, key: &str) -> DriverResult<()> {
        self.run(self.locator(t).press(key))
    }
    fn inner_text(&self, t: &Target) -> DriverResult<String> {
        self.run(self.locator(t).inner_text())
    }
    fn text_content(&self, t: &Target) -> DriverResult<Option<String>> {
        self.run(self.locator(t).text_content())
    }
    fn input_value(&self, t: &Target) -> DriverResult<String> {
        self.run(self.locator(t).input_value())
    }
    fn get_attribute(&self, t: &Target, name: &str) -> DriverResult<Option<String>> {
        self.run(self.locator(t).get_attribute(name))
    }
    fn is_visible(&self, t: &Target) -> DriverResult<bool> {
        self.run(self.locator(t).is_visible())
    }
    fn count(&self, t: &Target) -> DriverResult<usize> {
        self.run(self.locator(t).count())
    }
    fn wait_for(&self, t: &Target, name: &str) -> DriverResult<()> {
        let s = state(name)?;
        self.run(self.locator(t).wait_for(s))
    }
}
