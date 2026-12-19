//! JavaScript runtime: execution contexts, evaluation, init scripts, console and bindings.

use super::*;
use crate::protocol::commands::{Evaluate, RemoteObject};

impl JugglerPage {
    /// Returns a usable execution context for `frame` (the main frame when
    /// `None`).
    pub(super) async fn execution_context(&self, frame: Option<&str>) -> Result<String> {
        let Some(frame) = frame else {
            self.wait_until(
                || self.current_context().is_some(),
                Duration::from_secs(10),
                "execution context",
            )
            .await?;
            return self
                .current_context()
                .ok_or_else(|| JugglerError::Protocol("no execution context".into()));
        };
        self.wait_until(
            || !self.has_frame(frame) || self.frame_context(frame).is_some(),
            Duration::from_secs(10),
            "frame execution context",
        )
        .await?;
        self.frame_context(frame)
            .filter(|_| self.has_frame(frame))
            .ok_or_else(|| JugglerError::Protocol(format!("frame '{frame}' was detached")))
    }

    /// Newest execution context of `frame`.
    pub(super) fn frame_context(&self, frame: &str) -> Option<String> {
        self.state
            .contexts
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(_, owner)| owner == frame)
            .map(|(id, _)| id.clone())
    }

    /// The frame id that `frame` designates (`None` = main frame).
    pub(super) fn resolve_frame(&self, frame: Option<&str>) -> Result<String> {
        match frame {
            Some(frame) => Ok(frame.to_string()),
            None => self
                .main_frame_id()
                .ok_or_else(|| JugglerError::Protocol("no main frame".into())),
        }
    }

    pub(super) fn current_context(&self) -> Option<String> {
        let contexts = self.state.contexts.lock().unwrap();
        if let Some(main) = self.main_frame_id() {
            if let Some((id, _)) = contexts.iter().rev().find(|(_, frame)| frame == &main) {
                return Some(id.clone());
            }
        }
        contexts.last().map(|(id, _)| id.clone())
    }

    /// Evaluates a JS expression (by value) in the main-frame context.
    pub async fn evaluate(&self, expression: &str) -> Result<Value> {
        self.evaluate_with_timeout(expression, DEFAULT_COMMAND_TIMEOUT)
            .await
    }

    /// [`JugglerPage::evaluate`] with a custom timeout.
    pub async fn evaluate_with_timeout(
        &self,
        expression: &str,
        timeout: Duration,
    ) -> Result<Value> {
        self.evaluate_in(None, expression, timeout).await
    }

    /// Evaluates by value in `frame` (the main frame when `None`).
    #[tracing::instrument(level = "trace", parent = &self.span, skip(self, expression))]
    pub(crate) async fn evaluate_in(
        &self,
        frame: Option<&str>,
        expression: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let context = self.execution_context(frame).await?;
        let evaluate = |context: &str| Evaluate {
            execution_context_id: context.to_string(),
            expression: expression.to_string(),
            return_by_value: true,
        };
        let result = self
            .connection
            .call(Some(&self.session_id), &evaluate(&context), timeout)
            .await;
        let result = match result {
            Ok(result) => result,
            Err(error) if error.is_stale_context() => {
                // Stale context (a navigation raced the evaluate): drop it
                // from the state, pump events and retry once against
                // whichever context comes next.
                self.state
                    .contexts
                    .lock()
                    .unwrap()
                    .retain(|(id, _)| id != &context);
                self.pump(Duration::from_millis(300)).await;
                let fresh = match self.execution_context(frame).await {
                    Ok(fresh) => fresh,
                    Err(_) => return Err(error),
                };
                if fresh == context {
                    // Nothing new arrived; report the original failure.
                    return Err(error);
                }
                self.connection
                    .call(Some(&self.session_id), &evaluate(&fresh), timeout)
                    .await?
            }
            Err(e) => return Err(e),
        };

        if let Some(details) = result.exception_details {
            return Err(JugglerError::from_exception(details));
        }
        let remote = result
            .result
            .ok_or_else(|| JugglerError::Protocol("Runtime.evaluate: missing result".into()))?;
        if let Some(unserializable) = remote.unserializable_value {
            return Ok(Value::String(unserializable));
        }
        Ok(remote.value.unwrap_or(Value::Null))
    }

    /// The fully-rendered HTML of the page.
    pub async fn content(&self) -> Result<String> {
        let html = self.evaluate("document.documentElement.outerHTML").await?;
        html.as_str().map(str::to_string).ok_or_else(|| {
            JugglerError::Protocol("document.outerHTML did not return a string".into())
        })
    }

    /// Adds an init script evaluated before any page script.
    pub async fn add_init_script(&self, script: &str) -> Result<()> {
        self.connection
            .call(
                Some(&self.session_id),
                &crate::protocol::commands::SetInitScripts {
                    scripts: vec![crate::protocol::commands::InitScript {
                        script: script.to_string(),
                        world_name: None,
                    }],
                },
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Evaluates an expression keeping the result as a remote object
    /// (`returnByValue: false`); returns the raw protocol result.
    pub(crate) async fn evaluate_remote_object(&self, expression: &str) -> Result<RemoteObject> {
        self.evaluate_remote_object_in(None, expression).await
    }

    /// [`JugglerPage::evaluate_remote_object`] in `frame`.
    pub(crate) async fn evaluate_remote_object_in(
        &self,
        frame: Option<&str>,
        expression: &str,
    ) -> Result<RemoteObject> {
        let context = self.execution_context(frame).await?;
        let result = self
            .connection
            .call(
                Some(&self.session_id),
                &Evaluate {
                    execution_context_id: context,
                    expression: expression.to_string(),
                    return_by_value: false,
                },
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        if let Some(details) = result.exception_details {
            return Err(JugglerError::from_exception(details));
        }
        Ok(result.result.unwrap_or_default())
    }

    /// Subscribes to console messages (`Runtime.console`).
    ///
    /// Messages are delivered as they arrive, whether or not a page
    /// command is running.
    pub fn console_messages(&self) -> crate::console::ConsoleEvents {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.state.console_broadcast.lock().unwrap().push(tx);
        crate::console::ConsoleEvents::new(rx)
    }

    /// Exposes `window.<name>` in every execution context
    /// (`Page.addBinding`).
    ///
    /// When the page calls it, a [`crate::binding::BindingCall`] surfaces
    /// on [`JugglerPage::binding_calls`] — the payload is the **first
    /// argument** the page passed. The function returns nothing to the
    /// page; wrap it yourself with
    /// [`JugglerPage::add_binding_with_script`] if the page needs a
    /// promise-based API.
    pub async fn add_binding(&self, name: &str) -> Result<()> {
        self.add_binding_inner(None, name, "").await
    }

    /// [`JugglerPage::add_binding`] with an optional world and a setup
    /// script evaluated in every new execution context (e.g. to replace
    /// the one-shot native function with a promise-based wrapper).
    pub async fn add_binding_with_script(
        &self,
        world_name: Option<&str>,
        name: &str,
        script: &str,
    ) -> Result<()> {
        self.add_binding_inner(world_name, name, script).await
    }

    pub(super) async fn add_binding_inner(
        &self,
        world_name: Option<&str>,
        name: &str,
        script: &str,
    ) -> Result<()> {
        self.connection
            .call(
                Some(&self.session_id),
                &crate::binding::add_binding(world_name, name, script),
                DEFAULT_COMMAND_TIMEOUT,
            )
            .await?;
        Ok(())
    }

    /// Subscribes to binding invocations (`Page.bindingCalled`).
    pub fn binding_calls(&self) -> crate::binding::BindingCalls {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        self.state.binding_broadcast.lock().unwrap().push(tx);
        crate::binding::BindingCalls::new(rx)
    }
}
