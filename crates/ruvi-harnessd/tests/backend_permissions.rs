//! Tool permission asks through `DriverBackend` and `AcpBackend` (harness ADR
//! `0004`), against probe children played by this test binary (`harness =
//! false` so libtest output does not corrupt the probes' stdio).

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::backend::acp::AcpBackend;
use ruvi_harnessd::backend::acp_wire::{
    AgentCapabilities, InitializeResponse, NewSessionResponse, PromptResponse, ProtocolVersion,
    SessionId, StopReason,
};
use ruvi_harnessd::backend::driver::{DRIVER_PROTOCOL_VERSION, DriverBackend, methods};
use ruvi_harnessd::backend::permission::{PermissionDecision, PermissionRequest};
use ruvi_harnessd::backend::stdio::JSONRPC_VERSION;
use ruvi_harnessd::backend::{
    AgentBackend, AgentEvent, PromptRequest, SessionOpenRequest, TurnHooks, TurnReport,
};
use serde_json::{Value, json};

const ROLE_ENV: &str = "RUVI_PERMISSION_TEST_ROLE";
/// Options a probe ACP agent offers; set by the test through the prompt text.
const ACP_ALL_OPTIONS: &str = "all options";
const ACP_ALWAYS_ONLY: &str = "allow always only";
const SESSION: &str = "perm-sess";

fn main() {
    if let Ok(role) = std::env::var(ROLE_ENV) {
        run_probe(&role);
        return;
    }
    driver_forwards_the_ask_and_its_answer();
    driver_denies_without_an_asker();
    acp_allow_picks_allow_once();
    acp_deny_picks_reject_once();
    acp_never_picks_allow_always();
    acp_hooks_see_events_during_the_turn();
    println!("backend_permissions: all 6 checks passed");
}

fn driver_forwards_the_ask_and_its_answer() {
    let mut backend = started_driver();
    let mut seen = Vec::new();
    let report = backend
        .send_prompt_asking(&prompt("run the tests"), &mut |req: &PermissionRequest| {
            seen.push(req.clone());
            PermissionDecision::Allow
        })
        .unwrap();
    assert_eq!(
        seen,
        vec![PermissionRequest {
            tool: "Bash".into(),
            summary: "cargo test".into(),
            input: json!({ "command": "cargo test" }),
        }]
    );
    assert_eq!(text(&report), r#"{"decision":"allow"}"#);
    backend.shutdown().unwrap();
}

fn driver_denies_without_an_asker() {
    let mut backend = started_driver();
    let report = backend.send_prompt(&prompt("run the tests")).unwrap();
    assert_eq!(
        text(&report),
        r#"{"decision":"deny","message":"denied in Ruvi"}"#
    );
    backend.shutdown().unwrap();
}

fn acp_allow_picks_allow_once() {
    let outcome: Value =
        serde_json::from_str(&acp_outcome(ACP_ALL_OPTIONS, PermissionDecision::Allow)).unwrap();
    assert_eq!(
        outcome,
        json!({ "outcome": "selected", "optionId": "once" })
    );
}

fn acp_deny_picks_reject_once() {
    let outcome: Value =
        serde_json::from_str(&acp_outcome(ACP_ALL_OPTIONS, PermissionDecision::Deny)).unwrap();
    assert_eq!(outcome, json!({ "outcome": "selected", "optionId": "no" }));
}

fn acp_never_picks_allow_always() {
    let outcome: Value =
        serde_json::from_str(&acp_outcome(ACP_ALWAYS_ONLY, PermissionDecision::Allow)).unwrap();
    assert_eq!(outcome, json!({ "outcome": "cancelled" }));
}

/// ACP maps `session/update` to events itself, so its live path is checked
/// apart from the driver's.
fn acp_hooks_see_events_during_the_turn() {
    #[derive(Default)]
    struct Seen(Vec<AgentEvent>);
    impl TurnHooks for Seen {
        fn permission(&mut self, _request: &PermissionRequest) -> PermissionDecision {
            PermissionDecision::Deny
        }
        fn event(&mut self, event: &AgentEvent) {
            self.0.push(event.clone());
        }
    }

    let mut backend = AcpBackend::new("acp-perm", std::env::current_exe().unwrap(), Vec::new())
        .with_env(vec![(OsString::from(ROLE_ENV), OsString::from("acp"))]);
    backend.initialize().unwrap();
    backend.open_session(&open_request()).unwrap();
    let mut seen = Seen::default();
    let report = backend
        .send_prompt_hooked(&prompt(ACP_ALL_OPTIONS), &mut seen)
        .unwrap();
    let (completed, live) = report.events.split_last().unwrap();
    assert!(matches!(completed, AgentEvent::Completed { .. }));
    assert_eq!(seen.0, live);
    assert_eq!(seen.0.len(), 1);
    backend.shutdown().unwrap();
}

fn acp_outcome(options: &str, decision: PermissionDecision) -> String {
    let mut backend = AcpBackend::new("acp-perm", std::env::current_exe().unwrap(), Vec::new())
        .with_env(vec![(OsString::from(ROLE_ENV), OsString::from("acp"))]);
    backend.initialize().unwrap();
    let session = backend.open_session(&open_request()).unwrap();
    let mut seen = Vec::new();
    let report = backend
        .send_prompt_asking(
            &PromptRequest {
                session_id: session.session_id,
                prompt: options.to_owned(),
                mode: ExecutionMode::Build,
            },
            &mut |req: &PermissionRequest| {
                seen.push(req.clone());
                decision
            },
        )
        .unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].tool, "execute");
    assert_eq!(seen[0].summary, "cargo test");
    assert_eq!(seen[0].input, json!({ "command": "cargo test" }));
    backend.shutdown().unwrap();
    text(&report)
}

