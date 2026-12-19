//! DOM: element lookup, content quads, scrolling and node adoption.

use super::*;

impl JugglerPage {
    /// Evaluates a CSS selector and returns the element's remote object
    /// id (`returnByValue: false` evaluation).
    ///
    /// `Ok(None)` means the selector matched nothing. The object id stays
    /// valid until the node is removed or the context is destroyed by a
    /// navigation.
    pub async fn query_object_id(&self, selector: &str) -> Result<Option<String>> {
        let expression = format!(
            "document.querySelector({})",
            serde_json::to_string(selector)?
        );
        let result = self.evaluate_remote_object(&expression).await?;
        crate::dom::object_id_of(&result)
    }

    /// Content quads of an element by object id (`Page.getContentQuads`).
    ///
    /// Quads describe the element's layout box — possibly transformed or
    /// rotated; see [`crate::dom::Quad::bounding_box`] and
    /// [`crate::dom::Quad::center`] for click targeting.
    pub async fn content_quads(&self, object_id: &str) -> Result<Vec<crate::dom::Quad>> {
        self.content_quads_in(None, object_id).await
    }

    /// [`JugglerPage::content_quads`] for an element of `frame`. Quads are in
    /// top-level viewport coordinates, ready for mouse input.
    pub(crate) async fn content_quads_in(
        &self,
        frame: Option<&str>,
        object_id: &str,
    ) -> Result<Vec<crate::dom::Quad>> {
        let frame_id = self.resolve_frame(frame)?;
        let result = self
            .connection
            .send_command(
                Some(&self.session_id),
                "Page.getContentQuads",
                serde_json::json!({"frameId": frame_id, "objectId": object_id}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        crate::dom::decode_quads(&result)
    }

    /// Content quads of the first element matching `selector`
    /// (`None` when the selector matches nothing).
    pub async fn element_quads(&self, selector: &str) -> Result<Option<Vec<crate::dom::Quad>>> {
        match self.query_object_id(selector).await? {
            Some(object_id) => Ok(Some(self.content_quads(&object_id).await?)),
            None => Ok(None),
        }
    }

    /// Scrolls an element into view if needed
    /// (`Page.scrollIntoViewIfNeeded`).
    pub async fn scroll_into_view(&self, object_id: &str) -> Result<()> {
        self.scroll_into_view_in(None, object_id).await
    }

    /// [`JugglerPage::scroll_into_view`] for an element of `frame`.
    pub(crate) async fn scroll_into_view_in(
        &self,
        frame: Option<&str>,
        object_id: &str,
    ) -> Result<()> {
        let frame_id = self.resolve_frame(frame)?;
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.scrollIntoViewIfNeeded",
                serde_json::json!({"frameId": frame_id, "objectId": object_id}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Describes a node (`Page.describeNode`): which frame owns it and,
    /// for iframes, the content frame id.
    pub async fn describe_node(&self, object_id: &str) -> Result<crate::dom::NodeDescription> {
        self.describe_node_in(None, object_id).await
    }

    /// [`JugglerPage::describe_node`] for an element of `frame`.
    pub(crate) async fn describe_node_in(
        &self,
        frame: Option<&str>,
        object_id: &str,
    ) -> Result<crate::dom::NodeDescription> {
        let frame_id = self.resolve_frame(frame)?;
        let result = self
            .connection
            .send_command(
                Some(&self.session_id),
                "Page.describeNode",
                serde_json::json!({"frameId": frame_id, "objectId": object_id}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(crate::dom::decode_node_description(&result))
    }

    /// Adopts a node into another execution context (`Page.adoptNode`),
    /// returning the new object id (`None` when the node is detached).
    pub async fn adopt_node(
        &self,
        object_id: &str,
        to_execution_context: &str,
    ) -> Result<Option<String>> {
        let frame_id = self
            .main_frame_id()
            .ok_or_else(|| JugglerError::Protocol("no main frame".into()))?;
        let result = self
            .connection
            .send_command(
                Some(&self.session_id),
                "Page.adoptNode",
                serde_json::json!({
                    "frameId": frame_id,
                    "objectId": object_id,
                    "executionContextId": to_execution_context,
                }),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(result
            .pointer("/remoteObject/objectId")
            .and_then(Value::as_str)
            .map(str::to_string))
    }
}
