//! An agent of a team needs the user's yes for a command (decision `0049`):
//! the call waits while its agent is closed, also after the daemon started
//! again, and a yes runs that call once.

use ruvi_harnessd::agent_shell::TOOL_SHELL;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::fake_driver::tool_answer;
use super::git::git;
use super::team::{
    MANIFEST, goal_now, on, read, started_again, task_now, wait_for_no_agent, wait_until,
};
use super::{BACKEND, Fixture, call};

/// The only task, which is also the function it writes.
const TASK: &str = "ask";
/// How the harness starts to tell an agent each answer.
const ALLOWED: &str = "The user allowed this call, once.";
const REFUSED: &str = "The user did not allow this call.";
/// Counts how often it ran.
const COMMAND: &str = "echo ran >> runs";
const RUNS: &str = "runs";
/// Where the agent keeps what its calls answered.
const HEARD: &str = "heard";

/// Whether an agent got the user's answer.
pub fn is_answer(prompt: &str) -> bool {
    prompt.contains(ALLOWED) || prompt.contains(REFUSED)
}

/// Does the task as told, when it is this one. Runs in the agent.
pub fn work(prompt: &str) -> Option<String> {
    let ask = || tool_answer(TOOL_SHELL, &json!({ "command": COMMAND }));
    if prompt.contains(REFUSED) {
        std::fs::write("src/lib.rs", "pub fn ask() -> u32 {\n    1\n}\n").unwrap();
    } else if prompt.contains(ALLOWED) {
        std::fs::write(HEARD, format!("{}\n---\n{}", ask(), ask())).unwrap();
    } else if prompt.contains(&format!("Your task, `{TASK}`")) {
        std::fs::write(RUNS, "").unwrap();
        std::fs::write(HEARD, ask()).unwrap();
    } else {
        return None;
    }
    Some("done".to_owned())
}

fn plan() -> String {
    format!(
        r#"
goal = "Ask first"
[[task]]
id = "{TASK}"
goal = "Make it answer 1"
size = "small"
owns = ["src/lib.rs"]
[task.test]
file = "tests/ask.rs"
name = "it_answers"
code = '''
#[test]
fn it_answers() {{
    assert_eq!(probe::ask(), 1);
}}
'''
"#
    )
}

fn project() -> Fixture {
    let fx = Fixture::at("crate", "asks-data");
    std::fs::create_dir(fx.repo.join("src")).unwrap();
    std::fs::write(fx.repo.join("Cargo.toml"), MANIFEST).unwrap();
    std::fs::write(fx.repo.join("src/lib.rs"), "\n").unwrap();
    git(&fx.repo, &["add", "."]);
    git(&fx.repo, &["commit", "-q", "-m", "crate"]);
    fx
}

/// Waits until the call waits and nobody runs; answers the task.
fn waiting(sup: &Supervisor) -> Value {
    let goal = wait_until(sup, |goal| task_now(goal, TASK)["state"] == "needs_yes");
    wait_for_no_agent(sup);
    let task = task_now(&goal, TASK);
    let asks = task["asks"].as_array().unwrap();
    assert_eq!(asks.len(), 1, "{task}");
    assert_eq!(asks[0]["tool"], TOOL_SHELL);
    let input = json!({ "command": COMMAND }).to_string();
    assert_eq!(asks[0]["input"], input);
    task
}

/// The user's answer to the call that waits in `task`.
fn answer(sup: &Supervisor, task: &Value, allow: bool) -> Result<Value, String> {
    let hash = &task["asks"][0]["hash"];
    on(
        sup,
        "team/allow",
        &json!({ "task": TASK, "hash": hash, "allow": allow }),
    )
}

pub fn a_call_waits_for_the_user() {
    let fx = project();
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor(&exe);
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan() });
    call(&sup, "team/start", &start).unwrap();
    let asked = waiting(&sup);
    let agent = &asked["agent"];
    let heard = read(&sup, &fx, agent, HEARD);
    assert!(heard.contains("they were asked"), "{heard}");

    let other = json!({ "asks": [{ "hash": "another call" }] });
    assert!(answer(&sup, &other, true).is_err());
    assert_eq!(read(&sup, &fx, agent, RUNS), "", "nothing ran yet");

    // The daemon ends without a word to the team.
    let file = fx.data.join("teams/goal-1.json");
    let saved = std::fs::read(&file).unwrap();
    on(&sup, "team/stop", &json!({})).unwrap();
    let sup = started_again(&file, &saved, || fx.supervisor(&exe));
    on(&sup, "team/go_on", &json!({})).unwrap();
    assert_eq!(waiting(&sup)["asks"], asked["asks"]);

    // It makes the call twice, and the yes was for one.
    answer(&sup, &asked, true).unwrap();
    wait_until(&sup, |_| read(&sup, &fx, agent, RUNS) == "ran\n");
    let again = waiting(&sup);
    assert_eq!(&again["agent"], agent, "the same agent goes on");
    let heard = read(&sup, &fx, agent, HEARD);
    let (first, second) = heard.split_once("---").unwrap();
    assert!(first.contains("exited with status 0"), "{heard}");
    assert!(second.contains("they were asked"), "{heard}");

    answer(&sup, &again, false).unwrap();
    assert!(answer(&sup, &again, true).is_err(), "it has its answer");
    wait_until(&sup, |goal| task_now(goal, TASK)["state"] == "needs_review");
    assert_eq!(task_now(&goal_now(&sup), TASK)["asks"], json!([]));
    assert_eq!(read(&sup, &fx, agent, RUNS), "ran\n");
    on(&sup, "team/stop", &json!({})).unwrap();
    println!("test a_call_waits_for_the_user ... ok");
}
