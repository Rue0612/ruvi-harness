//! The `output_read` tool: pages through a full command output that a shim
//! answered with only its compact rendering (command shims design §2.2).
//!
//! The store behind it belongs to one agent and is reached only through that
//! agent's own MCP socket, so a handle names an output of the caller's own.

use collective::compact::outputs::{LineRange, MAX_READ_LINES, OutputSlice, OutputStore};
use serde_json::{Value, json};

/// Tool name: read part of a stored command output by its handle.
pub const TOOL_OUTPUT_READ: &str = "output_read";

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_OUTPUT_READ,
        "description": format!(
            "Read the full output of a command whose compact result named a handle. \
             Lines are numbered from 1; at most {MAX_READ_LINES} lines per call."
        ),
        "inputSchema": {
            "type": "object",
            "required": ["handle"],
            "properties": {
                "handle": { "type": "string" },
                "offset": { "type": "integer", "minimum": 1 },
                "limit": { "type": "integer", "minimum": 1 }
            }
        }
    })
}

/// Runs the tool on `arguments` against `store`; the answer is an MCP tool
/// result, with `isError` set when the handle or the arguments are wrong so
/// the agent reads the reason instead of a protocol error.
#[must_use]
pub fn call(store: &OutputStore, arguments: &Value) -> Value {
    let Some(handle) = arguments.get("handle").and_then(Value::as_str) else {
        return tool_error(&format!("{TOOL_OUTPUT_READ} requires string `handle`"));
    };
    let range = match line_range(arguments) {
        Ok(range) => range,
        Err(text) => return tool_error(&text),
    };
    match store.read(handle, range) {
        Ok(slice) => tool_text(&render(&slice)),
        Err(err) => tool_error(&err.to_string()),
    }
}

/// The first page of the output behind `handle`, as the tool shows it.
pub(crate) fn first_page(store: &OutputStore, handle: &str) -> String {
    store
        .read(handle, LineRange::default())
        .map_or_else(|err| err.to_string(), |slice| render(&slice))
}

/// `offset` and `limit` from the arguments, defaulting to the first page.
fn line_range(arguments: &Value) -> Result<LineRange, String> {
    let mut range = LineRange::default();
    for (key, slot) in [("offset", &mut range.offset), ("limit", &mut range.limit)] {
        match arguments.get(key) {
            None | Some(Value::Null) => {}
            Some(value) => {
                *slot = value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("`{key}` must be a positive integer"))?;
            }
        }
    }
    Ok(range)
}

/// The slice's text followed by one line saying where it sits in the output.
fn render(slice: &OutputSlice) -> String {
    let position = if slice.last_line == 0 {
        format!(
            "[no lines here; the output has {} lines]",
            slice.total_lines
        )
    } else if slice.last_line < slice.total_lines {
        format!(
            "[lines {}-{} of {}; next offset {}]",
            slice.first_line,
            slice.last_line,
            slice.total_lines,
            slice.last_line + 1
        )
    } else {
        format!(
            "[lines {}-{} of {}]",
            slice.first_line, slice.last_line, slice.total_lines
        )
    };
    let cut = if slice.cut_bytes > 0 {
        format!(
            "\n[the last {} bytes of this output were not kept]",
            slice.cut_bytes
        )
    } else {
        String::new()
    };
    let separator = if slice.text.is_empty() { "" } else { "\n" };
    format!("{}{separator}{position}{cut}", slice.text)
}

/// An MCP tool result holding `text`.
pub(crate) fn tool_text(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

/// An MCP tool result reporting `text` as the tool's error.
pub(crate) fn tool_error(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

#[cfg(test)]
#[path = "agent_output_read_tests.rs"]
mod tests;
