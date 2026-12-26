//! Multi-process integration tests for `AcpBackend`, `DriverBackend`, and
//! hardened `StdioJsonRpc` framing/timeout invariants (`harness = false` so
//! libtest stdout banners do not corrupt child stdio probes).

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::backend::acp::AcpBackend;
use ruvi_harnessd::backend::acp_wire::{
    AgentCapabilities, ContentBlock, ContentChunk, Cost, Implementation, InitializeResponse,
    NewSessionResponse, PromptRequest as AcpPromptRequest, PromptResponse, ProtocolVersion,
    RequestPermissionOutcome, RequestPermissionResponse, SessionId, SessionNotification,
    SessionUpdate, StopReason, ToolCall, ToolCallId, UsageUpdate,
};
use ruvi_harnessd::backend::driver::{DRIVER_PROTOCOL_VERSION, DriverBackend, methods};
use ruvi_harnessd::backend::stdio::{JSONRPC_VERSION, MAX_JSONRPC_LINE_BYTES};
use ruvi_harnessd::backend::{
    AgentBackend, AgentEvent, BackendError, BackendKind, PromptRequest, QuotaExhaustedEvent,
    SessionOpenRequest,
};
use serde_json::{Value, json};

const ROLE_ENV: &str = "RUVI_BACKEND_TEST_ROLE";

fn main() {
    if let Ok(role) = std::env::var(ROLE_ENV) {
        run_probe_role(&role);
        return;
    }
    test_acp_happy_path_and_fail_closed_permission();
    test_acp_maps_429_error_to_quota_exhausted();
    test_driver_protocol_fork_and_quota_exhausted();
    test_stdio_rejects_oversized_frame();
    test_stdio_times_out_on_hung_backend();
    test_stdio_rejects_batch_array();
    println!("backend_protocols: all 6 integration checks passed");
}

