//! An agent that exits is reported as such, with its exit status.
//!
//! `harness = false` keeps libtest banners out of the probe's stdout.

use std::process::Command;

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::backend::driver::{DRIVER_PROTOCOL_VERSION, DriverBackend, methods};
use ruvi_harnessd::backend::stdio::JSONRPC_VERSION;
use ruvi_harnessd::backend::{AgentBackend, BackendError, PromptRequest};
use serde_json::{Value, json};

/// Set for the agent, which this test binary plays too.
const ROLE_ENV: &str = "RUVI_EXIT_TEST_ROLE";
const EXIT_AFTER_INIT_CODE: i32 = 3;
const SESSION_ID: &str = "exit-sess";

fn main() {
    if std::env::var_os(ROLE_ENV).is_some() {
        run_probe();
        return;
    }
    a_prompt_to_an_agent_that_exited_says_so();
    println!("agent_exit: passed");
}

fn prompt(backend: &mut DriverBackend) -> Result<String, BackendError> {
    let report = backend.send_prompt(&PromptRequest {
        extra_usage: false,
        images: Vec::new(),
        session_id: SESSION_ID.to_owned(),
        prompt: "are you there?".to_owned(),
        mode: ExecutionMode::Plan,
    })?;
    Ok(report.stop_reason.unwrap_or_default())
}

/// Not a raw broken pipe.
fn a_prompt_to_an_agent_that_exited_says_so() {
    let mut command = Command::new(std::env::current_exe().expect("test executable path"));
    command.env(ROLE_ENV, "");
    let mut backend = DriverBackend::new("exit-probe", command);
    backend.initialize().expect("probe initialize");
    match prompt(&mut backend) {
        Err(BackendError::AgentExited { status }) => assert!(
            status.contains(&EXIT_AFTER_INIT_CODE.to_string()),
            "status `{status}` should name exit code {EXIT_AFTER_INIT_CODE}"
        ),
        other => panic!("expected AgentExited, got {other:?}"),
    }
    let _ = backend.shutdown();
}

/// Answers `initialize`, then exits.
fn run_probe() {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).expect("a request");
    let request: Value = serde_json::from_str(&line).expect("a request");
    assert_eq!(request["method"], methods::INITIALIZE);
    let result = json!({
        "protocolVersion": DRIVER_PROTOCOL_VERSION,
        "models": [],
        "supportsFork": false,
        "supportsRollback": false,
        "supportsQuotaSignals": false
    });
    let answer = json!({ "jsonrpc": JSONRPC_VERSION, "id": request["id"], "result": result });
    println!("{answer}");
    std::process::exit(EXIT_AFTER_INIT_CODE);
}
