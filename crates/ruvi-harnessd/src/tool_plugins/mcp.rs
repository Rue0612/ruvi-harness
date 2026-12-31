//! What the harness and a tool's program say to each other: MCP over stdio,
//! one JSON message on each line.
//!
//! It is the revision without a handshake: each request says all that the
//! program must know. Only `tools/call` is used. The program's own list of
//! tools is never asked for (decision `0114`).

use ruvi_harness_sandbox::mcp_bridge::MAX_MCP_MESSAGE_BYTES;
use serde_json::{Value, json};

use crate::agent_mcp_service::TOOLS_CALL;
use crate::hidden_chars::show_hidden_lines;

/// Revision of MCP that a tool must speak.
pub const PROTOCOL_VERSION: &str = "2026-07-28";
/// Room that the agent's answer needs besides what the program said.
const ENVELOPE_LEN: usize = 16 * 1024;
/// Longest line read of a program, so its answer fits in the agent's.
pub const MAX_LINE_LEN: usize = MAX_MCP_MESSAGE_BYTES - ENVELOPE_LEN;
/// Most characters shown of a program's own error.
const MAX_ERROR_CHARS: usize = 500;
/// The one kind of image that is passed on.
pub const PNG: &str = "image/png";
/// How a PNG file starts, in base64.
const PNG_START: &str = "iVBORw0KGgo";
/// Names the content block with what the tool wants drawn (decision `0120`).
pub const PICTURE_URI: &str = "ruvi-harness:picture";
/// `resultType` of an answer that is not a question back.
const COMPLETE: &str = "complete";

/// Why an answer is refused.
const NOT_FOR_AGENTS: &str = "its answer has something else than text and PNG images";

/// What a tool answered, with nothing but what the agent may get.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolAnswer {
    /// Its texts, one after the other.
    pub text: String,
    /// Its PNG images, in base64.
    pub images: Vec<String>,
    /// What the tool's own program is to draw, in a sandbox for that alone.
    pub to_draw: Option<String>,
    /// The tool says that the call failed.
    pub failed: bool,
}

/// The line that calls `tool`.
#[must_use]
pub fn call_line(id: u64, tool: &str, arguments: &Value) -> String {
    let message = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": TOOLS_CALL,
        "params": {
            "name": tool,
            "arguments": arguments,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": PROTOCOL_VERSION,
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {
                    "name": env!("CARGO_PKG_NAME"),
                    "version": env!("CARGO_PKG_VERSION"),
                },
            },
        },
    });
    format!("{message}\n")
}

/// The answer to call `id` in `line`, or `None` when it is something else
/// that a program may say, such as a notification.
///
/// # Errors
/// The line is no message, or the answer can't be used.
pub fn answer_in(line: &str, id: u64) -> Result<Option<ToolAnswer>, String> {
    let message: Value =
        serde_json::from_str(line).map_err(|_| "it said something else than MCP")?;
    if message.get("method").is_some() || message.get("id") != Some(&json!(id)) {
        return Ok(None);
    }
    if let Some(error) = message.get("error") {
        let said = error.get("message").and_then(Value::as_str).unwrap_or("");
        let said: String = said.chars().take(MAX_ERROR_CHARS).collect();
        return Ok(Some(ToolAnswer {
            text: format!("the tool refused the call: {}", show_hidden_lines(&said)),
            failed: true,
            ..ToolAnswer::default()
        }));
    }
    let result = message.get("result").ok_or("its answer has no result")?;
    let kind = result.get("resultType").and_then(Value::as_str);
    if kind.is_some_and(|kind| kind != COMPLETE) {
        return Err("it asks for more than the harness gives".to_owned());
    }
    let content = result.get("content").and_then(Value::as_array);
    let content = content.ok_or("its answer has no content")?;
    let mut answer = ToolAnswer {
        failed: result.get("isError") == Some(&Value::Bool(true)),
        ..ToolAnswer::default()
    };
    let mut texts = Vec::new();
    for block in content {
        let field = |name| block.get(name).and_then(Value::as_str);
        match field("type") {
            Some("text") => texts.push(show_hidden_lines(field("text").unwrap_or(""))),
            Some("image") if field("mimeType") == Some(PNG) => {
                let data = field("data").filter(|data| is_png(data));
                answer
                    .images
                    .push(data.ok_or("its image is no PNG")?.to_owned());
            }
            Some("resource") if answer.to_draw.is_none() => {
                answer.to_draw = Some(to_draw(block).ok_or(NOT_FOR_AGENTS)?.to_owned());
            }
            _ => return Err(NOT_FOR_AGENTS.to_owned()),
        }
    }
    answer.text = texts.join("\n");
    Ok(Some(answer))
}

/// The text of a block that asks for a picture.
fn to_draw(block: &Value) -> Option<&str> {
    let resource = block.get("resource")?;
    let uri = resource.get("uri")?.as_str()?;
    (uri == PICTURE_URI).then_some(resource.get("text")?.as_str()?)
}

/// Whether `data` can be a PNG file in base64.
#[must_use]
pub fn is_png(data: &str) -> bool {
    let is_digit = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
    data.starts_with(PNG_START) && data.bytes().all(is_digit)
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
