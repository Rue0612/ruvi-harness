//! Tests for the request rules of credential hosts (harness ADR 0014).

use serde_json::{Value, json};

use crate::canary::{CanaryRegistry, ScanVerdict, SecretScanner};

use super::*;

const MESSAGES: &str = "/v1/messages";

fn json_headers() -> Vec<(String, String)> {
    vec![("Content-Type".to_owned(), "application/json".to_owned())]
}

fn post(path: &str, body: &Value) -> Result<(), RequestRuleError> {
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    check_request(
        "POST",
        path,
        &json_headers(),
        body.to_string().as_bytes(),
        &scanner,
    )
}

fn post_raw(headers: &[(&str, &str)], body: &[u8]) -> Result<(), RequestRuleError> {
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    let headers: Vec<_> = headers
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    check_request("POST", MESSAGES, &headers, body, &scanner)
}

fn message_with(block: &Value) -> Value {
    json!({ "model": "m", "messages": [{ "role": "user", "content": [block] }] })
}

/// A request shaped like the ones Claude Code documents for gateways.
fn agent_turn() -> Value {
    json!({
        "model": "claude-opus-5-6",
        "max_tokens": 32000,
        "stream": true,
        "thinking": { "type": "adaptive" },
        "metadata": { "user_id": "{\"session_id\":\"s\"}" },
        "context_management": { "edits": [{ "type": "clear_thinking_20251015" }] },
        "output_config": {
            "effort": "medium",
            "format": {
                "type": "json_schema",
                "schema": { "type": "object", "properties": { "type": { "const": "url" } } }
            }
        },
        "mcp_servers": [],
        "container": null,
        "system": [{ "type": "text", "text": "s", "cache_control": { "type": "ephemeral" } }],
        "tools": [
            {
                "name": "fetch",
                "defer_loading": true,
                "input_schema": {
                    "type": "object",
                    "properties": { "mcp_servers": { "type": "array" }, "tools": { "type": "x" } }
                }
            },
            { "type": "custom", "name": "read", "input_schema": { "type": "object" } },
            { "type": "tool_search_tool_regex_20251119", "name": "tool_search_tool_regex" },
            { "type": "advisor_20260301", "name": "advisor", "model": "claude-opus-5-6" }
        ],
        "messages": [
            { "role": "user", "content": "read https://example.com and mcp_servers" },
            { "role": "assistant", "content": [{
                "type": "tool_use", "id": "t", "name": "fetch",
                "input": { "source": { "type": "url", "url": "https://example.com" } }
            }] },
            { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "t", "content": [
                    { "type": "tool_reference", "tool_name": "read" },
                    { "type": "image", "source": {
                        "type": "base64", "media_type": "image/png", "data": "AA==" } }
                ] },
                { "type": "document", "source": {
                    "type": "text", "media_type": "text/plain", "data": "d" } }
            ] },
            { "role": "system", "content": [{
                "type": "tool_removal", "tool": { "type": "tool_reference", "name": "read" }
            }] }
        ]
    })
}

#[test]
fn the_conversation_token_count_and_model_requests_pass() {
    for path in [
        MESSAGES,
        "/v1/messages?beta=true",
        "/v1/messages/count_tokens",
        "/v1/messages/count_tokens?beta=true",
    ] {
        assert_eq!(post(path, &agent_turn()), Ok(()), "{path}");
    }
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    for path in [
        "/v1/models",
        "/v1/models?limit=1000",
        "/v1/models/claude-opus-5-6",
    ] {
        assert_eq!(
            check_request("GET", path, &[], b"", &scanner),
            Ok(()),
            "{path}"
        );
    }
}

