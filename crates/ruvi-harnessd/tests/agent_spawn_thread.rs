//! Regression tests for agents that die with the thread that forked them.
//!
//! The Zone A sandbox runs agents under `bwrap --die-with-parent`, so the
//! agent gets `PR_SET_PDEATHSIG`, which Linux delivers when the *thread* that
//! forked it exits. The daemon starts an agent on the `agent/start` connection
//! thread and prompts it from a later connection's thread, so these tests do
//! the same: the probe driver sets the parent-death signal itself (like
//! `bwrap` does) and is started from a thread that then ends.
//!
//! `harness = false` keeps libtest banners out of the probe's stdout.

use std::io::{BufRead, BufReader, Write};
use std::process::Command;

use ruvi_harness_sandbox::ExecutionMode;
use ruvi_harnessd::backend::driver::{DRIVER_PROTOCOL_VERSION, DriverBackend, methods};
use ruvi_harnessd::backend::stdio::JSONRPC_VERSION;
use ruvi_harnessd::backend::{AgentBackend, BackendError, PromptRequest};
use serde_json::{Value, json};

const ROLE_ENV: &str = "RUVI_SPAWN_TEST_ROLE";
/// Answers every request and keeps running.
const ROLE_SERVE: &str = "serve";
/// Answers `initialize`, then exits with [`EXIT_AFTER_INIT_CODE`].
const ROLE_EXIT_AFTER_INIT: &str = "exit_after_init";
const EXIT_AFTER_INIT_CODE: i32 = 3;
const SESSION_ID: &str = "spawn-sess";
const REPLY_TEXT: &str = "still alive";

fn main() {
    if let Ok(role) = std::env::var(ROLE_ENV) {
        run_probe(&role);
        return;
    }
    test_agent_outlives_the_thread_that_started_it();
    test_prompt_to_an_exited_agent_says_it_exited();
    println!("agent_spawn_thread: all 2 checks passed");
}

/// This test binary, playing `role`.
fn in_role(role: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("test executable path"));
    command.env(ROLE_ENV, role);
    command
}

fn probe_backend(role: &str) -> DriverBackend {
    DriverBackend::new("spawn-probe", in_role(role))
}

/// Starts the agent on a thread that ends right away, as the `agent/start`
/// connection thread does.
fn initialize_on_short_lived_thread(mut backend: DriverBackend) -> DriverBackend {
    std::thread::spawn(move || {
        backend.initialize().expect("probe initialize");
        backend
    })
    .join()
    .expect("start thread")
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

/// Before the fix the agent was `SIGKILL`ed when its start thread ended, so this
/// prompt failed with "Broken pipe (os error 32)".
fn test_agent_outlives_the_thread_that_started_it() {
    let mut backend = initialize_on_short_lived_thread(probe_backend(ROLE_SERVE));
    let stop_reason = prompt(&mut backend).expect("prompt after the start thread ended");
    assert_eq!(stop_reason, REPLY_TEXT);
    backend.shutdown().expect("probe shutdown");
}

/// An agent that really exits is reported as such, with its exit status,
/// instead of a raw broken pipe.
fn test_prompt_to_an_exited_agent_says_it_exited() {
    let mut backend = initialize_on_short_lived_thread(probe_backend(ROLE_EXIT_AFTER_INIT));
    match prompt(&mut backend) {
        Err(BackendError::AgentExited { status }) => assert!(
            status.contains(&EXIT_AFTER_INIT_CODE.to_string()),
            "status `{status}` should name exit code {EXIT_AFTER_INIT_CODE}"
        ),
        other => panic!("expected AgentExited, got {other:?}"),
    }
    let _ = backend.shutdown();
}

fn run_probe(role: &str) {
    die_with_parent_thread();
    let mut reader = BufReader::new(std::io::stdin().lock());
    let mut writer = std::io::stdout().lock();
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
        let msg: Value = serde_json::from_str(&line).expect("probe request");
        line.clear();
        let id = msg.get("id").cloned();
        let result = match msg.get("method").and_then(Value::as_str) {
            Some(methods::INITIALIZE) => json!({
                "protocolVersion": DRIVER_PROTOCOL_VERSION,
                "models": [],
                "supportsFork": false,
                "supportsRollback": false,
                "supportsQuotaSignals": false
            }),
            Some(methods::PROMPT) => json!({ "stopReason": REPLY_TEXT }),
            Some(methods::SHUTDOWN) => return,
            _ => continue,
        };
        let reply = json!({ "jsonrpc": JSONRPC_VERSION, "id": id, "result": result });
        writeln!(writer, "{reply}").expect("probe reply");
        writer.flush().expect("probe flush");
        if role == ROLE_EXIT_AFTER_INIT {
            std::process::exit(EXIT_AFTER_INIT_CODE);
        }
    }
}

/// What `bwrap --die-with-parent` does to the agent.
#[cfg(target_os = "linux")]
fn die_with_parent_thread() {
    use rustix::process::{Signal, set_parent_process_death_signal};
    set_parent_process_death_signal(Some(Signal::KILL)).expect("set PR_SET_PDEATHSIG");
}

/// Only Linux has a parent-death signal; elsewhere the checks still cover the
/// exit report.
#[cfg(not(target_os = "linux"))]
fn die_with_parent_thread() {}
