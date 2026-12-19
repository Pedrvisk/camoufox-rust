//! Navigation: `goto`, `navigate` and `reload`.

use super::*;

/// How long `goto`/`navigate` wait for a fresh page's main frame to
/// attach (cold starts on macOS and Windows runners can take a while).
const MAIN_FRAME_TIMEOUT: Duration = Duration::from_secs(30);
use crate::protocol::commands::{Navigate, Reload};

impl JugglerPage {
    /// Navigates the main frame to `url` and waits for the load event.
    pub async fn goto(&self, url: &str) -> Result<String> {
        self.goto_with_timeout(url, Duration::from_secs(60)).await
    }

    /// [`JugglerPage::goto`] with a custom navigation timeout.
    #[tracing::instrument(level = "debug", parent = &self.span, skip(self))]
    pub async fn goto_with_timeout(&self, url: &str, timeout: Duration) -> Result<String> {
        self.wait_until(
            || self.main_frame_id().is_some(),
            MAIN_FRAME_TIMEOUT,
            "main frame",
        )
        .await?;
        let main_frame = self
            .main_frame_id()
            .ok_or_else(|| JugglerError::Protocol("main frame disappeared".into()))?;

        let navigation_id = self
            .connection
            .call(
                Some(&self.session_id),
                &Navigate {
                    frame_id: main_frame.clone(),
                    url: url.to_string(),
                    referer: None,
                },
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?
            .navigation_id;

        // Wait for our navigation to commit (or a same-document navigation).
        self.wait_until(
            || {
                navigation_id.as_deref().is_none_or(|id| {
                    self.state
                        .commits
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|(_, frame, nav)| frame == &main_frame && nav == id)
                }) || self.url().as_deref() == Some(url)
            },
            timeout,
            "navigation commit",
        )
        .await?;
        let commit_seq = self
            .state
            .commits
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, frame, _)| frame == &main_frame)
            .map(|(seq, _, _)| *seq)
            .max()
            .unwrap_or(0);

        // Wait for the load event *after* the commit.
        self.wait_until(
            || {
                self.state
                    .lifecycle
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(seq, frame, name)| {
                        *seq > commit_seq && frame == &main_frame && name == "load"
                    })
            },
            timeout,
            "load event",
        )
        .await?;

        Ok(self.url().unwrap_or_else(|| url.to_string()))
    }

    /// Navigates to `url` without waiting for the load event.
    ///
    /// Unlike [`JugglerPage::goto`] (which blocks until the page fully
    /// loads), this only waits for the navigation to commit — the caller
    /// proceeds as soon as the DOM is arriving (e.g. wait for a selector
    /// next). Cuts the "full load" latency of heavy pages (trackers,
    /// assets) from the critical path.
    #[tracing::instrument(level = "debug", parent = &self.span, skip(self))]
    pub async fn navigate(&self, url: &str) -> Result<String> {
        self.wait_until(
            || self.main_frame_id().is_some(),
            MAIN_FRAME_TIMEOUT,
            "main frame",
        )
        .await?;
        let main_frame = self
            .main_frame_id()
            .ok_or_else(|| JugglerError::Protocol("main frame disappeared".into()))?;

        let navigation_id = self
            .connection
            .call(
                Some(&self.session_id),
                &Navigate {
                    frame_id: main_frame.clone(),
                    url: url.to_string(),
                    referer: None,
                },
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?
            .navigation_id;

        // Wait for our navigation to commit (or a same-document navigation).
        self.wait_until(
            || {
                navigation_id.as_deref().is_none_or(|id| {
                    self.state
                        .commits
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|(_, frame, nav)| frame == &main_frame && nav == id)
                }) || self.url().as_deref() == Some(url)
            },
            Duration::from_secs(30),
            "navigation commit",
        )
        .await?;

        Ok(self.url().unwrap_or_else(|| url.to_string()))
    }

    /// Reloads the page.
    #[tracing::instrument(level = "debug", parent = &self.span, skip(self))]
    pub async fn reload(&self) -> Result<()> {
        self.connection
            .call(Some(&self.session_id), &Reload {}, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }
}