#[test]
fn any_other_method_or_path_is_refused() {
    let reg = CanaryRegistry::new();
    let scanner = SecretScanner::new(&reg);
    for (method, path) in [
        ("GET", MESSAGES),
        ("PUT", MESSAGES),
        ("POST", "/"),
        ("POST", "/v1/files"),
        ("GET", "/v1/files"),
        ("POST", "/v1/messages/batches"),
        ("POST", "/v1/messages/"),
        ("POST", "//v1/messages"),
        ("POST", "/v1/messages/../files"),
        ("POST", "/v1/%6dessages"),
        ("POST", "/v1/messages#/v1/files"),
        ("POST", "/v1/messages?beta=true&x=1"),
        ("POST", "/v1/models"),
        ("DELETE", "/v1/models/m"),
        ("GET", "/v1/models/"),
        ("GET", "/v1/models/.."),
        ("GET", "/v1/models/../files"),
        ("GET", "/v1/models/%2e%2e"),
        ("GET", "/v1/models?limit=1#/v1/files"),
    ] {
        let body = if method == "GET" { &b""[..] } else { b"{}" };
        let checked = check_request(method, path, &json_headers(), body, &scanner);
        assert!(checked.is_err(), "{method} {path}");
    }
    assert!(check_request("GET", "/v1/models", &[], b"{}", &scanner).is_err());
}

#[test]
fn tools_that_run_on_the_server_are_refused() {
    for kind in [
        "web_search_20250305",
        "web_search_20260318",
        "web_fetch_20260318",
        "code_execution_20260521",
        "mcp_toolset",
        "a_type_nobody_knows",
    ] {
        let tool = json!({ "type": kind, "name": "t" });
        assert!(
            post(MESSAGES, &json!({ "tools": [tool] })).is_err(),
            "{kind}"
        );
        let inline = message_with(&json!({
            "type": "tool_addition",
            "tool": { "type": "tool_definition", "definition": tool }
        }));
        assert!(post(MESSAGES, &inline).is_err(), "inline {kind}");
        let nested = json!({ "fallbacks": [{ "model": "m", "tools": [tool] }] });
        assert!(post(MESSAGES, &nested).is_err(), "nested {kind}");
    }
    assert!(post(MESSAGES, &json!({ "tools": [{ "type": 7, "name": "t" }] })).is_err());
}

#[test]
fn an_inline_custom_tool_passes() {
    let inline = message_with(&json!({
        "type": "tool_addition",
        "tool": { "type": "tool_definition", "definition": {
            "name": "q", "input_schema": { "type": "object" } } }
    }));
    assert_eq!(post(MESSAGES, &inline), Ok(()));
}

#[test]
fn remote_servers_and_containers_are_refused() {
    let server = json!({ "mcp_servers": [{ "type": "url", "url": "https://x.example" }] });
    assert!(post(MESSAGES, &server).is_err());
    assert!(post(MESSAGES, &json!({ "mcp_servers": { "a": 1 } })).is_err());
    assert!(post(MESSAGES, &json!({ "container": "container_1" })).is_err());
    assert!(post(MESSAGES, &json!({ "container": { "skills": [] } })).is_err());
}

#[test]
fn content_by_link_or_stored_file_is_refused_at_any_depth() {
    let by_url = json!({ "type": "url", "url": "https://x.example/?q=1" });
    let by_file = json!({ "type": "file", "file_id": "file_1" });
    for source in [by_url, by_file] {
        let image = json!({ "type": "image", "source": source });
        assert!(post(MESSAGES, &message_with(&image)).is_err());
        let result = json!({ "type": "tool_result", "tool_use_id": "t", "content": [image] });
        assert!(post(MESSAGES, &message_with(&result)).is_err());
        assert!(post("/v1/messages/count_tokens", &message_with(&image)).is_err());
    }
    let upload = json!({ "type": "container_upload", "file_id": "file_1" });
    assert!(post(MESSAGES, &message_with(&upload)).is_err());
}

