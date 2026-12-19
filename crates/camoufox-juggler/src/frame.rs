//! Frames (the main frame and iframes) of a page.
//!
//! Every page method that runs JavaScript targets the main frame. A
//! [`Frame`] handle runs the same operations inside an iframe: `evaluate`,
//! `content` and auto-waiting [`Locator`]s whose clicks land at the right
//! spot of the top-level viewport.
//!
//! ```no_run
//! # async fn demo(page: std::sync::Arc<camoufox_juggler::JugglerPage>) -> camoufox_juggler::Result<()> {
//! use std::time::Duration;
//!
//! // By the <iframe> element that hosts it…
//! let checkout = page.frame_for_element("iframe#checkout").await?.unwrap();
//! checkout.locator("input[name=card]").fill("4242 4242 4242 4242").await?;
//!
//! // …or by URL, waiting for it to show up.
//! let widget = page.wait_for_frame("challenges.example", Duration::from_secs(10)).await?;
//! println!("{:?}", widget.evaluate("document.title").await?);
//!
//! for info in page.frames() {
//!     println!("{} {:?} {:?}", info.id, info.parent_id, info.url);
//! }
//! # Ok(())
//! # }
//! ```

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::connection::DEFAULT_COMMAND_TIMEOUT;
use crate::error::{JugglerError, Result};
use crate::locator::Locator;
use crate::page::JugglerPage;

/// A snapshot of one frame of the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameInfo {
    /// Frame id.
    pub id: String,
    /// Parent frame id (`None` for the main frame).
    pub parent_id: Option<String>,
    /// Latest committed URL, when known.
    pub url: Option<String>,
}

/// A handle to one frame of a page. Cheap to clone; it stays usable while
/// the frame is attached (operations fail once the iframe is removed).
#[derive(Clone)]
pub struct Frame {
    page: Arc<JugglerPage>,
    id: String,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame").field("id", &self.id).finish()
    }
}

impl Frame {
    /// The frame id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The page that owns the frame.
    pub fn page(&self) -> &Arc<JugglerPage> {
        &self.page
    }

    /// Whether this is the page's main frame.
    pub fn is_main(&self) -> bool {
        self.page.main_frame_id().as_deref() == Some(self.id.as_str())
    }

    /// Whether the frame was removed from the page.
    pub fn is_detached(&self) -> bool {
        !self.page.has_frame(&self.id)
    }

    /// The frame's current URL, when known.
    pub fn url(&self) -> Option<String> {
        self.info().and_then(|info| info.url)
    }

    /// The parent frame (`None` for the main frame or a detached frame).
    pub fn parent(&self) -> Option<Frame> {
        let parent = self.info()?.parent_id?;
        self.page.frame(&parent)
    }

    /// Direct child frames.
    pub fn child_frames(&self) -> Vec<Frame> {
        self.page
            .frames()
            .into_iter()
            .filter(|info| info.parent_id.as_deref() == Some(self.id.as_str()))
            .map(|info| Frame {
                page: self.page.clone(),
                id: info.id,
            })
            .collect()
    }

    /// Evaluates a JS expression (by value) inside the frame.
    pub async fn evaluate(&self, expression: &str) -> Result<Value> {
        self.evaluate_with_timeout(expression, DEFAULT_COMMAND_TIMEOUT)
            .await
    }

    /// [`Frame::evaluate`] with a custom timeout.
    pub async fn evaluate_with_timeout(
        &self,
        expression: &str,
        timeout: Duration,
    ) -> Result<Value> {
        self.page
            .evaluate_in(Some(&self.id), expression, timeout)
            .await
    }

    /// The frame document's HTML.
    pub async fn content(&self) -> Result<String> {
        let html = self.evaluate("document.documentElement.outerHTML").await?;
        html.as_str()
            .map(str::to_string)
            .ok_or_else(|| JugglerError::Protocol("content() returned a non-string".into()))
    }

    /// A [`Locator`] for the first element matching `selector` inside the
    /// frame.
    pub fn locator(&self, selector: &str) -> Locator {
        Locator::new(self.page.clone(), Some(self.id.clone()), selector)
    }

    /// Waits until `selector` is visible inside the frame and returns its
    /// locator.
    pub async fn wait_for_selector(&self, selector: &str) -> Result<Locator> {
        let locator = self.locator(selector);
        locator
            .wait_for(crate::locator::ElementState::Visible)
            .await?;
        Ok(locator)
    }

