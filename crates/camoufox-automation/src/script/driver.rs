//! The browser seen by scripts, behind two small synchronous traits so the
//! engine can be tested without a browser.
//!
//! Scripts run on a blocking thread; the Juggler implementation bridges
//! each call to the async driver with `Handle::block_on`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use camoufox::builder::LaunchOptions;
use camoufox_juggler::locator::{ElementState, Locator};
use camoufox_juggler::page::JugglerPage;
use camoufox_juggler::{DownloadBehavior, DownloadEvent, JugglerBrowser};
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
    /// Frame to search, by frame id (`None` = the main frame).
    pub frame: Option<String>,
}

impl Target {
    /// The first match of `selector` in the main frame.
    pub fn new(selector: impl Into<String>) -> Self {
        Self {
            selector: selector.into(),
            nth: None,
            timeout: None,
            frame: None,
        }
    }
}

/// One frame of a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameRef {
    /// Frame id.
    pub id: String,
    /// Parent frame id (`None` for the main frame).
    pub parent_id: Option<String>,
    /// Current URL, when known.
    pub url: Option<String>,
}

/// A finished download, saved on disk by the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedFile {
    /// Where the browser saved it.
    pub path: PathBuf,
    /// File name suggested by the server.
    pub suggested_name: String,
    /// Download URL.
    pub url: String,
}

fn unsupported<T>(what: &str) -> DriverResult<T> {
    Err(format!("{what} is not supported by this browser driver"))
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
    /// Open tabs, in the order they were opened (popups included).
    fn pages(&self) -> Vec<Arc<dyn PageDriver>> {
        self.last_page().into_iter().collect()
    }
    /// Waits for the next tab the content opens itself (`window.open`,
    /// `target=_blank`).
    fn wait_for_popup(&self, _timeout: Duration) -> DriverResult<Arc<dyn PageDriver>> {
        unsupported("waiting for popups")
    }
    /// Waits for the next finished download.
    fn wait_for_download(&self, _timeout: Duration) -> DriverResult<DownloadedFile> {
        unsupported("downloads")
    }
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

    /// Waits until no request started or finished for `idle`.
    fn wait_for_network_idle(&self, _idle: Duration, _timeout: Duration) -> DriverResult<()> {
        unsupported("waiting for network idle")
    }
    /// Brings the tab to the front.
    fn bring_to_front(&self) -> DriverResult<()> {
        unsupported("bring_to_front")
    }
    /// Whether the tab was closed.
    fn is_closed(&self) -> bool {
        false
    }
    /// Every frame, the main frame first.
    fn frames(&self) -> Vec<FrameRef> {
        Vec::new()
    }
    /// The frame shown by the `<iframe>` matching `selector` inside
    /// `parent` (`None` = main frame).
    fn frame_for_element(
        &self,
        _parent: Option<&str>,
        _selector: &str,
    ) -> DriverResult<Option<String>> {
        unsupported("frames")
    }
    /// Waits for a frame whose URL contains `needle`; returns its id.
    fn wait_for_frame(&self, _needle: &str, _timeout: Duration) -> DriverResult<String> {
        unsupported("frames")
    }
    /// Evaluates JavaScript inside a frame.
    fn frame_evaluate(&self, _frame: &str, _expression: &str) -> DriverResult<serde_json::Value> {
        unsupported("frames")
    }
    /// HTML of a frame.
    fn frame_content(&self, _frame: &str) -> DriverResult<String> {
        unsupported("frames")
    }
    /// Assigns files to an `<input type=file>`.
    fn set_input_files(&self, _target: &Target, _files: &[PathBuf]) -> DriverResult<()> {
        unsupported("file uploads")
    }
    /// Screenshots one element.
    fn screenshot_element(&self, _target: &Target, _path: &Path) -> DriverResult<()> {
        unsupported("element screenshots")
    }
}

