//! How the tools an agent calls answer: a compact text, and a handle to the
//! full one for `output_read`.

use std::sync::PoisonError;

use collective::compact::outputs::{MAX_READ_BYTES, MAX_READ_LINES};
use serde_json::{Value, json};

use super::{AgentCapsuleTools, FULL_OUTPUT_PREFIX, JSONRPC_VERSION};
use crate::agent_diagnostics::DiagnosticsAnswer;
use crate::agent_output_read::{self, tool_error, tool_text};
use crate::agent_zone_c::{EXIT_CODE_META, ShellAnswer};
use crate::tool_plugins::mcp::{PNG, ToolAnswer};

impl AgentCapsuleTools {
    /// A console tool's answer: the compact text and a handle to the full
    /// output, or its refusal line.
    pub(super) fn shell_result(&self, result: Result<ShellAnswer, String>) -> Value {
        match result {
            Ok(answer) => {
                let handle = self.store_output(&answer.full);
                let mut result =
                    tool_text(&format!("{}\n{FULL_OUTPUT_PREFIX}{handle}", answer.compact));
                result["_meta"] = json!({ EXIT_CODE_META: answer.exit_code });
                result
            }
            Err(line) => tool_error(&line),
        }
    }

    /// `lsp_diagnostics`' answer: the compact list, with a handle to the full
    /// one when the compact list leaves some out.
    pub(super) fn diagnostics_result(&self, result: Result<DiagnosticsAnswer, String>) -> Value {
        match result {
            Ok(DiagnosticsAnswer {
                compact,
                full: Some(full),
            }) => {
                let handle = self.store_output(&full);
                tool_text(&format!("{compact}\n{FULL_OUTPUT_PREFIX}{handle}"))
            }
            Ok(DiagnosticsAnswer {
                compact,
                full: None,
            }) => tool_text(&compact),
            Err(line) => tool_error(&line),
        }
    }

    /// An added tool's answer: its text as [`Self::paged_result`] gives it, and
    /// its images.
    pub(super) fn plugin_result(&self, result: Result<ToolAnswer, String>) -> Value {
        let ToolAnswer {
            text,
            images,
            failed,
            to_draw: _,
        } = match result {
            Ok(answer) => answer,
            Err(line) => return tool_error(&line),
        };
        let mut result = self.paged_result(Ok(text));
        if let Some(content) = result["content"].as_array_mut() {
            content.extend(
                images
                    .into_iter()
                    .map(|data| json!({ "type": "image", "mimeType": PNG, "data": data })),
            );
        }
        if failed {
            result["isError"] = json!(true);
        }
        result
    }

    /// The answer of `chat_read`, `find_uses`, `list_files` or `search_text`: the whole
    /// text, or its first page with a handle to the rest.
    pub(super) fn paged_result(&self, result: Result<String, String>) -> Value {
        let text = match result {
            Ok(text) => text,
            Err(line) => return tool_error(&line),
        };
        if text.len() <= MAX_READ_BYTES && text.lines().count() <= MAX_READ_LINES {
            return tool_text(&text);
        }
        let handle = self.store_output(&text);
        let outputs = self.outputs.lock().unwrap_or_else(PoisonError::into_inner);
        let page = agent_output_read::first_page(&outputs, &handle);
        tool_text(&format!("{page}\n{FULL_OUTPUT_PREFIX}{handle}"))
    }
}

pub(super) fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": id,
        "error": { "code": code, "message": message }
    })
}
