//! Stopping an agent in the middle of a turn.

use std::sync::mpsc;
use std::thread;

use serde_json::{Value, json};

use super::{CANCEL_DELAY, Fixture, STALL_LIMIT, STREAM_PROMPT, call, start_agent};

/// Prompt that makes the fake driver read nothing more and never answer.
pub const DEAF_PROMPT: &str = "ignore the cancel";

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
