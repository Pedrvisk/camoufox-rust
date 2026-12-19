//! Media and viewport: screenshots, screencast, emulation, viewport and zoom.

use super::*;

impl JugglerPage {
    /// Sets the viewport size.
    pub async fn set_viewport(&self, width: u32, height: u32) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.setViewportSize",
                protocol::viewport_size(width, height),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Brings the page to the front.
    pub async fn bring_to_front(&self) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.bringToFront",
                serde_json::json!({}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Takes a screenshot of the current viewport and writes it to `path`.
    pub async fn screenshot(&self, path: &std::path::Path) -> Result<()> {
        self.screenshot_with_mime(path, "image/png").await
    }

    /// [`JugglerPage::screenshot`] with a MIME type (`image/png`/`image/jpeg`).
    pub async fn screenshot_with_mime(&self, path: &std::path::Path, mime: &str) -> Result<()> {
        let dims = self
            .evaluate("({w: window.innerWidth, h: window.innerHeight})")
            .await?;
        let width = dims.get("w").and_then(Value::as_f64).unwrap_or(1280.0);
        let height = dims.get("h").and_then(Value::as_f64).unwrap_or(720.0);
        let result = self
            .connection
            .send_command(
                Some(&self.session_id),
                "Page.screenshot",
                protocol::screenshot(mime, 0.0, 0.0, width, height),
                Duration::from_secs(30),
            )
            .await?;
        let data = result
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| JugglerError::Protocol("screenshot returned no data".into()))?;
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| JugglerError::Protocol(format!("screenshot base64: {e}")))?;
        tokio::fs::write(path, bytes)
            .await
            .map_err(|e| JugglerError::Io(format!("write {}: {e}", path.display())))?;
        Ok(())
    }

    /// Subscribes to screencast frames (call before
    /// [`JugglerPage::start_screencast`]; frames are auto-acked so the
    /// browser keeps producing them).
    pub fn screencast_frames(&self) -> crate::screencast::ScreencastFrames {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.state.screencast_broadcast.lock().unwrap().push(tx);
        crate::screencast::ScreencastFrames::new(rx)
    }

    /// Starts the screencast.
    ///
    /// `quality` is the JPEG quality (0-100). Frames arrive through
    /// [`JugglerPage::screencast_frames`] as long as the stream is held.
    pub async fn start_screencast(&self, width: u64, height: u64, quality: u64) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.startScreencast",
                crate::screencast::start_screencast(width, height, quality),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Stops the screencast.
    pub async fn stop_screencast(&self) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.stopScreencast",
                serde_json::json!({}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Emulates media features for this page (`Page.setEmulatedMedia`):
    /// media type (`screen`/`print`), color scheme, reduced motion,
    /// forced colors and contrast.
    ///
    /// ```text
    /// page.emulate_media(&EmulatedMedia::dark_mode()).await?;
    /// page.emulate_media(&EmulatedMedia::print()).await?;
    /// page.emulate_media(&EmulatedMedia::reset()).await?;
    /// ```
    pub async fn emulate_media(&self, media: &crate::emulation::EmulatedMedia) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.setEmulatedMedia",
                media.to_params(),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Toggles the touch capability of this page's browser context
    /// (`Browser.setTouchOverride`).
    ///
    /// `Some(true)` makes content behave as a touch device (complements
    /// [`crate::input`]'s `tap`/`touch_event` dispatch); `None` clears
    /// the override. Must be set before the page needs to observe it.
    pub async fn set_touch_override(&self, has_touch: Option<bool>) -> Result<()> {
        self.connection
            .send_command(
                None,
                "Browser.setTouchOverride",
                crate::emulation::touch_override(self.browser_context_id.as_deref(), has_touch),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Sets the viewport size (`Page.setViewportSize`).
    ///
    /// The browser window is resized to fit; CSS `@viewport`/media
    /// queries observe the new size.
    pub async fn set_viewport_size(&self, width: u32, height: u32) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.setViewportSize",
                protocol::viewport_size(width, height),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Removes the viewport override: the window returns to its natural
    /// size (`Page.setViewportSize` with `null`).
    pub async fn reset_viewport(&self) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.setViewportSize",
                serde_json::json!({"viewportSize": null}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Sets the page zoom (`Page.setZoom`).
    ///
    /// Must be within `0.3..=5.0` (the browser's own limits); the device
    /// pixel ratio is adjusted to match.
    pub async fn set_zoom(&self, zoom: f64) -> Result<()> {
        if !(0.3..=5.0).contains(&zoom) {
            return Err(JugglerError::Protocol(
                "zoom must be between 0.3 and 5".into(),
            ));
        }
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.setZoom",
                serde_json::json!({"zoom": zoom}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }
}
