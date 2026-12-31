//! Agents that the project's chat opens: each gets the user's message, works
//! in its own worktree with nobody's connection, and the daemon tells how it
//! ended.

use std::time::{Duration, Instant};

use ruvi_harnessd::agent_file_create::TOOL_CREATE_FILE;
use ruvi_harnessd::peer::PeerAsk;
use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_harnessd::project_chat::opened::OPENED_OUTPUT;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::fake_driver::tool_answer;
use super::saved_chats::on;
use super::{Fixture, STALL_LIMIT, call};

/// How a prompt starts that makes the project's chat open agents, and each
/// of these make a file.
const OPEN_PROMPT: &str = "open two agents";
/// What only an opened agent is told.
const PART: &str = "Your part: ";
const TASK: &str = "make a file";

pub fn is_open_prompt(prompt: &str) -> bool {
    prompt.starts_with(OPEN_PROMPT)
}

/// Runs in the agent.
pub fn open_or_work(prompt: &str) -> String {
    if prompt.contains(PART) {
        tool_answer(
            TOOL_CREATE_FILE,
            &json!({ "path": "made.txt", "text": "x" }),
        );
        return prompt.to_owned();
    }
    let open = |arguments: &Value| tool_answer("open_agent", arguments);
    let answers = [
        open(&json!({ "task": TASK, "places": ["README.md:1"] })),
        open(&json!({ "task": TASK })),
        open(&json!({ "task": TASK, "places": ["/etc/passwd"] })),
        open(&json!({ "task": TASK, "agent": "another" })),
    ];
    json!(answers).to_string()
}

/// Keeps what the turn told.
#[derive(Default)]
struct Told(Vec<(String, String)>);

impl PeerAsk for Told {
    fn ask(&mut self, _: &str, _: &Value, _: Duration) -> Option<Value> {
        None
    }

    fn notify(&mut self, _: &str, params: &Value) {
        let text = |name: &str| params[name].as_str().unwrap_or_default().to_owned();
        self.0.push((text("kind"), text("text")));
    }
}

/// The opened agents, once `done` says so of them.
fn opened(sup: &Supervisor, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let start = Instant::now();
    loop {
        let list = call(sup, "agent/list", &Value::Null).unwrap();
        let opened = list["opened"].as_array().unwrap().clone();
        if done(&opened) {
            return opened;
        }
        assert!(start.elapsed() < STALL_LIMIT, "{opened:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn open_two(sup: &Supervisor, fx: &Fixture) -> (Vec<String>, Told) {
    let params = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT, "prompt": OPEN_PROMPT });
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "agent/prompt", "params": params });
    let mut told = Told::default();
    let turn = sup.handle_request_with(&msg, Some(&mut told)).unwrap();
    let text = turn["result"]["text"].as_str().unwrap_or_default();
    let answers = serde_json::from_str(text).unwrap_or_else(|_| panic!("{turn}"));
    (answers, told)
}

fn are_done(opened: &[Value]) -> bool {
    opened.len() == 2 && opened.iter().all(|it| it["state"] == "done")
}

pub fn the_projects_chat_opens_agents() {
    let fx = &Fixture::new();
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let (answers, told) = open_two(&sup, fx);
    assert!(answers[2].contains("/etc/passwd"), "{answers:?}");
    assert!(
        answers[3].contains("agent"),
        "it can't choose the AI: {answers:?}"
    );
    // After all that the turn said.
    let lines: Vec<Value> = told.0[told.0.len() - 2..]
        .iter()
        .map(|(kind, text)| {
            assert_eq!(kind, OPENED_OUTPUT);
            serde_json::from_str(text).unwrap()
        })
        .collect();
    for (line, answer) in lines.iter().zip(&answers) {
        assert_eq!(line["title"], TASK);
        assert!(answer.contains(line["id"].as_str().unwrap()), "{answer}");
    }

    let done = opened(&sup, are_done);
    assert!(
        done.iter()
            .all(|it| it["files"] == 1 && it["title"] == TASK)
    );
    // Neither holds a place, and each goes on when the user asks.
    let start = Instant::now();
    while !call(&sup, "agent/list", &Value::Null).unwrap()["agents"]
        .as_array()
        .unwrap()
        .is_empty()
    {
        assert!(start.elapsed() < STALL_LIMIT, "they stay open");
        std::thread::sleep(Duration::from_millis(50));
    }
    let id = lines[0]["id"].as_str().unwrap();
    let read = on(&sup, fx, "chat/read", id).unwrap();
    assert_eq!(read["blocks"][0]["text"], OPEN_PROMPT);
    let part = read["blocks"][1]["text"].as_str().unwrap();
    assert_eq!(part, format!("{PART}{TASK}\nStart from: README.md:1"));

    // Another daemon knows them too.
    let again = fx.supervisor(&std::env::current_exe().unwrap());
    let open = json!({ "repoPath": fx.repo, "create": false });
    call(&again, "project_chat/open", &open).unwrap();
    assert_eq!(opened(&again, are_done), done);
    on(&again, fx, "chat/delete", id).unwrap();
    assert_eq!(opened(&again, |_| true).len(), 1);
    println!("test the_projects_chat_opens_agents ... ok");
}

/// `saved_chats_days = 0`: the user's message in the agents' chats is not
/// on the disk either.
pub fn an_opened_agent_saves_no_message() {
    let fx = &Fixture::new();
    let sup = fx.supervisor_with(
        &std::env::current_exe().unwrap(),
        &json!({ "saved_chats_days": 0 }),
        &json!({}),
    );
    open_two(&sup, fx);
    let done = opened(&sup, are_done);
    for agent in &done {
        let id = agent["id"].as_str().unwrap();
        let read = on(&sup, fx, "chat/read", id).unwrap();
        assert_eq!(read["blocks"][0]["text"], OPEN_PROMPT, "it is open still");
    }
    let texts = super::project_chat::texts(&fx.data);
    assert!(!texts.iter().any(|text| text.contains(OPEN_PROMPT)));
    for agent in &done {
        on(&sup, fx, "agent/stop", agent["id"].as_str().unwrap()).unwrap();
    }
    assert_eq!(opened(&sup, |_| true), Vec::<Value>::new());
    println!("test an_opened_agent_saves_no_message ... ok");
}