fn test_acp_happy_path_and_fail_closed_permission() {
    let mut backend = AcpBackend::new(
        "claude-acp",
        std::env::current_exe().expect("exe"),
        Vec::new(),
    )
    .with_env(vec![(OsString::from(ROLE_ENV), OsString::from("acp_ok"))]);

    let caps = backend.initialize().expect("acp initialize");
    assert_eq!(caps.kind, BackendKind::Acp);
    assert!(caps.supports_quota_signals);

    let session = backend
        .open_session(&SessionOpenRequest {
            task_id: "t-acp".to_owned(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            resume_session_id: None,
            capsule_context: Some("Goal: audit crate".to_owned()),
            mcp_servers: Vec::new(),
        })
        .expect("acp open_session");
    assert_eq!(session.session_id, "acp-sess-1");

    let report = backend
        .send_prompt(&PromptRequest {
            session_id: session.session_id.clone(),
            prompt: "Inspect lib.rs".to_owned(),
            mode: ExecutionMode::Plan,
        })
        .expect("acp send_prompt");
    assert_eq!(report.stop_reason.as_deref(), Some("end_turn"));
    assert!(report.quota_exhausted.is_none());
    assert!(matches!(
        report.events.first(),
        Some(AgentEvent::TextDelta { text }) if text == "working..."
    ));
    assert!(matches!(
        report.events.get(1),
        Some(AgentEvent::ToolCall { summary, .. }) if summary == "read lib.rs"
    ));
    // Cost only: `used` is what is in context, not what was consumed.
    assert_eq!(
        report.events.get(2),
        Some(&AgentEvent::Usage {
            input_tokens: None,
            output_tokens: None,
            cost_micros: Some(45_000),
        })
    );

    backend.cancel(&session.session_id).expect("acp cancel");
    backend.shutdown().expect("acp shutdown");
}

fn test_acp_maps_429_error_to_quota_exhausted() {
    let mut backend = AcpBackend::new(
        "claude-acp",
        std::env::current_exe().expect("exe"),
        Vec::new(),
    )
    .with_env(vec![(
        OsString::from(ROLE_ENV),
        OsString::from("acp_quota"),
    )]);

    backend.initialize().expect("acp init");
    let session = backend
        .open_session(&SessionOpenRequest {
            task_id: "t-q".to_owned(),
            cwd: PathBuf::from("/tmp"),
            model: None,
            resume_session_id: None,
            capsule_context: None,
            mcp_servers: Vec::new(),
        })
        .expect("acp session");
    let report = backend
        .send_prompt(&PromptRequest {
            session_id: session.session_id,
            prompt: "Continue".to_owned(),
            mode: ExecutionMode::Build,
        })
        .expect("429 should surface structured QuotaExhausted");
    let quota = report.quota_exhausted.expect("quota_exhausted present");
    assert_eq!(quota.http_status, Some(429));
    backend.shutdown().expect("shutdown");
}

fn test_driver_protocol_fork_and_quota_exhausted() {
    let mut backend = DriverBackend::new(
        "ruvi-claude",
        std::env::current_exe().expect("exe"),
        Vec::new(),
    )
    .with_env(vec![(
        OsString::from(ROLE_ENV),
        OsString::from("driver_ok"),
    )]);

    let caps = backend.initialize().expect("driver initialize");
    assert_eq!(caps.kind, BackendKind::Driver);
    assert!(caps.supports_fork);
    assert!(caps.supports_quota_signals);
    assert_eq!(caps.models.len(), 1);
    assert_eq!(caps.models[0].id, "claude-sonnet-4");

    let session = backend
        .open_session(&SessionOpenRequest {
            task_id: "t-drv".to_owned(),
            cwd: PathBuf::from("/tmp"),
            model: Some("claude-sonnet-4".to_owned()),
            resume_session_id: None,
            capsule_context: None,
            mcp_servers: Vec::new(),
        })
        .expect("driver open_session");
    assert_eq!(session.session_id, "drv-sess-1");

    let forked = backend
        .fork_session(&session.session_id, Some("alt"))
        .expect("driver fork_session");
    assert_eq!(forked.session_id, "drv-sess-1-alt");

    let report = backend
        .send_prompt(&PromptRequest {
            session_id: forked.session_id,
            prompt: "Run checks".to_owned(),
            mode: ExecutionMode::Build,
        })
        .expect("driver send_prompt");
    assert_eq!(report.events.len(), 3);
    let quota = report.quota_exhausted.expect("driver quota signal");
    assert_eq!(quota.retry_after_secs, Some(45));
    backend.shutdown().expect("driver shutdown");
}

fn test_stdio_rejects_oversized_frame() {
    let mut backend = DriverBackend::new(
        "oversized",
        std::env::current_exe().expect("exe"),
        Vec::new(),
    )
    .with_env(vec![(
        OsString::from(ROLE_ENV),
        OsString::from("oversized"),
    )]);
    let err = backend
        .initialize()
        .expect_err("oversized line must fail closed");
    assert!(
        matches!(
            err,
            BackendError::FrameTooLarge { limit } if limit == MAX_JSONRPC_LINE_BYTES
        ),
        "unexpected error: {err:?}"
    );
}

fn test_stdio_times_out_on_hung_backend() {
    let mut backend = DriverBackend::new("hung", std::env::current_exe().expect("exe"), Vec::new())
        .with_env(vec![(OsString::from(ROLE_ENV), OsString::from("hang"))])
        .with_timeout(Duration::from_millis(80));
    let err = backend.initialize().expect_err("hung RPC must time out");
    assert!(
        matches!(
            err,
            BackendError::Timeout { ref method } if method == methods::INITIALIZE
        ),
        "unexpected error: {err:?}"
    );
}

fn test_stdio_rejects_batch_array() {
    let mut backend =
        DriverBackend::new("batch", std::env::current_exe().expect("exe"), Vec::new())
            .with_env(vec![(OsString::from(ROLE_ENV), OsString::from("batch"))]);
    let err = backend
        .initialize()
        .expect_err("JSON-RPC batch arrays must be rejected");
    assert!(
        matches!(err, BackendError::Protocol(_)),
        "unexpected error: {err:?}"
    );
}

fn run_probe_role(role: &str) {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    match role {
        "acp_ok" => probe_acp(&mut reader, &mut writer, false),
        "acp_quota" => probe_acp(&mut reader, &mut writer, true),
        "driver_ok" => probe_driver(&mut reader, &mut writer),
        "oversized" => {
            let line = "a".repeat(MAX_JSONRPC_LINE_BYTES + 128);
            writeln!(writer, "{line}").unwrap();
            let _ = writer.flush();
        }
        "hang" => {
            let mut sink = Vec::new();
            let _ = reader.read_to_end(&mut sink);
        }
        "batch" => {
            let _ = read_rpc(&mut reader);
            writeln!(writer, r#"[{{"jsonrpc":"2.0","id":1,"result":{{}}}}]"#).unwrap();
            let _ = writer.flush();
        }
        other => panic!("unknown probe role `{other}`"),
    }
}

fn read_rpc(reader: &mut BufReader<std::io::StdinLock<'_>>) -> Option<Value> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => serde_json::from_str(&line).ok(),
    }
}

fn write_rpc(writer: &mut std::io::StdoutLock<'_>, val: &Value) {
    writeln!(writer, "{val}").unwrap();
    writer.flush().unwrap();
}

fn probe_acp(
    reader: &mut BufReader<std::io::StdinLock<'_>>,
    writer: &mut std::io::StdoutLock<'_>,
    trigger_quota: bool,
) {
    while let Some(msg) = read_rpc(reader) {
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            continue;
        };
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => {
                let resp = InitializeResponse {
                    protocol_version: ProtocolVersion::V1,
                    agent_capabilities: AgentCapabilities::default(),
                    agent_info: Some(Implementation::new("mock-acp", "0.1.0")),
                };
                write_rpc(
                    writer,
                    &json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": resp }),
                );
            }
            "session/new" => {
                let resp = NewSessionResponse {
                    session_id: SessionId::new("acp-sess-1"),
                };
                write_rpc(
                    writer,
                    &json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": resp }),
                );
            }
            "session/prompt" => {
                handle_acp_prompt_probe(reader, writer, id.as_ref(), params, trigger_quota);
            }
            _ => {}
        }
    }
}