    /// The `<iframe>` element in this frame whose document is the frame
    /// matched by `selector` (see [`JugglerPage::frame_for_element`]).
    pub async fn frame_for_element(&self, selector: &str) -> Result<Option<Frame>> {
        self.page.content_frame_of(Some(&self.id), selector).await
    }

    fn info(&self) -> Option<FrameInfo> {
        self.page
            .frames()
            .into_iter()
            .find(|info| info.id == self.id)
    }
}

impl JugglerPage {
    /// Every attached frame, the main frame first, then in tree order.
    pub fn frames(&self) -> Vec<FrameInfo> {
        pre_order(self.frame_infos())
    }

    /// A handle to the frame with this id, if it's attached.
    pub fn frame(self: &Arc<Self>, id: &str) -> Option<Frame> {
        self.has_frame(id).then(|| Frame {
            page: self.clone(),
            id: id.to_string(),
        })
    }

    /// A handle to the main frame.
    pub fn main_frame(self: &Arc<Self>) -> Option<Frame> {
        let id = self.main_frame_id()?;
        Some(Frame {
            page: self.clone(),
            id,
        })
    }

    /// The first frame whose URL contains `needle`.
    pub fn frame_by_url(self: &Arc<Self>, needle: &str) -> Option<Frame> {
        self.frames()
            .into_iter()
            .find(|info| info.url.as_deref().is_some_and(|url| url.contains(needle)))
            .map(|info| Frame {
                page: self.clone(),
                id: info.id,
            })
    }

    /// Waits until a frame whose URL contains `needle` is attached.
    pub async fn wait_for_frame(
        self: &Arc<Self>,
        needle: &str,
        timeout: Duration,
    ) -> Result<Frame> {
        self.wait_until(
            || self.frame_by_url(needle).is_some(),
            timeout,
            &format!("frame with URL containing '{needle}'"),
        )
        .await?;
        self.frame_by_url(needle)
            .ok_or_else(|| JugglerError::Protocol(format!("frame '{needle}' was detached")))
    }

    /// The frame displayed by the `<iframe>`/`<frame>` element matching the
    /// CSS `selector` in the main frame (`None` when nothing matches or the
    /// element hosts no document).
    pub async fn frame_for_element(self: &Arc<Self>, selector: &str) -> Result<Option<Frame>> {
        self.content_frame_of(None, selector).await
    }

    pub(crate) async fn content_frame_of(
        self: &Arc<Self>,
        frame: Option<&str>,
        selector: &str,
    ) -> Result<Option<Frame>> {
        let expression = format!(
            "document.querySelector({})",
            serde_json::to_string(selector)?
        );
        let result = self.evaluate_remote_object_in(frame, &expression).await?;
        let Some(object_id) = crate::dom::object_id_of(&result)? else {
            return Ok(None);
        };
        let description = self.describe_node_in(frame, &object_id).await?;
        Ok(description.content_frame_id.and_then(|id| self.frame(&id)))
    }
}

/// Orders frames so every parent comes before its children (pre-order,
/// siblings by id).
fn pre_order(frames: Vec<FrameInfo>) -> Vec<FrameInfo> {
    fn visit(parent: Option<&str>, frames: &[FrameInfo], out: &mut Vec<FrameInfo>) {
        let mut children: Vec<&FrameInfo> = frames
            .iter()
            .filter(|info| info.parent_id.as_deref() == parent)
            .collect();
        children.sort_by(|a, b| a.id.cmp(&b.id));
        for child in children {
            out.push(child.clone());
            visit(Some(&child.id), frames, out);
        }
    }
    let mut out = Vec::with_capacity(frames.len());
    visit(None, &frames, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str, parent: Option<&str>) -> FrameInfo {
        FrameInfo {
            id: id.into(),
            parent_id: parent.map(str::to_string),
            url: None,
        }
    }

    #[test]
    fn orders_parents_before_children() {
        let ordered = pre_order(vec![
            info("c2", Some("b")),
            info("b", Some("a")),
            info("a", None),
            info("c1", Some("b")),
            info("d", Some("a")),
        ]);
        let ids: Vec<_> = ordered.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c1", "c2", "d"]);
    }
}
