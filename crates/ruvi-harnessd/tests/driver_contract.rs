//! Contract tests locking `ruvi-harnessd` to the versioned
//! `ruvi-harness-driver` v1 JSON fixtures shared with external drivers.

use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::backend::driver::{
    CONVERSATION_LOST, DRIVER_PROTOCOL_VERSION, NOT_SIGNED_IN, methods,
};
use ruvi_harnessd::backend::mcp_server::McpServerSpec;
use ruvi_harnessd::backend::permission::PermissionRequest;
use ruvi_harnessd::backend::plan_usage::PlanUsageAnswer;
use ruvi_harnessd::backend::{
    AgentEvent, ModelDescriptor, PromptRequest, QuotaExhaustedEvent, SessionOpenRequest,
};
use serde_json::{Value, json};

const FIXTURE: &str = include_str!("fixtures/driver_protocol_v1.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).expect("valid driver_protocol_v1.json")
}

#[test]
fn protocol_version_and_methods_match_contract() {
    let f = fixture();
    assert_eq!(f["protocol_version"], json!(DRIVER_PROTOCOL_VERSION));
    assert_eq!(f["methods"]["initialize"], methods::INITIALIZE);
    assert_eq!(f["methods"]["session_open"], methods::SESSION_OPEN);
    assert_eq!(f["methods"]["prompt"], methods::PROMPT);
    assert_eq!(f["methods"]["cancel"], methods::CANCEL);
    assert_eq!(f["methods"]["fork"], methods::FORK);
    assert_eq!(f["methods"]["plan_usage"], methods::PLAN_USAGE);
    assert_eq!(f["methods"]["shutdown"], methods::SHUTDOWN);
    assert_eq!(f["methods"]["event"], methods::EVENT);
    assert_eq!(
        f["methods"]["request_permission"],
        methods::REQUEST_PERMISSION
    );
}

#[test]
fn prompt_error_codes_match_contract() {
    let errors = &fixture()["prompt_errors"];
    assert_eq!(errors["not_signed_in"], NOT_SIGNED_IN);
    assert_eq!(errors["conversation_lost"], CONVERSATION_LOST);
}

#[test]
fn initialize_contract_matches_model_descriptor() {
    let f = fixture();
    assert_eq!(
        f["initialize"]["request"]["protocolVersion"],
        json!(DRIVER_PROTOCOL_VERSION)
    );
    assert_eq!(
        f["initialize"]["response"]["protocolVersion"],
        json!(DRIVER_PROTOCOL_VERSION)
    );
    let models: Vec<ModelDescriptor> =
        serde_json::from_value(f["initialize"]["response"]["models"].clone())
            .expect("models decode");
    assert_eq!(
        models,
        vec![ModelDescriptor {
            id: "sonnet".to_owned(),
            label: "Sonnet".to_owned(),
            context_window: None,
            resolved_model: Some("claude-sonnet-5".to_owned()),
        }]
    );
    assert_eq!(
        serde_json::to_value(&models).unwrap(),
        f["initialize"]["response"]["models"]
    );
}

#[test]
fn plan_usage_contract_decodes_a_plan_and_no_plan() {
    let f = fixture();
    for answer in ["response", "response_without_a_plan"] {
        let answer = &f["plan_usage"][answer];
        let decoded: PlanUsageAnswer = serde_json::from_value(answer.clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), *answer);
    }
}

#[test]
fn session_open_contract_matches_harness_bridge_and_omits_empty_fields() {
    let f = fixture();
    let req = SessionOpenRequest {
        task_id: "task-1".to_owned(),
        cwd: PathBuf::from("/work/task-1"),
        model: Some("sonnet".to_owned()),
        resume_session_id: None,
        capsule_context: Some("Goal: inspect repository".to_owned()),
        mcp_servers: McpServerSpec::harness_bridge(Path::new("/opt/ruvi/bin/ruvi-harnessd"))
            .into_iter()
            .collect(),
    };
    assert_eq!(
        serde_json::to_value(&req).unwrap(),
        f["session_open"]["request"]
    );
    let decoded: SessionOpenRequest =
        serde_json::from_value(f["session_open"]["request"].clone()).unwrap();
    assert_eq!(decoded, req);

    let without_mcp: SessionOpenRequest =
        serde_json::from_value(f["session_open"]["request_without_mcp"].clone()).unwrap();
    assert_eq!(without_mcp.mcp_servers, Vec::new());
    assert_eq!(
        serde_json::to_value(&without_mcp).unwrap(),
        f["session_open"]["request_without_mcp"]
    );

    let empty_tools: SessionOpenRequest =
        serde_json::from_value(f["session_open"]["request_empty_non_edit_tools"].clone()).unwrap();
    assert_eq!(empty_tools.mcp_servers.len(), 1);
    assert_eq!(
        empty_tools.mcp_servers[0].non_edit_tools,
        Vec::<String>::new()
    );
    assert_eq!(
        serde_json::to_value(&empty_tools).unwrap(),
        f["session_open"]["request_empty_non_edit_tools"]
    );
}

