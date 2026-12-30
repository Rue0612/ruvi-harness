//! What Ruvi knows that goes with a prompt, for the agent's tools.

use ruvi_harnessd::agent_help::PROMPT_KEY;
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

use crate::diagnostics;
use crate::help::HelpAccess;

/// The editor's diagnostics and Ruvi's documentation, as they are now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PromptContext {
    diagnostics: Option<Value>,
    help: Option<Value>,
}

impl PromptContext {
    /// Asks Ruvi for what the user allows.
    pub(crate) async fn fetch(host: &Host, help: &HelpAccess) -> Self {
        Self {
            diagnostics: diagnostics::fetch(host).await,
            help: help.fetch(host).await,
        }
    }

    /// Adds it to the `agent/prompt` params.
    pub(crate) fn attach(self, params: &mut Value) {
        diagnostics::attach(params, self.diagnostics);
        if let (Some(help), Some(params)) = (self.help, params.as_object_mut()) {
            params.insert(PROMPT_KEY.to_owned(), help);
        }
    }
}
