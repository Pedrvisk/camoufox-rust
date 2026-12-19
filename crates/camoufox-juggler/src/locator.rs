//! Selector-based element handles with auto-waiting.
//!
//! A [`Locator`] describes *how to find* an element (a CSS selector plus an
//! optional index), not a resolved node: every action re-queries the page,
//! so it survives re-renders and navigations. Actions first wait until the
//! element is actionable (attached, visible, enabled and, for text input,
//! editable), then act through real input events:
//!
//! ```no_run
//! # async fn demo(page: std::sync::Arc<camoufox_juggler::JugglerPage>) -> camoufox_juggler::Result<()> {
//! page.locator("input[name=q]").fill("camoufox").await?;
//! page.locator("button[type=submit]").click().await?;
//! let heading = page.wait_for_selector("h1").await?.text_content().await?;
//! println!("{heading:?}");
//! # Ok(())
//! # }
//! ```

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::error::{JugglerError, Result};
use crate::input::{Modifiers, MouseButton};
use crate::page::JugglerPage;

/// Default time a locator action waits for its element.
pub const DEFAULT_LOCATOR_TIMEOUT: Duration = Duration::from_secs(30);

/// Delay between two actionability probes.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The element state [`Locator::wait_for`] waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementState {
    /// Present in the DOM.
    Attached,
    /// Not present in the DOM.
    Detached,
    /// Present, rendered with a non-empty box and not `visibility: hidden`.
    Visible,
    /// Absent or not visible.
    Hidden,
}

/// What an action needs from its element before it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Requirement {
    /// Visible and enabled (clicks, hovers).
    Interactable,
    /// Visible, enabled and accepts text (fill, typing).
    Editable,
    /// Merely attached (reading text/attributes, focusing).
    Attached,
}

/// One snapshot of the element as seen from the page.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
struct Probe {
    count: usize,
    attached: bool,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    editable: bool,
}

impl Probe {
    fn satisfies_state(&self, state: ElementState) -> bool {
        match state {
            ElementState::Attached => self.attached,
            ElementState::Detached => !self.attached,
            ElementState::Visible => self.attached && self.visible,
            ElementState::Hidden => !self.attached || !self.visible,
        }
    }

    fn satisfies(&self, requirement: Requirement) -> bool {
        match requirement {
            Requirement::Attached => self.attached,
            Requirement::Interactable => self.attached && self.visible && self.enabled,
            Requirement::Editable => self.attached && self.visible && self.enabled && self.editable,
        }
    }

    /// Why the element is not ready yet (for timeout messages).
    fn blocker(&self) -> &'static str {
        if !self.attached {
            "no matching element"
        } else if !self.visible {
            "element is not visible"
        } else if !self.enabled {
            "element is disabled"
        } else if !self.editable {
            "element is not editable"
        } else {
            "element is ready"
        }
    }
}

/// A lazily resolved element: a CSS selector and the index of the match
/// to act on. Created by [`JugglerPage::locator`].
#[derive(Clone)]
pub struct Locator {
    page: Arc<JugglerPage>,
    /// Frame to search (`None` = main frame).
    frame: Option<String>,
    selector: String,
    /// Match index; negative counts from the end (`-1` = last).
    index: i64,
    timeout: Duration,
}

impl std::fmt::Debug for Locator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Locator")
            .field("frame", &self.frame)
            .field("selector", &self.selector)
            .field("index", &self.index)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl Locator {
    pub(crate) fn new(page: Arc<JugglerPage>, frame: Option<String>, selector: &str) -> Self {
        Self {
            page,
            frame,
            selector: selector.to_string(),
            index: 0,
            timeout: DEFAULT_LOCATOR_TIMEOUT,
        }
    }
}

impl JugglerPage {
    /// A [`Locator`] for the first element matching the CSS `selector`.
    pub fn locator(self: &Arc<Self>, selector: &str) -> Locator {
        Locator::new(self.clone(), None, selector)
    }

