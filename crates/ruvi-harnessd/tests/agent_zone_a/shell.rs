//! The `shell` tool end to end: the daemon asks the client itself, and only a
//! yes in a Build turn runs the command.

use std::path::PathBuf;

use ruvi_harnessd::agent_shell::{DENY_PLAN, DENY_USER};
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{BACKEND, FakeClient, Fixture, call};

/// Prompt that makes the fake driver call the `shell` tool, on the socket and
/// without asking first, and report what came back.
pub const SHELL_PROMPT: &str = "run a shell command";
/// The command line it runs: it writes a file in the worktree.
pub const SHELL_COMMAND: &str = "echo written > from-shell.txt; cat from-shell.txt";

/// Prompts with [`SHELL_PROMPT`] and `extra` params, and a client that gives
/// `allow` to every ask; returns the agent's reply and what was asked.
fn shell_turn(
    sup: &Supervisor,
    fx: &Fixture,
    id: &str,
    allow: bool,
    mut params: Value,
) -> (String, Vec<Value>) {
    params["repoPath"] = json!(fx.repo);
    params["id"] = json!(id);
    params["prompt"] = json!(SHELL_PROMPT);
    let mut client = FakeClient {
        allow,
        asked: Vec::new(),
    };
    let msg = json!({ "jsonrpc": "2.0", "id": 3, "method": "agent/prompt", "params": params });
    let resp = sup.handle_request_with(&msg, Some(&mut client)).unwrap();
    let text = resp["result"]["text"].as_str().unwrap_or_default();
    (text.to_owned(), client.asked)
}

/// `shell` asks by itself, whether or not the driver asked: a no, Plan mode
/// or a client that takes no questions leaves the command unrun, and a yes
/// runs it in the agent's worktree.
pub fn shell_commands_wait_for_the_client(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();
    let written =
        PathBuf::from(started["agent"]["worktree"].as_str().unwrap()).join("from-shell.txt");
    let turn = |allow, extra: Value| shell_turn(&sup, fx, &id, allow, extra);

    let refusals = [
        (false, json!({ "confirm": true }), DENY_USER, 1),
        (true, json!({}), DENY_USER, 0),
        (
            true,
            json!({ "confirm": true, "mode": "plan" }),
            DENY_PLAN,
            0,
        ),
    ];
    for (allow, extra, line, asks) in refusals {
        let (text, asked) = turn(allow, extra);
        assert_eq!(text, line);
        assert_eq!(asked.len(), asks);
        assert!(!written.exists(), "{line}");
    }

    let (text, asked) = turn(true, json!({ "confirm": true }));
    assert!(
        text.starts_with("written\nshell exited with status 0"),
        "{text}"
    );
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["tool"], "shell");
    assert_eq!(
        asked[0]["input"],
        json!({ "command": SHELL_COMMAND }).to_string()
    );
    assert!(written.exists());

    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test shell_commands_wait_for_the_client ... ok");
}
