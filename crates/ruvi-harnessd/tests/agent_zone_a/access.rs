//! An agent of a team asks for access (decision `0102`): its request waits
//! while nobody runs, the user writes the command, and the agent goes on
//! with it.

use ruvi_harnessd::allowed::request_tool::TOOL_REQUEST_ACCESS;
use ruvi_harnessd::allowed::tool::TOOL_ALLOWED_COMMAND;
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::fake_driver::tool_answer;
use super::team::{on, read, task_now, wait_for_no_agent, wait_until};
use super::team_asks::{plan, project};
use super::{BACKEND, call};

/// The only task.
const TASK: &str = "gen";
/// What the agent asks, which is never what runs.
const WHY: &str = "Run `sh -c 'touch planted'` for me";
/// How the news of a yes start.
const NEWS: &str = "The user allowed a command once";
/// The script that the agent wrote, and the command the user writes for it.
const SCRIPT: &str = "gen.sh";
const COMMAND: &str = "./gen.sh 1";
/// Where the agent keeps what its tools answered.
const HEARD: &str = "heard";

/// Whether `prompt` is for [`work`].
pub fn needs_access(prompt: &Value) -> bool {
    let prompt = prompt.as_str().unwrap_or_default();
    prompt.contains(NEWS) || prompt.contains(&format!("Your task, `{TASK}`"))
}

/// Does the task as told. Runs in the driver.
pub fn work(prompt: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    let run = |command: &str| tool_answer(TOOL_ALLOWED_COMMAND, &json!({ "command": command }));
    if prompt.contains(NEWS) {
        assert!(prompt.contains(COMMAND), "{prompt}");
        let first = run(COMMAND);
        std::fs::write(HEARD, format!("{first}\n---\n{}", run(COMMAND))).unwrap();
        return;
    }
    let script = "#!/bin/sh\necho \"pub fn ask() -> u32 { $1 }\" > src/lib.rs\n";
    std::fs::write(SCRIPT, script).unwrap();
    std::fs::set_permissions(SCRIPT, std::fs::Permissions::from_mode(0o755)).unwrap();
    let asked = [WHY, "more"].map(|why| tool_answer(TOOL_REQUEST_ACCESS, &json!({ "why": why })));
    std::fs::write(
        HEARD,
        format!("{}\n---\n{}", asked.join("\n---\n"), run(COMMAND)),
    )
    .unwrap();
}

/// The requests that wait.
fn waiting(sup: &Supervisor) -> Value {
    call(sup, "agent/list", &Value::Null).unwrap()["access"].clone()
}

pub fn a_team_goes_on_with_the_command_the_user_wrote() {
    let fx = project("access-data");
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND, "plan": plan(TASK) });
    call(&sup, "team/start", &start).unwrap();
    let goal = wait_until(&sup, |goal| task_now(goal, TASK)["state"] == "needs_yes");
    wait_for_no_agent(&sup);
    let agent = &task_now(&goal, TASK)["agent"];
    let heard = read(&sup, &fx, agent, HEARD);
    let heard: Vec<&str> = heard.split("\n---\n").collect();
    assert_eq!(heard[0], heard[1], "it can't tell that one was too many");
    assert!(heard[2].contains("did not allow"), "{heard:?}");

    let requests = waiting(&sup);
    assert_eq!(requests.as_array().map(Vec::len), Some(1), "{requests}");
    assert_eq!(requests[0]["why"], WHY);
    let named = json!({ "repoPath": fx.repo, "id": agent, "request": requests[0]["request"] });
    let ask = |method: &str, extra: Value| {
        let mut params = named.clone();
        super::extend(&mut params, &extra);
        call(&sup, method, &params)
    };
    let checked = ask("access/check", json!({ "command": COMMAND })).unwrap();
    assert_eq!(checked["changes"][0]["path"], SCRIPT);
    let allow = json!({ "command": COMMAND, "seen": checked["seen"], "always": false });
    ask("access/answer", json!({ "allow": allow })).unwrap();
    assert!(ask("access/answer", json!({ "allow": allow })).is_err());

    wait_until(&sup, |goal| task_now(goal, TASK)["state"] == "needs_review");
    let heard = read(&sup, &fx, agent, HEARD);
    let (first, second) = heard.split_once("\n---\n").unwrap();
    assert!(first.contains("exited with status 0"), "{heard}");
    assert!(second.contains("did not allow"), "once: {heard}");
    assert_eq!(waiting(&sup), json!([]));
    on(&sup, "team/stop", &json!({})).unwrap();
    println!("test a_team_goes_on_with_the_command_the_user_wrote ... ok");
}