    /// Waits until an element matching `selector` is visible and returns
    /// its locator ([`DEFAULT_LOCATOR_TIMEOUT`]).
    pub async fn wait_for_selector(self: &Arc<Self>, selector: &str) -> Result<Locator> {
        let locator = self.locator(selector);
        locator.wait_for(ElementState::Visible).await?;
        Ok(locator)
    }
}

impl Locator {
    /// The CSS selector.
    pub fn selector(&self) -> &str {
        &self.selector
    }

    /// The `n`-th match (0-based; negative counts from the end).
    pub fn nth(&self, n: i64) -> Locator {
        Locator {
            index: n,
            ..self.clone()
        }
    }

    /// The first match.
    pub fn first(&self) -> Locator {
        self.nth(0)
    }

    /// The last match.
    pub fn last(&self) -> Locator {
        self.nth(-1)
    }

    /// Uses `timeout` for this locator's waits instead of
    /// [`DEFAULT_LOCATOR_TIMEOUT`].
    pub fn with_timeout(&self, timeout: Duration) -> Locator {
        Locator {
            timeout,
            ..self.clone()
        }
    }

    // -- Waiting ---------------------------------------------------------------

    /// Waits until the element reaches `state`.
    pub async fn wait_for(&self, state: ElementState) -> Result<()> {
        self.poll(
            |probe| probe.satisfies_state(state),
            || format!("{state:?}"),
        )
        .await
        .map(|_| ())
    }

    /// Number of elements matching the selector right now (no waiting).
    pub async fn count(&self) -> Result<usize> {
        Ok(self.probe().await?.count)
    }

    /// Whether the element is visible right now (no waiting).
    pub async fn is_visible(&self) -> Result<bool> {
        Ok(self.probe().await?.satisfies_state(ElementState::Visible))
    }

    /// Whether the element exists and is enabled right now (no waiting).
    pub async fn is_enabled(&self) -> Result<bool> {
        let probe = self.probe().await?;
        Ok(probe.attached && probe.enabled)
    }

    // -- Actions -----------------------------------------------------------------

    /// Scrolls the element into view and clicks its center with the left
    /// button.
    pub async fn click(&self) -> Result<()> {
        self.click_with(MouseButton::Left, Modifiers::NONE).await
    }

    /// Like [`Locator::click`] with an explicit button and modifiers.
    pub async fn click_with(&self, button: MouseButton, modifiers: Modifiers) -> Result<()> {
        let (x, y) = self.actionable_point().await?;
        self.page.click_with(x, y, button, modifiers).await
    }

    /// Double-clicks the element's center.
    pub async fn dblclick(&self) -> Result<()> {
        let (x, y) = self.actionable_point().await?;
        self.page.double_click(x, y).await
    }

    /// Moves the mouse over the element's center.
    pub async fn hover(&self) -> Result<()> {
        let (x, y) = self.actionable_point().await?;
        self.page.mouse_move(x, y).await
    }

    /// Drags this element onto `target` (center to center) and drops it,
    /// firing the HTML5 drag-and-drop events. Both elements are awaited
    /// and scrolled into view first, so they should fit in the viewport
    /// together.
    pub async fn drag_to(&self, target: &Locator) -> Result<()> {
        let from = self.actionable_point().await?;
        let to = target.actionable_point().await?;
        self.page.drag_and_drop(from, to).await
    }

    /// Focuses the element.
    pub async fn focus(&self) -> Result<()> {
        self.wait_until_ready(Requirement::Attached).await?;
        self.run_on_element("el => { el.focus(); return true; }")
            .await
            .map(|_| ())
    }

    /// Replaces the element's text: focuses it, selects the current content
    /// and inserts `text` as a single input (an empty `text` clears it).
    pub async fn fill(&self, text: &str) -> Result<()> {
        self.wait_until_ready(Requirement::Editable).await?;
        self.run_on_element(SELECT_ALL_SCRIPT).await?;
        if text.is_empty() {
            self.run_on_element("el => { document.execCommand('delete'); return true; }")
                .await?;
            Ok(())
        } else {
            self.page.type_text(text).await
        }
    }