#[test]
fn a_body_the_server_could_read_differently_is_refused() {
    let json_type = ("content-type", "application/json");
    let ok = br#"{"tools":[]}"#;
    assert_eq!(post_raw(&[json_type], ok), Ok(()));
    assert_eq!(
        post_raw(&[("content-type", "application/json; charset=UTF-8")], ok),
        Ok(())
    );

    for body in [
        &br#"{"tools":[],"tools":[{"type":"mcp_toolset"}]}"#[..],
        br#"{"container":"c","container":null}"#,
        br#"{"container":"c","cont\u0061iner":null}"#,
        br#"{} {"container":"c"}"#,
        b"hello",
        b"[]",
        b"",
        b"\xff\xfe{}",
    ] {
        assert!(post_raw(&[json_type], body).is_err(), "{body:?}");
    }
    for headers in [
        &[][..],
        &[("content-type", "text/plain")],
        &[("content-type", "application/json; charset=utf-7")],
        &[json_type, ("content-type", "multipart/form-data")],
        &[json_type, ("Content-Encoding", "deflate")],
    ] {
        assert!(post_raw(headers, ok).is_err(), "{headers:?}");
    }
}

#[test]
fn escaped_names_are_compared_after_decoding() {
    let body = br#"{"cont\u0061iner":"c"}"#;
    assert!(post_raw(&[("content-type", "application/json")], body).is_err());
}

#[test]
fn nesting_past_the_parser_limit_is_refused() {
    let depth = 10_000;
    let body = format!("{{\"a\":{}{}}}", "[".repeat(depth), "]".repeat(depth));
    assert!(post_raw(&[("content-type", "application/json")], body.as_bytes()).is_err());
}

#[test]
fn a_refusal_says_why() {
    let tool = json!({ "tools": [{ "type": "web_fetch_20260318", "name": "web_fetch" }] });
    assert_eq!(
        post(MESSAGES, &tool),
        Err(RequestRuleError::Refused(
            "tools that run on the server are not allowed"
        ))
    );
    assert_eq!(
        post(MESSAGES, &json!({ "container": "c" })),
        Err(RequestRuleError::Refused(
            "remote MCP servers and server containers are not allowed"
        ))
    );
}

#[test]
fn decoded_json_keys_values_and_opaque_fields_are_scanned_for_leaks() {
    let mut reg = CanaryRegistry::new();
    let canary = "RUVI_CANARY_0123456789abcdef0123456789abcdef";
    reg.register_canary(canary);
    reg.register_secret("TEST_SECRET_MARKER_VALUE_12345");
    let scanner = SecretScanner::new(&reg);
    let headers = json_headers();

    // Escaped canary in message content.
    let body = br#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":"\u0052UVI_CANARY_0123456789abcdef0123456789abcdef"}]}"#;
    assert_eq!(
        check_request("POST", MESSAGES, &headers, body, &scanner),
        Err(RequestRuleError::SecretLeak(ScanVerdict::CanaryTriggered {
            token: canary.to_owned()
        }))
    );

    // Escaped secret inside OPAQUE_FIELDS (`input`, `input_schema`, `schema`, `input_examples`).
    for opaque in [
        br#"{"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"t","name":"f","input":{"arg":"\u0054EST_SECRET_MARKER_VALUE_12345"}}]}]}"#.as_slice(),
        br#"{"tools":[{"name":"f","input_schema":{"\u0054EST_SECRET_MARKER_VALUE_12345":{"type":"string"}}}]}"#.as_slice(),
        br#"{"output_config":{"format":{"type":"json_schema","schema":{"properties":{"k":{"const":"\u0054EST_SECRET_MARKER_VALUE_12345"}}}}}}"#.as_slice(),
        br#"{"tools":[{"name":"f","input_examples":[{"v":"\u0054EST_SECRET_MARKER_VALUE_12345"}]}]}"#.as_slice(),
    ] {
        assert_eq!(
            check_request("POST", MESSAGES, &headers, opaque, &scanner),
            Err(RequestRuleError::SecretLeak(ScanVerdict::RegisteredSecret))
        );
    }

    // Escaped secret in a JSON object key.
    let key_body = br#"{"\u0052UVI_CANARY_0123456789abcdef0123456789abcdef":"v"}"#;
    assert_eq!(
        check_request("POST", MESSAGES, &headers, key_body, &scanner),
        Err(RequestRuleError::SecretLeak(ScanVerdict::CanaryTriggered {
            token: canary.to_owned()
        }))
    );
}