fn handle_acp_prompt_probe(
    reader: &mut BufReader<std::io::StdinLock<'_>>,
    writer: &mut std::io::StdoutLock<'_>,
    id: Option<&Value>,
    params: Value,
    trigger_quota: bool,
) {
    if trigger_quota {
        write_rpc(
            writer,
            &json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": id,
                "error": { "code": 429, "message": "rate limit exceeded" }
            }),
        );
        return;
    }

    let req: AcpPromptRequest = serde_json::from_value(params).expect("valid ACP prompt params");
    let first_text = match req.prompt.first() {
        Some(ContentBlock::Text(text)) => text.text.as_str(),
        _ => "",
    };
    assert!(first_text.starts_with("[Mode: READ-ONLY PLAN]\nGoal: audit crate\n"));

    let text_note = SessionNotification {
        session_id: SessionId::new("acp-sess-1"),
        update: SessionUpdate::AgentMessageChunk(ContentChunk {
            content: ContentBlock::from("working..."),
        }),
    };
    write_rpc(
        writer,
        &json!({ "jsonrpc": JSONRPC_VERSION, "method": "session/update", "params": text_note }),
    );

    let tool_note = SessionNotification {
        session_id: SessionId::new("acp-sess-1"),
        update: SessionUpdate::ToolCall(ToolCall {
            tool_call_id: ToolCallId::new("tc-1"),
            title: "read lib.rs".to_owned(),
            name: None,
        }),
    };
    write_rpc(
        writer,
        &json!({ "jsonrpc": JSONRPC_VERSION, "method": "session/update", "params": tool_note }),
    );

    let usage_note = SessionNotification {
        session_id: SessionId::new("acp-sess-1"),
        update: SessionUpdate::UsageUpdate(UsageUpdate {
            used: 900,
            size: 200_000,
            cost: Some(Cost::new(0.045, "USD")),
        }),
    };
    write_rpc(
        writer,
        &json!({ "jsonrpc": JSONRPC_VERSION, "method": "session/update", "params": usage_note }),
    );

    write_rpc(
        writer,
        &json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": 99,
            "method": "session/request_permission",
            "params": {
                "sessionId": "acp-sess-1",
                "toolCall": { "toolCallId": "tc-2", "title": "write secret" },
                "options": []
            }
        }),
    );
    let perm_reply = read_rpc(reader).expect("client must answer permission request");
    assert_eq!(perm_reply["id"], 99);
    let parsed_reply: RequestPermissionResponse =
        serde_json::from_value(perm_reply["result"].clone()).expect("permission response");
    assert_eq!(parsed_reply.outcome, RequestPermissionOutcome::Cancelled);

    let prompt_resp = PromptResponse {
        stop_reason: StopReason::EndTurn,
    };
    write_rpc(
        writer,
        &json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": prompt_resp }),
    );
}