#[test]
fn prompt_contract_modes_and_fields_round_trip() {
    let f = fixture();
    for (key, expected_mode) in [
        ("request_plan", ExecutionMode::Plan),
        ("request_build", ExecutionMode::Build),
    ] {
        let raw = &f["prompt"][key];
        let req = PromptRequest {
            images: Vec::new(),
            session_id: raw["sessionId"].as_str().unwrap().to_owned(),
            prompt: raw["prompt"].as_str().unwrap().to_owned(),
            mode: expected_mode,
            extra_usage: false,
        };
        let encoded = serde_json::to_value(&req).unwrap();
        assert_eq!(encoded["mode"], raw["mode"]);
        let decoded: PromptRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.mode, expected_mode);
    }
    assert_eq!(f["prompt"]["response"]["stopReason"], "end_turn");
}

#[test]
fn driver_events_contract_round_trips_present_and_absent_usage_and_quota() {
    let f = fixture();
    let expected = [
        (
            "text_delta",
            AgentEvent::TextDelta {
                text: "hello".to_owned(),
            },
        ),
        (
            "tool_call",
            AgentEvent::ToolCall {
                tool: "Read".to_owned(),
                summary: "src/main.rs".to_owned(),
            },
        ),
        (
            "usage_full",
            AgentEvent::Usage {
                input_tokens: Some(115),
                cached_input_tokens: None,
                output_tokens: Some(7),
                cost_micros: Some(12_346),
            },
        ),
        (
            "usage_partial",
            AgentEvent::Usage {
                input_tokens: Some(42),
                cached_input_tokens: None,
                output_tokens: None,
                cost_micros: None,
            },
        ),
        (
            "usage_cached",
            AgentEvent::Usage {
                input_tokens: Some(115),
                cached_input_tokens: Some(100),
                output_tokens: Some(7),
                cost_micros: Some(12_346),
            },
        ),
        (
            "usage_cost_only",
            AgentEvent::Usage {
                input_tokens: None,
                cached_input_tokens: None,
                output_tokens: None,
                cost_micros: Some(50_000),
            },
        ),
        (
            "usage_empty",
            AgentEvent::Usage {
                input_tokens: None,
                cached_input_tokens: None,
                output_tokens: None,
                cost_micros: None,
            },
        ),
        (
            "quota_exhausted",
            AgentEvent::QuotaExhausted(QuotaExhaustedEvent {
                provider_id: "claude".to_owned(),
                reason: "Claude Code five_hour limit reached".to_owned(),
                retry_after_secs: Some(300),
                http_status: Some(429),
                recoverable: true,
                extra_usage: true,
            }),
        ),
        (
            "completed",
            AgentEvent::Completed {
                stop_reason: "end_turn".to_owned(),
            },
        ),
    ];

    for (key, expected_event) in expected {
        let raw = f["events"][key].clone();
        let decoded: AgentEvent = serde_json::from_value(raw.clone())
            .unwrap_or_else(|err| panic!("failed to decode event {key}: {err}"));
        assert_eq!(decoded, expected_event, "mismatch for event {key}");
        assert_eq!(
            serde_json::to_value(&decoded).unwrap(),
            raw,
            "re-serialization mismatch for event {key}"
        );
    }
}

#[test]
fn request_permission_contract_decodes_cleanly() {
    let f = fixture();
    let req: PermissionRequest =
        serde_json::from_value(f["request_permission"]["request"].clone()).unwrap();
    assert_eq!(req.tool, "Edit");
    assert_eq!(req.summary, "src/main.rs");
    assert_eq!(req.input, json!({ "file_path": "src/main.rs" }));
    assert_eq!(
        f["request_permission"]["response_allow"]["decision"],
        "allow"
    );
    assert_eq!(f["request_permission"]["response_deny"]["decision"], "deny");
    assert_eq!(
        f["request_permission"]["response_deny"]["message"],
        "denied in Ruvi"
    );
}
