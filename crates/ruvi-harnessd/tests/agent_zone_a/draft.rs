//! From a chat to a team (decision `0038`): an agent proposes a plan, it
//! waits as a draft, and only the user's yes to that text starts its agents.

use std::time::{Duration, Instant};

use ruvi_harnessd::agent_team::TOOL_PROPOSE_TEAM;
use ruvi_harnessd::peer::PeerAsk;
use ruvi_harnessd::project_chat::PROJECT_CHAT;
use ruvi_harnessd::project_chat::opened::{OPENED_OUTPUT, WOKE_OUTPUT};
use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::fake_driver::tool_answer;
use super::team::{
    FIRST, LOOK_EVERY, NEVER, goal_now, on, plan, project, task_now, wait_for_no_agent, wait_until,
};
use super::{BACKEND, Fixture, STALL_LIMIT, call};

/// The next goal of the task that failed.
const NEW_GOAL: &str = "Make never answer 1, as the others do";
/// Prompt that makes the fake driver propose a team.
pub const PROPOSE_PROMPT: &str = "propose a team";

/// Prompt that makes the project's chat propose the plan.
pub const TEAM_PLAN_PROMPT: &str = "plan it for a team";
/// How the harness starts to tell that chat of a task that failed.
pub const WOKEN_PROMPT_START: &str = "(The user wrote nothing: this comes from the harness.";

/// Proposes another text for the stuck task, with a line that shows it. Then
/// tries what a chat that nobody wrote to may not do. Runs in the agent.
pub fn mend() -> String {
    let read = tool_answer(TOOL_PROPOSE_TEAM, &json!({ "draft": "goal-1" }));
    let new = read.replace("Make never answer 1", NEW_GOAL);
    let answers = [
        tool_answer(
            TOOL_PROPOSE_TEAM,
            &json!({ "plan": new, "draft": "goal-1" }),
        ),
        tool_answer(TOOL_PROPOSE_TEAM, &json!({ "plan": plan() })),
        tool_answer("open_agent", &json!({ "task": "more" })),
    ];
    json!(answers).to_string()
}

/// What the tool answers. Runs in the agent.
pub fn propose() -> String {
    tool_answer(TOOL_PROPOSE_TEAM, &json!({ "plan": plan() }))
}

pub fn a_proposed_plan_waits_for_the_user() {
    let fx = project();
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor_with(&exe, &json!({ "teams": true }), &json!({}));
    let start = json!({ "repoPath": fx.repo, "backend": BACKEND });
    let agent = call(&sup, "agent/start", &start).unwrap()["agent"]["id"].clone();
    let propose = || {
        let turn = json!({ "repoPath": fx.repo, "id": agent, "prompt": PROPOSE_PROMPT });
        call(&sup, "agent/prompt", &turn).unwrap()["text"].clone()
    };
    let told = propose();
    assert!(told.as_str().unwrap().contains("goal-1"), "{told}");
    let draft = goal_now(&sup);
    assert_eq!((&draft["state"], &draft["by"]), (&json!("draft"), &agent));
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"].as_array().unwrap().len(), 1, "{list}");

    // Nothing starts it but a yes to its own text.
    on(&sup, "team/go_on", &json!({})).unwrap_err();
    on(&sup, "team/approve", &json!({ "hash": "other" })).unwrap_err();
    let read = on(&sup, "team/plan", &json!({})).unwrap();
    assert_eq!(read["hash"], draft["hash"]);
    on(&sup, "team/approve", &json!({ "hash": read["hash"] })).unwrap();
    wait_until(&sup, |goal| {
        let tasks = goal["tasks"].as_array().unwrap();
        let first = tasks.iter().find(|task| task["id"] == FIRST).unwrap();
        first["state"] == "needs_review"
    });
    on(&sup, "team/stop", &json!({})).unwrap();
    call(&sup, "team/read", &json!({})).unwrap();

    propose();
    let draft = goal_now(&sup);
    let no = json!({ "goal": draft["id"], "hash": draft["hash"] });
    call(&sup, "team/refuse", &no).unwrap();
    assert_eq!(goal_now(&sup), Value::Null);
    let stop = json!({ "repoPath": fx.repo, "id": agent });
    call(&sup, "agent/stop", &stop).unwrap();
    wait_for_no_agent(&sup);
    println!("test a_proposed_plan_waits_for_the_user ... ok");
}