    /// Focuses the element and inserts `text` at the caret (keeps existing
    /// content).
    pub async fn type_text(&self, text: &str) -> Result<()> {
        self.wait_until_ready(Requirement::Editable).await?;
        self.run_on_element("el => { el.focus(); return true; }")
            .await?;
        self.page.type_text(text).await
    }

    /// Focuses the element and presses a named key (e.g. `"Enter"`).
    pub async fn press(&self, key: &str) -> Result<()> {
        self.wait_until_ready(Requirement::Attached).await?;
        self.run_on_element("el => { el.focus(); return true; }")
            .await?;
        self.page.press_key(key).await
    }

    // -- Files and screenshots -------------------------------------------------------

    /// Assigns local files to an `<input type=file>` (no file chooser
    /// involved). Paths must be readable by the browser process; relative
    /// paths are made absolute against the current directory.
    pub async fn set_input_files(&self, files: &[impl AsRef<std::path::Path>]) -> Result<()> {
        self.wait_until_ready(Requirement::Attached).await?;
        let mut paths = Vec::with_capacity(files.len());
        for file in files {
            let file = file.as_ref();
            let absolute = if file.is_absolute() {
                file.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|e| JugglerError::Io(format!("current dir: {e}")))?
                    .join(file)
            };
            if !absolute.is_file() {
                return Err(JugglerError::Io(format!(
                    "upload file not found: {}",
                    absolute.display()
                )));
            }
            paths.push(absolute.to_string_lossy().into_owned());
        }
        let is_file_input = self
            .run_on_element("el => el.tagName === 'INPUT' && el.type === 'file'")
            .await?;
        if is_file_input != Value::Bool(true) {
            return Err(JugglerError::Protocol(format!(
                "'{}' is not an <input type=file>",
                self.selector
            )));
        }
        let object_id = self.object_id().await?;
        self.page
            .set_file_input_files_in(self.frame.as_deref(), &object_id, paths)
            .await
    }

    /// Screenshots just this element (PNG), scrolling it into view first.
    pub async fn screenshot(&self, path: &std::path::Path) -> Result<()> {
        self.wait_until_ready(Requirement::Attached).await?;
        self.poll(
            |probe| probe.satisfies_state(ElementState::Visible),
            || "visible".into(),
        )
        .await?;
        let object_id = self.object_id().await?;
        let frame = self.frame.as_deref();
        self.page.scroll_into_view_in(frame, &object_id).await?;
        let quads = self.page.content_quads_in(frame, &object_id).await?;
        let (x, y, width, height) = bounding_box(&quads).ok_or_else(|| {
            JugglerError::Protocol(format!("'{}' has no layout box", self.selector))
        })?;
        self.page
            .screenshot_area(path, "image/png", x, y, width, height)
            .await
    }

    // -- Reading -----------------------------------------------------------------

    /// `textContent` of the element (waits for it to be attached).
    pub async fn text_content(&self) -> Result<Option<String>> {
        self.wait_until_ready(Requirement::Attached).await?;
        Ok(self
            .run_on_element("el => el.textContent")
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// Rendered `innerText` of the element (waits for it to be attached).
    pub async fn inner_text(&self) -> Result<String> {
        self.wait_until_ready(Requirement::Attached).await?;
        Ok(self
            .run_on_element("el => el.innerText ?? el.textContent ?? ''")
            .await?
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    /// An attribute's value (`None` when absent).
    pub async fn get_attribute(&self, name: &str) -> Result<Option<String>> {
        self.wait_until_ready(Requirement::Attached).await?;
        let script = format!("el => el.getAttribute({})", serde_json::to_string(name)?);
        Ok(self
            .run_on_element(&script)
            .await?
            .as_str()
            .map(str::to_string))
    }

    /// The `value` of an `<input>`, `<textarea>` or `<select>`.
    pub async fn input_value(&self) -> Result<String> {
        self.wait_until_ready(Requirement::Attached).await?;
        let value = self
            .run_on_element(
                "el => { if (!('value' in el)) throw new Error('element has no value'); \
                 return String(el.value); }",
            )
            .await?;
        Ok(value.as_str().unwrap_or_default().to_string())
    }

    // -- Internals ---------------------------------------------------------------

    async fn probe(&self) -> Result<Probe> {
        let value = self
            .page
            .evaluate_in(
                self.frame.as_deref(),
                &probe_script(&self.selector, self.index)?,
                crate::connection::DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        serde_json::from_value(value)
            .map_err(|e| JugglerError::Protocol(format!("unexpected locator probe result: {e}")))
    }

    /// Probes until `done` holds or the timeout expires.
    async fn poll(
        &self,
        mut done: impl FnMut(&Probe) -> bool,
        wanted: impl Fn() -> String,
    ) -> Result<Probe> {
        let deadline = tokio::time::Instant::now() + self.timeout;
        loop {
            let probe = self.probe().await?;
            if done(&probe) {
                return Ok(probe);
            }
            if tokio::time::Instant::now() + POLL_INTERVAL > deadline {
                return Err(JugglerError::timeout(
                    format!(
                        "locator '{}' (index {}): waiting for {} ({})",
                        self.selector,
                        self.index,
                        wanted(),
                        probe.blocker(),
                    ),
                    self.timeout,
                ));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    async fn wait_until_ready(&self, requirement: Requirement) -> Result<()> {
        self.poll(
            |probe| probe.satisfies(requirement),
            || format!("{requirement:?}").to_lowercase(),
        )
        .await
        .map(|_| ())
    }

    /// Waits until clickable, scrolls into view and returns the center of
    /// the element's first content quad (viewport coordinates).
    async fn actionable_point(&self) -> Result<(f64, f64)> {
        self.wait_until_ready(Requirement::Interactable).await?;
        let object_id = self.object_id().await?;
        let frame = self.frame.as_deref();
        self.page.scroll_into_view_in(frame, &object_id).await?;
        let quads = self.page.content_quads_in(frame, &object_id).await?;
        let quad = quads.first().ok_or_else(|| {
            JugglerError::Protocol(format!("'{}' has no layout box", self.selector))
        })?;
        let center = quad.center();
        Ok((center.x, center.y))
    }

    async fn object_id(&self) -> Result<String> {
        let expression = element_script(&self.selector, self.index)?;
        let result = self
            .page
            .evaluate_remote_object_in(self.frame.as_deref(), &expression)
            .await?;
        result.object_id.ok_or_else(|| {
            JugglerError::Protocol(format!("'{}' matched no element", self.selector))
        })
    }

    /// Runs `function` (a JS function taking the element) against the
    /// element and returns its result by value.
    async fn run_on_element(&self, function: &str) -> Result<Value> {
        let expression = format!(
            "(() => {{ const el = {}; if (!el) throw new Error('element not found'); \
             return ({function})(el); }})()",
            element_script(&self.selector, self.index)?
        );
        self.page
            .evaluate_in(
                self.frame.as_deref(),
                &expression,
                crate::connection::DEFAULT_COMMAND_TIMEOUT,
            )
            .await
    }
}

/// Union of the quads' bounding boxes as `(x, y, width, height)`.
fn bounding_box(quads: &[crate::dom::Quad]) -> Option<(f64, f64, f64, f64)> {
    let mut boxes = quads.iter().map(crate::dom::Quad::bounding_box);
    let (mut x0, mut y0, w, h) = boxes.next()?;
    let (mut x1, mut y1) = (x0 + w, y0 + h);
    for (x, y, w, h) in boxes {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x + w);
        y1 = y1.max(y + h);
    }
    Some((x0, y0, x1 - x0, y1 - y0))
}

/// Selects the element's current content (inputs, textareas and
/// contenteditable elements) after focusing it.
const SELECT_ALL_SCRIPT: &str = "el => { \
    el.focus(); \
    if (typeof el.select === 'function') { el.select(); return true; } \
    const range = document.createRange(); \
    range.selectNodeContents(el); \
    const selection = window.getSelection(); \
    selection.removeAllRanges(); \
    selection.addRange(range); \
    return true; }";

/// JS expression evaluating to the element (or `null`).
fn element_script(selector: &str, index: i64) -> Result<String> {
    Ok(format!(
        "(() => {{ const all = document.querySelectorAll({selector}); \
         const i = {index} < 0 ? all.length + {index} : {index}; \
         return all[i] || null; }})()",
        selector = serde_json::to_string(selector)?,
    ))
}

/// JS expression returning a [`Probe`] snapshot of the element.
fn probe_script(selector: &str, index: i64) -> Result<String> {
    Ok(format!(
        "(() => {{ const all = document.querySelectorAll({selector}); \
         const i = {index} < 0 ? all.length + {index} : {index}; \
         const el = all[i]; \
         if (!el) return {{ count: all.length, attached: false }}; \
         const style = window.getComputedStyle(el); \
         const rect = el.getBoundingClientRect(); \
         const visible = style.visibility !== 'hidden' && style.display !== 'none' \
           && rect.width > 0 && rect.height > 0; \
         const enabled = !el.disabled && !(el.closest && el.closest('fieldset[disabled]')) \
           && el.getAttribute('aria-disabled') !== 'true'; \
         const tag = el.tagName; \
         const textInput = tag === 'TEXTAREA' || (tag === 'INPUT' && !['checkbox','radio','button','submit','reset','file','image','range','color','hidden'].includes((el.type || '').toLowerCase())); \
         const editable = enabled && !el.readOnly && (el.isContentEditable || textInput); \
         return {{ count: all.length, attached: true, visible, enabled, editable }}; }})()",
        selector = serde_json::to_string(selector)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(attached: bool, visible: bool, enabled: bool, editable: bool) -> Probe {
        Probe {
            count: usize::from(attached),
            attached,
            visible,
            enabled,
            editable,
        }
    }

    #[test]
    fn states_follow_the_probe() {
        let missing = probe(false, false, false, false);
        let hidden = probe(true, false, true, false);
        let shown = probe(true, true, true, false);
        assert!(missing.satisfies_state(ElementState::Detached));
        assert!(missing.satisfies_state(ElementState::Hidden));
        assert!(!missing.satisfies_state(ElementState::Attached));
        assert!(hidden.satisfies_state(ElementState::Attached));
        assert!(hidden.satisfies_state(ElementState::Hidden));
        assert!(!hidden.satisfies_state(ElementState::Visible));
        assert!(shown.satisfies_state(ElementState::Visible));
        assert!(!shown.satisfies_state(ElementState::Hidden));
    }

    #[test]
    fn actions_need_the_right_readiness() {
        let disabled = probe(true, true, false, false);
        let button = probe(true, true, true, false);
        let input = probe(true, true, true, true);
        assert!(!disabled.satisfies(Requirement::Interactable));
        assert!(disabled.satisfies(Requirement::Attached));
        assert!(button.satisfies(Requirement::Interactable));
        assert!(!button.satisfies(Requirement::Editable));
        assert!(input.satisfies(Requirement::Editable));
        assert_eq!(disabled.blocker(), "element is disabled");
        assert_eq!(
            probe(false, false, false, false).blocker(),
            "no matching element"
        );
    }

    #[test]
    fn probe_results_decode() {
        let missing: Probe =
            serde_json::from_value(serde_json::json!({"count": 0, "attached": false})).unwrap();
        assert_eq!(missing, probe(false, false, false, false));
        let full: Probe = serde_json::from_value(serde_json::json!({
            "count": 3, "attached": true, "visible": true, "enabled": true, "editable": false
        }))
        .unwrap();
        assert_eq!(full.count, 3);
        assert!(full.satisfies(Requirement::Interactable));
    }

    #[test]
    fn selectors_are_embedded_as_json_strings() {
        let script = element_script(r#"a[title="it's \ odd"]"#, -1).unwrap();
        assert!(script.contains(r#"document.querySelectorAll("a[title=\"it's \\ odd\"]")"#));
        assert!(script.contains("-1 < 0"));
        let script = probe_script("#id", 2).unwrap();
        assert!(script.contains(r##"querySelectorAll("#id")"##));
        assert!(script.contains("2 < 0 ? all.length + 2 : 2"));
    }
}
