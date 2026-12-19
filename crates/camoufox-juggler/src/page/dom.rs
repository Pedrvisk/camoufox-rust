//! DOM: element lookup, content quads, scrolling and node adoption.

use super::*;
use crate::dom::{NodeDescription, Quad};
use crate::protocol::commands::{AdoptNode, DescribeNode, GetContentQuads, ScrollIntoViewIfNeeded};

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
        Ok(self.evaluate_remote_object(&expression).await?.object_id)
    }

    /// Content quads of an element by object id (`Page.getContentQuads`).
    ///
    /// Quads describe the element's layout box — possibly transformed or
    /// rotated; see [`crate::dom::Quad::bounding_box`] and
    /// [`crate::dom::Quad::center`] for click targeting.
    pub async fn content_quads(&self, object_id: &str) -> Result<Vec<Quad>> {
        self.content_quads_in(None, object_id).await
    }

    /// [`JugglerPage::content_quads`] for an element of `frame`. Quads are in
    /// top-level viewport coordinates, ready for mouse input.
    pub(crate) async fn content_quads_in(
        &self,
        frame: Option<&str>,
        object_id: &str,
    ) -> Result<Vec<Quad>> {
        let command = GetContentQuads {
            frame_id: self.resolve_frame(frame)?,
            object_id: object_id.to_string(),
        };
        let result = self
            .connection
            .call(Some(&self.session_id), &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(result.quads)
    }

    /// Content quads of the first element matching `selector`
    /// (`None` when the selector matches nothing).
    pub async fn element_quads(&self, selector: &str) -> Result<Option<Vec<Quad>>> {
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
        let command = ScrollIntoViewIfNeeded {
            frame_id: self.resolve_frame(frame)?,
            object_id: object_id.to_string(),
        };
        self.connection
            .call(Some(&self.session_id), &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }

    /// Describes a node (`Page.describeNode`): which frame owns it and,
    /// for iframes, the content frame id.
    pub async fn describe_node(&self, object_id: &str) -> Result<NodeDescription> {
        self.describe_node_in(None, object_id).await
    }

    /// [`JugglerPage::describe_node`] for an element of `frame`.
    pub(crate) async fn describe_node_in(
        &self,
        frame: Option<&str>,
        object_id: &str,
    ) -> Result<NodeDescription> {
        let command = DescribeNode {
            frame_id: self.resolve_frame(frame)?,
            object_id: object_id.to_string(),
        };
        self.connection
            .call(Some(&self.session_id), &command, DEFAULT_COMMAND_TIMEOUT)
            .await
    }

    /// Adopts a node into another execution context (`Page.adoptNode`),
    /// returning the new object id (`None` when the node is detached).
    pub async fn adopt_node(
        &self,
        object_id: &str,
        to_execution_context: &str,
    ) -> Result<Option<String>> {
        let command = AdoptNode {
            frame_id: self.resolve_frame(None)?,
            object_id: object_id.to_string(),
            execution_context_id: to_execution_context.to_string(),
        };
        let result = self
            .connection
            .call(Some(&self.session_id), &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(result.remote_object.and_then(|object| object.object_id))
    }

    /// Assigns files to a file input of `frame` (`Page.setFileInputFiles`).
    pub(crate) async fn set_file_input_files_in(
        &self,
        frame: Option<&str>,
        object_id: &str,
        files: Vec<String>,
    ) -> Result<()> {
        let command = crate::protocol::commands::SetFileInputFiles {
            frame_id: self.resolve_frame(frame)?,
            object_id: object_id.to_string(),
            files,
        };
        self.connection
            .call(Some(&self.session_id), &command, DEFAULT_COMMAND_TIMEOUT)
            .await?;
        Ok(())
    }
}