fn started_driver() -> DriverBackend {
    let mut backend = DriverBackend::new("drv-perm", std::env::current_exe().unwrap(), Vec::new())
        .with_env(vec![(OsString::from(ROLE_ENV), OsString::from("driver"))]);
    backend.initialize().unwrap();
    backend.open_session(&open_request()).unwrap();
    backend
}

fn open_request() -> SessionOpenRequest {
    SessionOpenRequest {
        task_id: "t-perm".to_owned(),
        cwd: PathBuf::from("/tmp"),
        model: None,
        resume_session_id: None,
        capsule_context: None,
        mcp_servers: Vec::new(),
    }
}

fn prompt(text: &str) -> PromptRequest {
    PromptRequest {
        session_id: SESSION.to_owned(),
        prompt: text.to_owned(),
        mode: ExecutionMode::Build,
    }
}

fn text(report: &TurnReport) -> String {
    report
        .events
        .iter()
        .filter_map(|ev| match ev {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

// ---- probe children ----

fn run_probe(role: &str) {
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    while let Some(msg) = read(&mut reader) {
        let id = msg.get("id").cloned();
        let method = msg
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let result = match (role, method) {
            ("driver", methods::INITIALIZE) => json!({
                "protocolVersion": DRIVER_PROTOCOL_VERSION, "models": [],
                "supportsFork": false, "supportsRollback": false, "supportsQuotaSignals": false
            }),
            ("driver", methods::SESSION_OPEN) => json!({ "sessionId": SESSION }),
            ("driver", methods::PROMPT) => {
                let answer = ask(
                    &mut reader,
                    &mut out,
                    methods::REQUEST_PERMISSION,
                    &json!({
                        "sessionId": SESSION, "tool": "Bash", "summary": "cargo test",
                        "input": { "command": "cargo test" }, "toolUseId": "toolu_1"
                    }),
                );
                send(
                    &mut out,
                    &json!({ "jsonrpc": JSONRPC_VERSION, "method": methods::EVENT,
                    "params": AgentEvent::TextDelta { text: answer.to_string() } }),
                );
                json!({ "stopReason": "end_turn" })
            }
            ("acp", "initialize") => serde_json::to_value(InitializeResponse {
                protocol_version: ProtocolVersion::V1,
                agent_capabilities: AgentCapabilities::default(),
                agent_info: None,
            })
            .unwrap(),
            ("acp", "session/new") => serde_json::to_value(NewSessionResponse {
                session_id: SessionId::new(SESSION),
            })
            .unwrap(),
            ("acp", "session/prompt") => {
                let all = msg.to_string().contains(ACP_ALL_OPTIONS);
                acp_prompt(&mut reader, &mut out, all)
            }
            (_, methods::SHUTDOWN) => break,
            _ => continue,
        };
        if id.is_some() {
            send(
                &mut out,
                &json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": result }),
            );
        }
    }
}

fn acp_prompt(reader: &mut impl BufRead, out: &mut impl Write, all: bool) -> Value {
    let mut options =
        vec![json!({ "optionId": "always", "name": "Always", "kind": "allow_always" })];
    if all {
        options.push(json!({ "optionId": "once", "name": "Once", "kind": "allow_once" }));
        options.push(json!({ "optionId": "no", "name": "No", "kind": "reject_once" }));
    }
    let answer = ask(
        reader,
        out,
        "session/request_permission",
        &json!({
            "sessionId": SESSION,
            "toolCall": { "toolCallId": "tc-1", "title": "cargo test", "kind": "execute",
                          "rawInput": { "command": "cargo test" } },
            "options": options,
        }),
    );
    send(
        out,
        &json!({ "jsonrpc": JSONRPC_VERSION, "method": "session/update", "params": {
            "sessionId": SESSION,
            "update": { "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": answer["outcome"].to_string() } }
        }}),
    );
    serde_json::to_value(PromptResponse {
        stop_reason: StopReason::EndTurn,
    })
    .unwrap()
}

fn ask(reader: &mut impl BufRead, out: &mut impl Write, method: &str, params: &Value) -> Value {
    send(
        out,
        &json!({ "jsonrpc": JSONRPC_VERSION, "id": "probe-1", "method": method,
        "params": params }),
    );
    let reply = read(reader).expect("the backend answers the ask");
    assert_eq!(reply["id"], "probe-1");
    reply["result"].clone()
}

fn read(reader: &mut impl BufRead) -> Option<Value> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if let Ok(value) = serde_json::from_str(line.trim()) {
            return Some(value);
        }
    }
}

fn send(out: &mut impl Write, value: &Value) {
    writeln!(out, "{value}").unwrap();
    out.flush().unwrap();
}
