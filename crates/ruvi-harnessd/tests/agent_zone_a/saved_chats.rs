//! Going on with an agent that ended: its session, its memory, its worktree,
//! and that no other agent sees any of it.

use std::path::{Path, PathBuf};

use ruvi_harnessd::agent_rules::SAY_WHY;
use ruvi_harnessd::chats::CHATS_DIR;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::home::WRITABLE_DIR;
use super::{Fixture, call, start_agent};

/// Prompt that makes the fake driver say what it was opened with and what
/// its memory has, then add to its memory.
pub const REMEMBER_PROMPT: &str = "what do you remember";
/// The file of that memory, and what each turn adds.
const NOTES: &str = "notes";
pub const NOTE: &str = "+";
/// In the worktree, tells the agent where every chat is kept.
const CHATS_PATH_FILE: &str = "chats-path";

/// What the agent sees. Runs in the agent.
pub fn remember(opened: &Value) -> String {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let notes = home.join(WRITABLE_DIR).join(NOTES);
    let before = std::fs::read_to_string(&notes).unwrap_or_default();
    std::fs::write(&notes, format!("{before}{NOTE}")).unwrap();
    let chats = std::fs::read_to_string(CHATS_PATH_FILE).unwrap_or_default();
    json!({
        "model": opened["model"],
        "resumed": opened["resumeSessionId"],
        "told": opened["capsuleContext"].as_str().is_some_and(|told| told != SAY_WHY),
        "memory": before,
        "sees_chats": std::fs::read_dir(chats).is_ok(),
    })
    .to_string()
}

pub fn ask(sup: &Supervisor, fx: &Fixture, id: &str) -> Value {
    let params = json!({ "repoPath": fx.repo, "id": id, "prompt": REMEMBER_PROMPT });
    let turn = call(sup, "agent/prompt", &params).unwrap();
    serde_json::from_str(turn["text"].as_str().unwrap()).unwrap()
}

pub fn on(sup: &Supervisor, fx: &Fixture, method: &str, id: &str) -> Result<Value, String> {
    call(sup, method, &json!({ "repoPath": fx.repo, "id": id }))
}

/// The one directory with `name` under the project's in `parent`.
fn dir(fx: &Fixture, parent: &str, name: &str) -> PathBuf {
    let projects = std::fs::read_dir(fx.data.join(parent)).unwrap();
    let project = projects.flatten().next().unwrap().path();
    project.join(name)
}

fn worktree(sup: &Supervisor, fx: &Fixture, id: &str) -> PathBuf {
    let got = on(sup, fx, "worktree/get", id).unwrap();
    PathBuf::from(got["worktree"]["path"].as_str().unwrap())
}

fn listed(sup: &Supervisor, fx: &Fixture, id: &str) -> Option<Value> {
    let list = on(sup, fx, "chat/list", id).unwrap();
    let chats = list["chats"].as_array().unwrap();
    chats.iter().find(|chat| chat["id"] == id).cloned()
}

pub fn a_stopped_agent_goes_on_with_its_memory(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let path = worktree(&sup, fx, &id);
    std::fs::write(
        path.join(CHATS_PATH_FILE),
        fx.data.join(CHATS_DIR).as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let new =
        json!({ "model": null, "resumed": null, "told": false, "memory": "", "sees_chats": false });
    assert_eq!(ask(&sup, fx, &id), new);
    assert_eq!(listed(&sup, fx, &id).unwrap()["running"], true);
    on(&sup, fx, "agent/stop", &id).unwrap();
    assert_eq!(listed(&sup, fx, &id).unwrap()["running"], false);

    // As after the daemon started again: only the disk knows the chat.
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let other = start_agent(&sup, fx);
    assert_ne!(other, id, "the id stays with its chat");
    let agent = on(&sup, fx, "chat/continue", &id).unwrap()["agent"].clone();
    assert_eq!(
        (&agent["id"], &agent["sessionId"]),
        (&json!(id), &json!("s-1"))
    );
    assert_eq!(Path::new(agent["worktree"].as_str().unwrap()), path);
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    let agents = list["agents"].as_array().unwrap();
    let running = agents.iter().find(|agent| agent["id"] == id).unwrap();
    assert_eq!(
        running["task"], REMEMBER_PROMPT,
        "it keeps its first message"
    );
    let again = json!({ "model": null, "resumed": "s-1", "told": false, "memory": NOTE, "sees_chats": false });
    assert_eq!(ask(&sup, fx, &id), again);
    assert_eq!(ask(&sup, fx, &other), new, "a memory of its own");

    for id in [id, other] {
        on(&sup, fx, "agent/stop", &id).unwrap();
    }
    println!("test a_stopped_agent_goes_on_with_its_memory ... ok");
}

/// The agent hears of it once, also when it was stopped before its first
/// turn there.
pub fn a_worktree_that_is_gone_is_made_again(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let path = worktree(&sup, fx, &id);
    ask(&sup, fx, &id);
    on(&sup, fx, "agent/stop", &id).unwrap();
    on(&sup, fx, "worktree/remove", &id).unwrap();
    assert!(!path.exists());
    let place = on(&sup, fx, "chat/place", &id).unwrap();
    assert_eq!(place["worktree"], json!(path), "read without its agent");

    let remade = || on(&sup, fx, "chat/continue", &id).unwrap()["remade"].clone();
    assert_eq!(remade(), true);
    assert_eq!(worktree(&sup, fx, &id), path);
    on(&sup, fx, "agent/stop", &id).unwrap();
    assert_eq!(remade(), true);
    let seen = ask(&sup, fx, &id);
    assert_eq!(
        (&seen["told"], &seen["memory"]),
        (&json!(true), &json!(NOTE))
    );
    on(&sup, fx, "agent/stop", &id).unwrap();
    assert_eq!(remade(), false);
    assert_eq!(ask(&sup, fx, &id)["told"], false);
    on(&sup, fx, "agent/stop", &id).unwrap();
    println!("test a_worktree_that_is_gone_is_made_again ... ok");
}

/// Zero days delete every chat at once, but never one in use.
pub fn a_running_agents_chat_stays(fx: &Fixture) {
    let days = json!({ "saved_chats_days": 0 });
    let sup = fx.supervisor_with(&std::env::current_exe().unwrap(), &days, &json!({}));
    let id = start_agent(&sup, fx);
    ask(&sup, fx, &id);
    let chat = dir(fx, CHATS_DIR, &id);
    sup.tidy_chats();
    let err = on(&sup, fx, "chat/delete", &id).unwrap_err();
    assert!(err.contains("in use"), "{err}");
    on(&sup, fx, "chat/continue", &id).unwrap_err();
    assert_eq!(ask(&sup, fx, &id)["memory"], NOTE);
    assert!(chat.exists());
    on(&sup, fx, "agent/stop", &id).unwrap();
    assert!(!chat.exists(), "its days were over");
    let status = call(&sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(status["quotaSnapshot"]["usage"]["active_agents"], 0);
    println!("test a_running_agents_chat_stays ... ok");
}
