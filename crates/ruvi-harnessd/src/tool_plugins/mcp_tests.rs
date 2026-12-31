//! Tests for what the harness takes from a tool's program.

use super::*;

const PNG_DATA: &str = "iVBORw0KGgoAAAA=";

fn answer(result: &Value) -> Result<Option<ToolAnswer>, String> {
    answer_in(
        &json!({ "jsonrpc": "2.0", "id": 7, "result": result }).to_string(),
        7,
    )
}

#[test]
fn a_call_says_all_that_a_program_must_know() {
    let line = call_line(7, "probe", &json!({ "text": "a\nb" }));
    assert_eq!(line.matches('\n').count(), 1);
    let message: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(message["method"], "tools/call");
    assert_eq!(message["params"]["arguments"]["text"], "a\nb");
    let meta = &message["params"]["_meta"];
    assert_eq!(
        meta["io.modelcontextprotocol/protocolVersion"],
        PROTOCOL_VERSION
    );
    assert_eq!(
        meta["io.modelcontextprotocol/clientCapabilities"],
        json!({})
    );
}

#[test]
fn texts_and_images_are_passed_on() {
    let content = json!([
        { "type": "text", "text": "one" },
        { "type": "image", "mimeType": "image/png", "data": PNG_DATA },
        { "type": "text", "text": "two\u{1b}[2J", "_meta": { "x": 1 } },
    ]);
    let result = json!({ "resultType": "complete", "content": content, "isError": true });
    let expected = ToolAnswer {
        text: "one\ntwo\\u001b[2J".to_owned(),
        images: vec![PNG_DATA.to_owned()],
        failed: true,
        to_draw: None,
    };
    assert_eq!(answer(&result), Ok(Some(expected)));
}

#[test]
fn a_tool_can_ask_for_one_picture() {
    let ask = |uri: &str| json!({ "type": "resource", "resource": { "uri": uri, "text": "x" } });
    let content = json!([{ "type": "text", "text": "one" }, ask(PICTURE_URI)]);
    let given = answer(&json!({ "content": content })).unwrap().unwrap();
    assert_eq!(given.to_draw.as_deref(), Some("x"));
    assert_eq!(given.text, "one");
    for content in [
        json!([ask("file:///etc/passwd")]),
        json!([ask(PICTURE_URI), ask(PICTURE_URI)]),
        json!([{ "type": "resource", "resource": { "uri": PICTURE_URI, "blob": "eA==" } }]),
    ] {
        let refused = answer(&json!({ "content": content })).unwrap_err();
        assert!(refused.contains("something else"), "{refused}");
    }
}

#[test]
fn what_is_no_answer_to_this_call_is_skipped() {
    let ask = json!({ "jsonrpc": "2.0", "id": 7, "method": "sampling/createMessage" });
    let other = json!({ "jsonrpc": "2.0", "id": 6, "result": { "content": [] } });
    for message in [ask, other, json!({ "method": "notifications/progress" })] {
        assert_eq!(answer_in(&message.to_string(), 7), Ok(None));
    }
}

#[test]
fn any_other_answer_is_refused() {
    let file = json!({ "type": "resource_link", "uri": "file:///etc/passwd" });
    let jpeg = json!({ "type": "image", "mimeType": "image/jpeg", "data": PNG_DATA });
    let fake = json!({ "type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo\"" });
    for block in [file, jpeg, fake] {
        assert!(answer(&json!({ "content": [block] })).is_err(), "{block}");
    }
    assert!(answer(&json!({ "resultType": "input_required", "content": [] })).is_err());
    assert!(answer(&json!({})).is_err());
    assert!(answer_in("a log line", 7).is_err());
    assert!(answer_in(r#"{"id":7}"#, 7).is_err());
}

#[test]
fn a_protocol_error_is_a_failed_call() {
    let long = "x".repeat(2 * MAX_ERROR_CHARS);
    let error = json!({ "id": 7, "error": { "code": -32602, "message": long } });
    let answer = answer_in(&error.to_string(), 7).unwrap().unwrap();
    assert!(answer.failed && answer.text.len() < MAX_ERROR_CHARS + 50);
}
