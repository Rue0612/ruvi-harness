//! An agent of a team needs the user's yes for a command (decision `0049`):
//! the call waits while its agent is closed, also after the daemon started
//! again, and a yes runs that call once.

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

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
/// The tool the driver asks for.
pub const TOOL: &str = "Bash";
/// Its input. The driver counts how often it ran it.
pub const COMMAND: &str = "echo ran >> runs";
pub const RUNS: &str = "runs";
/// What the driver's agent writes right before it.
pub const REASON: &str = "To see if it runs.";
/// Where the agent keeps what its calls answered.
pub const HEARD: &str = "heard";

/// Whether an agent got the user's answer.
pub fn is_answer(prompt: &str) -> bool {
    prompt.contains(ALLOWED) || prompt.contains(REFUSED)
}

/// Whether `prompt` is for [`work`].
pub fn needs_a_yes(prompt: &Value) -> bool {
    let prompt = prompt.as_str().unwrap_or_default();
    is_answer(prompt) || prompt.contains(&part())
}

/// What makes an agent do [`TASK`].
pub fn part() -> String {
    format!("Your task, `{TASK}`")
}

/// Whether the one call in `asks` is the driver's.
pub fn is_the_call(asks: &Value) {
    let asks = asks.as_array().unwrap();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert_eq!(asks[0]["tool"], TOOL);
    let input = json!({ "command": COMMAND }).to_string();
    assert_eq!(asks[0]["input"], input);
    assert_eq!(asks[0]["reason"], REASON);
}

/// Does the task as told. Runs in the driver: `ask` asks for the command, and
/// the driver runs it on a yes.
pub fn work(prompt: &str, ask: &mut dyn FnMut() -> String) {
    let mut call = || {
        let answer = ask();
        if answer.starts_with("allow") {
            let runs = std::fs::read_to_string(RUNS).unwrap_or_default();
            std::fs::write(RUNS, format!("{runs}ran\n")).unwrap();
        }
        answer
    };
    if prompt.contains(REFUSED) {
        std::fs::write("src/lib.rs", "pub fn ask() -> u32 {\n    1\n}\n").unwrap();
    } else if prompt.contains(ALLOWED) {
        let first = call();
        std::fs::write(HEARD, format!("{first}\n---\n{}", call())).unwrap();
    } else {
        std::fs::write(RUNS, "").unwrap();
        std::fs::write(HEARD, call()).unwrap();
    }
}

/// A plan with the one task `task`, which writes `ask`.
pub fn plan(task: &str) -> String {
    format!(
        r#"
goal = "Ask first"
[[task]]
id = "{task}"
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

/// A crate for [`plan`], with a data directory called `data`.
pub fn project(data: &str) -> Fixture {
    let fx = Fixture::at("crate", data);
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
    is_the_call(&task["asks"]);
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
    let fx = project("asks-data");
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor(&exe);
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan(TASK) });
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
    assert!(first.starts_with("allow"), "{heard}");
    assert!(second.contains("they were asked"), "{heard}");

    answer(&sup, &again, false).unwrap();
    assert!(answer(&sup, &again, true).is_err(), "it has its answer");
    wait_until(&sup, |goal| task_now(goal, TASK)["state"] == "needs_review");
    assert_eq!(task_now(&goal_now(&sup), TASK)["asks"], json!([]));
    assert_eq!(read(&sup, &fx, agent, RUNS), "ran\n");
    on(&sup, "team/stop", &json!({})).unwrap();
    println!("test a_call_waits_for_the_user ... ok");
}
