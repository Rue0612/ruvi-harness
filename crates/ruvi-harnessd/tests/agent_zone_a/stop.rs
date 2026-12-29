//! Stopping an agent in the middle of a turn.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harnessd::worktrees::own::own_dir;
use serde_json::{Value, json};

use super::{
    BACKEND, CANCEL_DELAY, FakeClient, Fixture, STALL_LIMIT, STREAM_PROMPT, call, start_agent,
};

/// Prompt that makes the fake driver read nothing more and never answer.
pub const DEAF_PROMPT: &str = "ignore the cancel";

/// Prompt that makes the fake driver build a crate with [`LONG_BUILD`].
pub const LONG_COMMAND_PROMPT: &str = "run a long command";
/// A build script that says that it runs, then takes longer than any command
/// may.
pub const LONG_BUILD: &str = r#"fn main() {
    std::fs::write("running.txt", "").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(600));
}
"#;
/// The file it makes in the worktree.
pub const RUNNING_FILE: &str = "running.txt";
/// Time between two looks at something that is about to happen.
const POLL: Duration = Duration::from_millis(20);

/// Waits until `done`, and fails with `what` when that takes too long.
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < STALL_LIMIT, "{what}");
        thread::sleep(POLL);
    }
}

/// Reads nothing more and never answers.
pub fn go_deaf() -> ! {
    loop {
        thread::park();
    }
}

/// The stop does not wait for a turn that ignores the cancel, and the prompt
/// queued behind that turn does not start the agent again.
pub fn a_stop_does_not_wait_for_the_turn(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let prompt = |text: &str| {
        let (sup, params) = (
            sup.clone(),
            json!({ "repoPath": fx.repo, "id": id, "prompt": text }),
        );
        let turn = thread::spawn(move || call(&sup, "agent/prompt", &params));
        thread::sleep(CANCEL_DELAY);
        turn
    };
    let running = prompt(DEAF_PROMPT);
    let queued = prompt(STREAM_PROMPT);

    let (done, stopped) = mpsc::channel();
    let (stop_sup, params) = (sup.clone(), json!({ "repoPath": fx.repo, "id": id }));
    thread::spawn(move || done.send(call(&stop_sup, "agent/stop", &params)));
    let answer = stopped.recv_timeout(STALL_LIMIT).expect("the stop waits");
    answer.unwrap();

    for turn in [running, queued] {
        let err = turn.join().unwrap().unwrap_err();
        assert_eq!(err, format!("agent `{id}` was stopped"));
    }
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"], json!([]));
    println!("test a_stop_does_not_wait_for_the_turn ... ok");
}

/// Deleting the worktree of a running agent would lose its work: the harness
/// refuses, and so does git when someone else tries.
pub fn a_running_agents_worktree_stays(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let agent = call(&sup, "agent/start", &start).unwrap()["agent"].take();
    let worktree = agent["worktree"].as_str().unwrap();
    let remove = |discard: bool| {
        let params = json!({ "repoPath": fx.repo, "id": agent["id"], "discard": discard });
        call(&sup, "worktree/remove", &params)
    };
    for discard in [false, true] {
        let err = remove(discard).unwrap_err();
        assert!(err.contains(":harness stop"), "{err}");
    }
    let by_hand = Command::new("git")
        .arg("-C")
        .arg(own_dir(&fx.data, &fx.repo))
        .args(["worktree", "remove", "--force", "--", worktree])
        .output()
        .unwrap();
    assert!(!by_hand.status.success());
    assert!(Path::new(worktree).join("README.md").exists());

    let id = json!({ "repoPath": fx.repo, "id": agent["id"] });
    call(&sup, "agent/stop", &id).unwrap();
    remove(false).unwrap();
    assert!(!Path::new(worktree).exists());
    println!("test a_running_agents_worktree_stays ... ok");
}

/// Above the limit, the next start removes the worktree of an agent that
/// ended, and not that of the one that runs.
pub fn a_start_cleans_finished_worktrees() {
    let fx = Fixture::new();
    let keep_none = json!({ "max_finished_worktrees": 0 });
    let me = std::env::current_exe().unwrap();
    let sup = fx.supervisor_with(&me, &keep_none, &json!({}));
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let agent = || call(&sup, "agent/start", &start).unwrap()["agent"].take();
    let path = |agent: &Value| PathBuf::from(agent["worktree"].as_str().unwrap());
    let ended = agent();
    let stop = json!({ "repoPath": fx.repo, "id": ended["id"] });
    call(&sup, "agent/stop", &stop).unwrap();

    let runs = agent();
    wait_until("the worktree is not cleaned", || !path(&ended).exists());
    assert!(path(&runs).join("README.md").exists());
    let stop = json!({ "repoPath": fx.repo, "id": runs["id"] });
    call(&sup, "agent/stop", &stop).unwrap();
    println!("test a_start_cleans_finished_worktrees ... ok");
}

/// A command that still runs for the agent ends with it, long before its own
/// time limit.
pub fn a_stop_ends_the_running_command(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let agent = call(&sup, "agent/start", &start).unwrap()["agent"].take();
    let running = PathBuf::from(agent["worktree"].as_str().unwrap()).join(RUNNING_FILE);
    let turn = {
        let sup = sup.clone();
        let msg = json!({ "jsonrpc": "2.0", "id": 4, "method": "agent/prompt", "params": {
            "repoPath": fx.repo, "id": agent["id"], "prompt": LONG_COMMAND_PROMPT,
            "confirm": true } });
        thread::spawn(move || {
            let mut client = FakeClient {
                allow: true,
                asked: Vec::new(),
            };
            sup.handle_request_with(&msg, Some(&mut client))
        })
    };
    wait_until("the command never ran", || running.exists());

    let stop = json!({ "repoPath": fx.repo, "id": agent["id"] });
    call(&sup, "agent/stop", &stop).unwrap();
    wait_until("the command still runs", || {
        let status = call(&sup, "daemon/status", &Value::Null).unwrap();
        status["quotaSnapshot"]["usage"]["active_commands"] == 0
    });
    turn.join().unwrap();
    println!("test a_stop_ends_the_running_command ... ok");
}
