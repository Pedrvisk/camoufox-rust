//! Dialogs, file choosers and workers.

use super::*;

/// Data captured from a `Page.fileChooserOpened` event.
#[derive(Debug, Clone)]
pub(super) struct PendingFileChooser {
    pub(super) object_id: String,
    pub(super) execution_context_id: String,
    pub(super) frame_id: String,
}

/// An intercepted file chooser: the `<input type=file>` element that
/// triggered it, ready to receive files through [`FileChooser::set_files`].
pub struct FileChooser {
    /// Remote object id of the input element.
    pub object_id: String,
    /// Execution context the element lives in.
    pub execution_context_id: String,
    /// Frame the element lives in.
    pub frame_id: String,
    pub(super) connection: Arc<Connection>,
    pub(super) session_id: String,
}

impl FileChooser {
    /// Assigns local files to the input element.
    ///
    /// Paths must be absolute and readable by the browser process.
    pub async fn set_files(&self, files: &[impl AsRef<std::path::Path>]) -> Result<()> {
        let files: Vec<String> = files
            .iter()
            .map(|path| path.as_ref().to_string_lossy().into_owned())
            .collect();
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.setFileInputFiles",
                serde_json::json!({
                    "frameId": self.frame_id,
                    "objectId": self.object_id,
                    "files": files,
                }),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }
}

/// Extracts (executionContextId, objectId) from a file chooser event.
pub(super) fn decode_file_chooser(params: &Value) -> Option<(String, String)> {
    let execution_context_id = params
        .get("executionContextId")
        .and_then(Value::as_str)?
        .to_string();
    let object_id = params
        .pointer("/element/objectId")
        .and_then(Value::as_str)?
        .to_string();
    Some((execution_context_id, object_id))
}

/// An open JS dialog (alert/confirm/prompt/beforeunload).
#[derive(Debug, Clone, serde::Serialize)]
pub struct Dialog {
    /// Dialog id.
    pub id: String,
    /// Dialog type.
    pub kind: String,
    /// Dialog message.
    pub message: String,
    /// Default prompt value, when any.
    pub default_value: Option<String>,
}

impl JugglerPage {
    /// Currently open dialogs.
    pub fn dialogs(&self) -> Vec<Dialog> {
        self.state
            .dialogs
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    /// Accepts or dismisses a dialog.
    pub async fn handle_dialog(
        &self,
        dialog_id: &str,
        accept: bool,
        prompt_text: Option<&str>,
    ) -> Result<()> {
        let mut params = serde_json::json!({"dialogId": dialog_id, "accept": accept});
        if let Some(text) = prompt_text {
            params["promptText"] = Value::String(text.to_string());
        }
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.handleDialog",
                params,
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Enables or disables file chooser interception.
    ///
    /// While enabled, `<input type=file>` clicks surface as
    /// `Page.fileChooserOpened` events instead of opening the OS dialog;
    /// collect them with [`JugglerPage::wait_for_file_chooser`].
    pub async fn set_intercept_file_chooser(&self, enabled: bool) -> Result<()> {
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.setInterceptFileChooserDialog",
                serde_json::json!({"enabled": enabled}),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Number of file choosers waiting to be handled.
    pub fn file_choosers_pending(&self) -> usize {
        self.state.file_choosers.lock().unwrap().len()
    }

    /// Waits for the next intercepted file chooser.
    ///
    /// Requires [`JugglerPage::set_intercept_file_chooser`] to be enabled.
    /// The returned handle's [`FileChooser::set_files`] assigns local
    /// files to the input element.
    pub async fn wait_for_file_chooser(&self, timeout: Duration) -> Result<FileChooser> {
        self.wait_until(
            || !self.state.file_choosers.lock().unwrap().is_empty(),
            timeout,
            "file chooser",
        )
        .await?;
        let pending = self
            .state
            .file_choosers
            .lock()
            .unwrap()
            .pop()
            .ok_or_else(|| JugglerError::Protocol("file chooser disappeared".into()))?;
        Ok(FileChooser {
            object_id: pending.object_id,
            execution_context_id: pending.execution_context_id,
            frame_id: pending.frame_id,
            connection: self.connection.clone(),
            session_id: self.session_id.clone(),
        })
    }

    /// Active workers in this page.
    pub fn workers(&self) -> Vec<crate::worker::WorkerInfo> {
        self.state
            .workers
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    /// Subscribes to worker lifecycle (created/destroyed) and message
    /// events.
    pub fn worker_events(&self) -> crate::worker::WorkerEvents {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.state.worker_broadcast.lock().unwrap().push(tx);
        crate::worker::WorkerEvents::new(rx)
    }

    /// Sends a message to a worker (`Page.sendMessageToWorker`).
    ///
    /// Payloads are conventionally JSON strings — the channel Playwright
    /// uses to drive a full Juggler session inside the worker.
    pub async fn send_message_to_worker(&self, worker_id: &str, message: &str) -> Result<()> {
        let frame_id = self
            .state
            .workers
            .lock()
            .unwrap()
            .get(worker_id)
            .map(|worker| worker.frame_id.clone())
            .ok_or_else(|| JugglerError::Protocol(format!("unknown worker '{worker_id}'")))?;
        self.connection
            .send_command(
                Some(&self.session_id),
                "Page.sendMessageToWorker",
                serde_json::json!({
                    "frameId": frame_id,
                    "workerId": worker_id,
                    "message": message,
                }),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }
}