/// A plan from the project's chat: its AI hears once that a task failed, and
/// its next text for that task starts an agent only after the user's yes.
pub fn the_projects_chat_hears_that_its_plan_failed() {
    let fx = project();
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor_with(&exe, &json!({ "teams": true }), &json!({}));
    let turn = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT, "prompt": TEAM_PLAN_PROMPT });
    let told = call(&sup, "agent/prompt", &turn).unwrap()["text"].clone();
    assert!(told.as_str().unwrap().contains("goal-1"), "{told}");
    let draft = goal_now(&sup);
    assert_eq!(
        (&draft["state"], &draft["by"]),
        (&json!("draft"), &json!(PROJECT_CHAT))
    );
    on(&sup, "team/approve", &json!({ "hash": draft["hash"] })).unwrap();

    let goal = wait_until(&sup, |goal| task_now(goal, NEVER)["fix"].is_string());
    let task = task_now(&goal, NEVER);
    assert_eq!(task["state"], "stuck", "nothing starts by itself");
    assert_eq!(task["goal"], "Make never answer 1");
    let start = Instant::now();
    let answers = loop {
        if let Some(answers) = the_woken_answer(&sup, &fx) {
            break answers;
        }
        assert!(start.elapsed() < STALL_LIMIT, "nobody can read its answer");
        std::thread::sleep(LOOK_EVERY);
    };
    assert!(answers[0].contains("waits for the user"), "{answers:?}");
    assert!(answers[1].contains("nothing new"), "{answers:?}");
    assert!(answers[2].contains("no message"), "{answers:?}");

    let on_task = |hash: &Value| json!({ "task": NEVER, "hash": hash });
    on(&sup, "team/use_fix", &on_task(&json!("other"))).unwrap_err();
    on(&sup, "team/use_fix", &on_task(&task["fix"])).unwrap();
    let goal = wait_until(&sup, |goal| task_now(goal, NEVER)["state"] == "working");
    assert_eq!(task_now(&goal, NEVER)["goal"], NEW_GOAL);
    // It fails again, and only the user is told.
    let goal = wait_until(&sup, |goal| task_now(goal, NEVER)["state"] == "stuck");
    assert_eq!(task_now(&goal, NEVER)["fix"], Value::Null);
    on(&sup, "team/stop", &json!({})).unwrap();
    wait_for_no_agent(&sup);
    println!("test the_projects_chat_hears_that_its_plan_failed ... ok");
}

/// Keeps what the kept turns of the chat say.
#[derive(Default)]
struct Heard(Vec<(String, String)>);

impl PeerAsk for Heard {
    fn ask(&mut self, _: &str, _: &Value, _: Duration) -> Option<Value> {
        None
    }

    fn notify(&mut self, _: &str, params: &Value) {
        if let (Some(kind), Some(text)) = (params["kind"].as_str(), params["text"].as_str()) {
            self.0.push((kind.to_owned(), text.to_owned()));
        } else if let Some(text) = params["result"]["text"].as_str() {
            self.0.push(("text".to_owned(), text.to_owned()));
        }
    }
}

/// The answer of the chat that nobody wrote to, as a Ruvi hears it.
fn the_woken_answer(sup: &Supervisor, fx: &Fixture) -> Option<Vec<String>> {
    let list = call(sup, "agent/list", &Value::Null).unwrap();
    if list["woken"] != json!([fx.repo]) {
        return None;
    }
    let its = json!({ "repoPath": fx.repo, "id": PROJECT_CHAT });
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "turn/watch", "params": its });
    let mut heard = Heard::default();
    sup.handle_request_with(&msg, Some(&mut heard)).unwrap();
    let of = |kind: &str| {
        let its = heard.0.iter().filter(move |(of, _)| of == kind);
        its.map(|(_, text)| text.as_str()).collect::<String>()
    };
    assert_eq!(
        of(WOKE_OUTPUT),
        "The agents gave up on never in the plan \"Answer everywhere\""
    );
    assert!(of(OPENED_OUTPUT).contains("plan:goal-1"), "{:?}", heard.0);
    let answers = of("text");
    Some(serde_json::from_str(&answers).unwrap_or_else(|_| panic!("{answers}")))
}