fn probe_driver(
    reader: &mut BufReader<std::io::StdinLock<'_>>,
    writer: &mut std::io::StdoutLock<'_>,
) {
    while let Some(msg) = read_rpc(reader) {
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            continue;
        };
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method {
            methods::INITIALIZE => write_rpc(
                writer,
                &json!({
                    "jsonrpc": JSONRPC_VERSION,
                    "id": id,
                    "result": {
                        "protocolVersion": DRIVER_PROTOCOL_VERSION,
                        "models": [{ "id": "claude-sonnet-4", "label": "Claude Sonnet 4", "context_window": 200_000 }],
                        "supportsFork": true,
                        "supportsRollback": false,
                        "supportsQuotaSignals": true
                    }
                }),
            ),
            methods::SESSION_OPEN => write_rpc(
                writer,
                &json!({
                    "jsonrpc": JSONRPC_VERSION,
                    "id": id,
                    "result": { "sessionId": "drv-sess-1" }
                }),
            ),
            methods::FORK => {
                let label = params["label"].as_str().unwrap_or("fork");
                let parent = params["sessionId"].as_str().unwrap_or("drv-sess-1");
                write_rpc(
                    writer,
                    &json!({
                        "jsonrpc": JSONRPC_VERSION,
                        "id": id,
                        "result": { "sessionId": format!("{parent}-{label}") }
                    }),
                );
            }
            methods::PROMPT => {
                emit_driver_prompt_events(writer, id.as_ref());
            }
            methods::SHUTDOWN => break,
            _ => {}
        }
    }
}

fn emit_driver_prompt_events(writer: &mut std::io::StdoutLock<'_>, id: Option<&Value>) {
    for ev in [
        AgentEvent::TextDelta {
            text: "running".to_owned(),
        },
        AgentEvent::Usage {
            input_tokens: Some(120),
            output_tokens: Some(45),
            cost_micros: Some(800),
        },
        AgentEvent::QuotaExhausted(QuotaExhaustedEvent {
            provider_id: "ruvi-claude".to_owned(),
            reason: "hourly budget exhausted".to_owned(),
            retry_after_secs: Some(45),
            http_status: Some(429),
            recoverable: true,
        }),
    ] {
        write_rpc(
            writer,
            &json!({
                "jsonrpc": JSONRPC_VERSION,
                "method": methods::EVENT,
                "params": ev
            }),
        );
    }
    write_rpc(
        writer,
        &json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "result": { "stopReason": "quota_exhausted" }
        }),
    );
}
