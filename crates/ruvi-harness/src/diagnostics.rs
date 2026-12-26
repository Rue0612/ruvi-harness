//! Reads Ruvi's diagnostics (`editor/diagnostics`, the `editor-read` grant)
//! to send with a prompt (`docs/cartography-design.md` §3).
//!
//! The harness runs no language server: what Ruvi's own LSP reports for the
//! open buffers goes with each `agent/prompt` as `diagnostics`, and the
//! daemon keeps the part inside the agent's worktree for its
//! `lsp_diagnostics` tool. Without an answer the prompt carries none, and
//! the tool says so.

use ruvi_plugin_sdk::protocol::{EditorDiagnosticsParams, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::Value;

/// The key of the diagnostics in the `agent/prompt` params.
pub const PROMPT_KEY: &str = "diagnostics";

/// Every buffer's diagnostics, or `None` when Ruvi refuses or is gone.
pub async fn fetch(host: &Host) -> Option<Value> {
    match host
        .request::<_, Value>(
            methods::EDITOR_DIAGNOSTICS,
            &EditorDiagnosticsParams::default(),
        )
        .await
    {
        Ok(answer) => entries(answer),
        Err(err) => {
            eprintln!(
                "ruvi-harness: cannot read the editor's diagnostics: {}",
                err.message
            );
            None
        }
    }
}

/// The `diagnostics` array of an `editor/diagnostics` answer.
#[must_use]
pub fn entries(mut answer: Value) -> Option<Value> {
    answer
        .get_mut(PROMPT_KEY)
        .map(Value::take)
        .filter(Value::is_array)
}

/// Adds `diagnostics` to the `agent/prompt` params, when there are any.
pub fn attach(params: &mut Value, diagnostics: Option<Value>) {
    if let (Some(diagnostics), Some(params)) = (diagnostics, params.as_object_mut()) {
        params.insert(PROMPT_KEY.to_owned(), diagnostics);
    }
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
