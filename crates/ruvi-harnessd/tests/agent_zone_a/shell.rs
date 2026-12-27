//! There is no `shell` tool (harness decision `0088`): an agent that calls it
//! anyway is refused, nothing runs and the user is not asked.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{BACKEND, FakeClient, Fixture, call};

/// Prompt that makes the fake driver call `shell` on the socket and report
/// what came back.
pub const SHELL_PROMPT: &str = "run a shell command";
/// The command line it sends: it would write a file in the worktree.
pub const SHELL_COMMAND: &str = "echo written > from-shell.txt";

pub fn there_is_no_shell(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let started = call(
        &sup,
        "agent/start",
        &json!({ "repoPath": fx.repo, "backend": BACKEND }),
    )
    .unwrap();
    let id = started["agent"]["id"].as_str().unwrap().to_owned();
    let worktree = PathBuf::from(started["agent"]["worktree"].as_str().unwrap());
    let mut client = FakeClient {
        allow: true,
        asked: Vec::<Value>::new(),
    };
    let msg = json!({ "jsonrpc": "2.0", "id": 3, "method": "agent/prompt", "params": {
        "repoPath": fx.repo, "id": id, "prompt": SHELL_PROMPT, "confirm": true } });
    let resp = sup.handle_request_with(&msg, Some(&mut client)).unwrap();
    let text = resp["result"]["text"].as_str().unwrap_or_default();

    assert!(text.contains("unknown tool `shell`"), "{text}");
    assert_eq!(client.asked, Vec::<Value>::new());
    assert!(!worktree.join("from-shell.txt").exists());

    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test there_is_no_shell ... ok");
}