/// Launches Camoufox through the Juggler driver on the first `new_page`.
pub struct JugglerBrowserDriver {
    handle: Handle,
    options: LaunchOptions,
    browser: Mutex<Option<JugglerBrowser>>,
    pages: Arc<Mutex<Vec<Arc<JugglerPageDriver>>>>,
    /// Popups not handed out by `wait_for_popup` yet.
    popups: Arc<Mutex<VecDeque<Arc<JugglerPageDriver>>>>,
    /// Finished downloads not handed out by `wait_for_download` yet.
    downloads: Arc<Mutex<VecDeque<DriverResult<DownloadedFile>>>>,
    /// Where the browser saves downloads (removed on close).
    downloads_dir: Mutex<Option<PathBuf>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl JugglerBrowserDriver {
    /// A driver that launches with `options` when first needed.
    pub fn new(handle: Handle, options: LaunchOptions) -> Self {
        Self {
            handle,
            options,
            browser: Mutex::new(None),
            pages: Default::default(),
            popups: Default::default(),
            downloads: Default::default(),
            downloads_dir: Mutex::new(None),
            tasks: Mutex::new(Vec::new()),
        }
    }

    /// Launches the browser and starts collecting popups and downloads.
    fn launch(&self) -> DriverResult<JugglerBrowser> {
        let browser = self
            .handle
            .block_on(camoufox_juggler::launch_with_juggler(&self.options))
            .map_err(|e| format!("could not launch Camoufox: {e}"))?;

        let mut popup_events = browser.popup_events();
        let (pages, popups, handle) =
            (self.pages.clone(), self.popups.clone(), self.handle.clone());
        let popup_task = self.handle.spawn(async move {
            while let Some(page) = popup_events.next().await {
                let page = Arc::new(JugglerPageDriver {
                    handle: handle.clone(),
                    page,
                });
                pages.lock().unwrap().push(page.clone());
                popups.lock().unwrap().push_back(page);
            }
        });

        let dir = std::env::temp_dir().join(format!(
            "camoufox-automation-downloads-{}-{:x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).map_err(|e| format!("downloads folder: {e}"))?;
        self.handle
            .block_on(
                browser.set_download_options(Some(&DownloadBehavior::SaveToDisk(
                    dir.display().to_string(),
                ))),
            )
            .map_err(|e| format!("could not enable downloads: {e}"))?;
        let mut download_events = browser.download_events();
        let (downloads, task_dir) = (self.downloads.clone(), dir.clone());
        let download_task = self.handle.spawn(async move {
            let mut started: HashMap<String, (String, String)> = HashMap::new();
            let mut claimed: Vec<PathBuf> = Vec::new();
            while let Some(event) = download_events.next().await {
                match event {
                    DownloadEvent::Created(c) => {
                        started.insert(c.uuid, (c.suggested_file_name, c.url));
                    }
                    DownloadEvent::Finished(f) => {
                        let (name, url) = started.remove(&f.uuid).unwrap_or_default();
                        let result = if f.canceled {
                            Err(format!("download of '{name}' was canceled"))
                        } else if let Some(e) = f.error {
                            Err(format!("download of '{name}' failed: {e}"))
                        } else {
                            find_download(&task_dir, &f.uuid, &name, &claimed)
                                .map(|path| {
                                    claimed.push(path.clone());
                                    DownloadedFile {
                                        path,
                                        suggested_name: name.clone(),
                                        url,
                                    }
                                })
                                .ok_or_else(|| {
                                    format!("download of '{name}' finished but no file was found")
                                })
                        };
                        downloads.lock().unwrap().push_back(result);
                    }
                }
            }
        });
        *self.downloads_dir.lock().unwrap() = Some(dir);
        self.tasks
            .lock()
            .unwrap()
            .extend([popup_task, download_task]);
        Ok(browser)
    }
}

/// The file the browser saved for a download: named by uuid or by the
/// suggested name depending on the Firefox version, otherwise the newest
/// file not handed out yet.
fn find_download(dir: &Path, uuid: &str, name: &str, claimed: &[PathBuf]) -> Option<PathBuf> {
    let names = [uuid, name]
        .into_iter()
        .filter(|n| !n.is_empty() && !n.contains(['/', '\\']));
    for candidate in names.map(|n| dir.join(n)) {
        if candidate.is_file() && !claimed.contains(&candidate) {
            return Some(candidate);
        }
    }
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && !claimed.contains(p))
        .filter(|p| p.extension().and_then(|e| e.to_str()) != Some("part"))
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// Polls `take` every 100 ms until it yields or `timeout` passes.
fn wait_queue<T>(
    timeout: Duration,
    what: &str,
    mut take: impl FnMut() -> Option<T>,
) -> DriverResult<T> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(v) = take() {
            return Ok(v);
        }
        if Instant::now() >= deadline {
            return Err(format!("no {what} within {} ms", timeout.as_millis()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

impl BrowserDriver for JugglerBrowserDriver {
    fn new_page(&self) -> DriverResult<Arc<dyn PageDriver>> {
        let mut guard = self.browser.lock().unwrap();
        if guard.is_none() {
            *guard = Some(self.launch()?);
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
        self.popups.lock().unwrap().clear();
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        let browser = self.browser.lock().unwrap().take();
        if let Some(mut browser) = browser {
            let _ = self.handle.block_on(async {
                tokio::time::timeout(Duration::from_secs(15), browser.close()).await
            });
        }
        if let Some(dir) = self.downloads_dir.lock().unwrap().take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn pages(&self) -> Vec<Arc<dyn PageDriver>> {
        self.pages
            .lock()
            .unwrap()
            .iter()
            .filter(|p| !p.page.is_detached())
            .cloned()
            .map(|p| p as Arc<dyn PageDriver>)
            .collect()
    }

    fn wait_for_popup(&self, timeout: Duration) -> DriverResult<Arc<dyn PageDriver>> {
        if self.browser.lock().unwrap().is_none() {
            return Err("no browser yet: open a page with browser.new_page() first".into());
        }
        wait_queue(timeout, "popup", || self.popups.lock().unwrap().pop_front())
            .map(|p| p as Arc<dyn PageDriver>)
    }

    fn wait_for_download(&self, timeout: Duration) -> DriverResult<DownloadedFile> {
        if self.browser.lock().unwrap().is_none() {
            return Err("no browser yet: open a page with browser.new_page() first".into());
        }
        wait_queue(timeout, "download", || {
            self.downloads.lock().unwrap().pop_front()
        })?
    }
}

/// A Juggler page.
pub struct JugglerPageDriver {
    handle: Handle,
    page: Arc<JugglerPage>,
}

impl JugglerPageDriver {
    fn locator(&self, target: &Target) -> Locator {
        let mut locator = match target.frame.as_deref().and_then(|id| self.page.frame(id)) {
            Some(frame) => frame.locator(&target.selector),
            None => self.page.locator(&target.selector),
        };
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

    fn wait_for_network_idle(&self, idle: Duration, timeout: Duration) -> DriverResult<()> {
        self.run(self.page.wait_for_network_idle(idle, timeout))
    }
    fn bring_to_front(&self) -> DriverResult<()> {
        self.run(self.page.bring_to_front())
    }
    fn is_closed(&self) -> bool {
        self.page.is_detached()
    }
    fn frames(&self) -> Vec<FrameRef> {
        self.page
            .frames()
            .into_iter()
            .map(|f| FrameRef {
                id: f.id,
                parent_id: f.parent_id,
                url: f.url,
            })
            .collect()
    }
    fn frame_for_element(
        &self,
        parent: Option<&str>,
        selector: &str,
    ) -> DriverResult<Option<String>> {
        let frame = match parent {
            Some(id) => {
                let parent = self.frame(id)?;
                self.run(parent.frame_for_element(selector))?
            }
            None => self.run(self.page.frame_for_element(selector))?,
        };
        Ok(frame.map(|f| f.id().to_string()))
    }
    fn wait_for_frame(&self, needle: &str, timeout: Duration) -> DriverResult<String> {
        self.run(self.page.wait_for_frame(needle, timeout))
            .map(|f| f.id().to_string())
    }
    fn frame_evaluate(&self, frame: &str, expression: &str) -> DriverResult<serde_json::Value> {
        let frame = self.frame(frame)?;
        self.run(frame.evaluate(expression))
    }
    fn frame_content(&self, frame: &str) -> DriverResult<String> {
        let frame = self.frame(frame)?;
        self.run(frame.content())
    }
    fn set_input_files(&self, t: &Target, files: &[PathBuf]) -> DriverResult<()> {
        self.run(self.locator(t).set_input_files(files))
    }
    fn screenshot_element(&self, t: &Target, path: &Path) -> DriverResult<()> {
        self.run(self.locator(t).screenshot(path))
    }
}

impl JugglerPageDriver {
    fn frame(&self, id: &str) -> DriverResult<camoufox_juggler::Frame> {
        self.page
            .frame(id)
            .ok_or_else(|| "the frame was removed from the page".to_string())
    }
}
