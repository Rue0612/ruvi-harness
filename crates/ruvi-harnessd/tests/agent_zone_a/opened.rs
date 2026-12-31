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
use super::team::{read, wait_for_no_agent};
use super::team_asks;
use super::{Fixture, STALL_LIMIT, call};

/// How a prompt starts that makes the project's chat open agents, and each
/// of these make a file.
const OPEN_PROMPT: &str = "open two agents";
/// Makes it open one that runs a command.
const COMMAND_PROMPT: &str = "open one for a command";
/// What only an opened agent is told.
const PART: &str = "Your part: ";
const TASK: &str = "make a file";

pub fn is_open_prompt(prompt: &str) -> bool {
    prompt.starts_with(OPEN_PROMPT) || prompt == COMMAND_PROMPT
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
    if prompt == COMMAND_PROMPT {
        return json!([open(&json!({ "task": team_asks::part() }))]).to_string();
    }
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

fn open(sup: &Supervisor, fx: &Fixture, prompt: &str) -> (Vec<String>, Told) {
    let params = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT, "prompt": prompt });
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
    let (answers, told) = open(&sup, fx, OPEN_PROMPT);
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
    wait_for_no_agent(&sup);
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
    open(&sup, fx, OPEN_PROMPT);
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

/// The one agent, once it is in `state`.
fn one(sup: &Supervisor, state: &str) -> Value {
    opened(sup, |all| all.len() == 1 && all[0]["state"] == state).remove(0)
}

fn answer(sup: &Supervisor, fx: &Fixture, asked: &Value, allow: bool) -> Result<Value, String> {
    let hash = &asked["asks"][0]["hash"];
    let params = json!({ "repoPath": fx.repo, "id": asked["id"], "hash": hash, "allow": allow });
    call(sup, "agent/allow", &params)
}

fn take_every_place(sup: &Supervisor) -> Vec<Value> {
    let params = json!({ "taskId": "other", "kind": "agent" });
    let place = || call(sup, "quota/acquire", &params).ok();
    std::iter::from_fn(place)
        .map(|lease| lease["leaseId"].clone())
        .collect()
}

/// Whether a block of the chat `id` starts with `text`.
fn says(sup: &Supervisor, fx: &Fixture, id: &str, text: &str) -> bool {
    let read = on(sup, fx, "chat/read", id).unwrap();
    let blocks = read["blocks"].as_array().unwrap();
    let starts = |block: &Value| block["text"].as_str().unwrap().starts_with(text);
    blocks.iter().any(starts)
}

/// The call of an opened agent waits while nobody runs, also for another
/// daemon, and the agent goes on by itself with each answer.
pub fn an_opened_agent_waits_for_a_yes() {
    let fx = &team_asks::project("opened-asks-data");
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor(&exe);
    open(&sup, fx, COMMAND_PROMPT);
    let asked = one(&sup, "waiting");
    wait_for_no_agent(&sup);
    let agent = &asked["id"];
    team_asks::is_the_call(&asked["asks"]);
    let heard = read(&sup, fx, agent, team_asks::HEARD);
    assert!(heard.contains("they were asked"), "{heard}");
    let other = json!({ "id": agent, "asks": [{ "hash": "another call" }] });
    assert!(answer(&sup, fx, &other, true).is_err());
    assert_eq!(read(&sup, fx, agent, team_asks::RUNS), "", "nothing ran");

    // It makes the call twice, and the yes was for one. Nobody listed the
    // agents of this daemon before.
    drop(sup);
    let sup = fx.supervisor(&exe);
    // Every place is taken by this project itself, and it waits for one.
    let leases = take_every_place(&sup);
    answer(&sup, fx, &asked, true).unwrap();
    assert!(answer(&sup, fx, &asked, true).is_err(), "it has its answer");
    let id = agent.as_str().unwrap();
    while !says(&sup, fx, id, "It waits for a place: ") {
        std::thread::sleep(Duration::from_millis(50));
    }
    one(&sup, "working");
    for lease in leases {
        call(&sup, "quota/release", &json!({ "leaseId": lease })).unwrap();
    }
    let again = one(&sup, "waiting");
    wait_for_no_agent(&sup);
    assert_eq!(again["asks"], asked["asks"]);
    assert_eq!(read(&sup, fx, agent, team_asks::RUNS), "ran\n");

    answer(&sup, fx, &again, false).unwrap();
    let done = one(&sup, "done");
    assert_eq!(done["asks"], json!([]));
    assert_eq!(read(&sup, fx, agent, team_asks::RUNS), "ran\n");
    wait_for_no_agent(&sup);
    on(&sup, fx, "chat/delete", agent.as_str().unwrap()).unwrap();
    println!("test an_opened_agent_waits_for_a_yes ... ok");
}
