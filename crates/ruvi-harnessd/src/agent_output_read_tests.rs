//! Tests for the `output_read` tool's arguments and rendering.

use collective::compact::outputs::{MAX_READ_LINES, OutputStore};
use serde_json::{Value, json};

use super::*;

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

fn numbered(lines: usize) -> String {
    (1..=lines)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The definition is what agents see in `tools/list`: its name and the one
/// required argument must match what `call` reads.
#[test]
fn definition_names_the_tool_and_its_handle() {
    let def = definition();
    assert_eq!(def["name"], TOOL_OUTPUT_READ);
    assert_eq!(def["inputSchema"]["required"], json!(["handle"]));
}

/// A page that stops before the end says where the next page starts, so the
/// agent can continue without counting lines itself.
#[test]
fn a_partial_page_names_the_next_offset() {
    let mut store = OutputStore::default();
    let handle = store.insert(&numbered(MAX_READ_LINES + 5));
    let result = call(
        &store,
        &json!({ "handle": handle, "offset": 3, "limit": 2 }),
    );
    assert_eq!(
        text(&result),
        format!(
            "line 3\nline 4\n[lines 3-4 of {}; next offset 5]",
            MAX_READ_LINES + 5
        )
    );
    assert!(result.get("isError").is_none());
}

/// Reading past the end is not an error: it says how long the output is.
#[test]
fn reading_past_the_end_reports_the_length() {
    let mut store = OutputStore::default();
    let handle = store.insert("only");
    let result = call(&store, &json!({ "handle": handle, "offset": 9 }));
    assert_eq!(text(&result), "[no lines here; the output has 1 lines]");
}

/// Wrong arguments and unknown handles come back as tool errors the agent
/// reads, never as a crash or a protocol error.
#[test]
fn bad_arguments_are_tool_errors() {
    let mut store = OutputStore::default();
    let handle = store.insert("x");
    for args in [
        json!({}),
        json!({ "handle": 7 }),
        json!({ "handle": handle, "offset": 0 }),
        json!({ "handle": handle, "limit": -1 }),
        json!({ "handle": handle, "limit": "5" }),
        json!({ "handle": "out-99" }),
    ] {
        assert_eq!(call(&store, &args)["isError"], true, "{args}");
    }
}

/// An output cut at the store limit says so, so the agent never mistakes a
/// cut output for a complete one.
#[test]
fn a_cut_output_says_so() {
    let mut store = OutputStore::default();
    let big = "z".repeat(collective::compact::outputs::MAX_OUTPUT_BYTES + 3);
    let handle = store.insert(&big);
    let result = call(&store, &json!({ "handle": handle, "limit": 1 }));
    assert!(
        text(&result).ends_with("[the last 3 bytes of this output were not kept]"),
        "{}",
        &text(&result)[text(&result).len() - 80..]
    );
}
