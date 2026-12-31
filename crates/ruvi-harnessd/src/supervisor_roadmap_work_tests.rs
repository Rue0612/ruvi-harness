use std::sync::Barrier;
use std::thread;

use collective::plan::Plan;
use collective::roadmap::Roadmap;
use collective::team::Team;
use serde_json::{Value, json};

use crate::chats::WorksFor;
use crate::project_chat::PROJECT_CHAT;
use crate::project_chat::opened::Ended;
use crate::supervisor::INVALID_PARAMS;
use crate::team_goals::NewGoal;
use crate::test_agent::{Fixture, ID, fixture};

/// How often two windows ask together.
const ROUNDS: usize = 10;

fn plan(fx: &Fixture) -> Value {
    fx.call("roadmap/read", &json!({})).unwrap()
}

/// The ids of the example's tasks, now in the plan.
fn written(fx: &Fixture) -> Vec<String> {
    let new = json!({ "text": Roadmap::EXAMPLE, "from": "" });
    let tasks = fx.call("roadmap/write", &new).unwrap()["tasks"].take();
    let id = |task: &Value| task["task"]["id"].as_str().unwrap().to_owned();
    tasks.as_array().unwrap().iter().map(id).collect()
}

fn agent() -> Value {
    json!({ "agent": ID })
}

fn goal(fx: &Fixture) -> String {
    let plan = Plan::from_toml(include_str!("../../collective/src/plan/example.toml")).unwrap();
    let new = NewGoal {
        repo_root: fx.repo.clone(),
        backend: "claude".to_owned(),
        team: Team::new(plan).unwrap(),
        max_tokens: None,
        area: None,
    };
    fx.sup.goals.add(new).unwrap()
}

/// What `agent/list` says of the first one in `list`.
fn listed(fx: &Fixture, list: &str) -> Value {
    fx.call("agent/list", &json!({})).unwrap()[list][0]["planTask"].take()
}

#[test]
fn an_agent_keeps_its_task_with_its_chat_and_the_plan_does_not_say_it() {
    let fx = fixture();
    let ids = written(&fx);
    let before = plan(&fx);
    let _slot = fx.attach_running_agent();
    assert_eq!(listed(&fx, "agents"), Value::Null);

    let link = |task: Value| fx.call("roadmap/link", &json!({ "worker": agent(), "task": task }));
    link(json!(ids[1])).unwrap();
    assert_eq!(listed(&fx, "agents"), ids[1]);
    let chats = fx.call("chat/list", &json!({})).unwrap();
    assert_eq!(chats["chats"][0]["planTask"], ids[1]);
    assert_eq!(plan(&fx), before);

    assert_eq!(link(json!("gone")).unwrap_err(), INVALID_PARAMS);
    assert_eq!(listed(&fx, "agents"), ids[1]);
    link(Value::Null).unwrap();
    assert_eq!(listed(&fx, "agents"), Value::Null);
}

#[test]
fn a_team_has_one_task_and_its_agents_have_none() {
    let fx = fixture();
    let ids = written(&fx);
    let goal = goal(&fx);
    let ask = json!({ "worker": { "goal": goal }, "task": ids[0] });
    fx.call("roadmap/link", &ask).unwrap();
    assert_eq!(listed(&fx, "goals"), ids[0]);

    let key = crate::chats::ChatKey::new(&fx.repo, ID).unwrap();
    let team = fx
        .sup
        .chats
        .change(&key, |chat| chat.works_for = WorksFor::Team);
    team.unwrap();
    for worker in [
        agent(),
        json!({ "agent": PROJECT_CHAT }),
        json!({ "goal": "goal-9" }),
    ] {
        let ask = json!({ "worker": worker, "task": ids[0], "name": "New" });
        for method in ["roadmap/link", "roadmap/keep"] {
            assert_eq!(fx.call(method, &ask).unwrap_err(), INVALID_PARAMS);
        }
    }
}

#[test]
fn work_outside_the_plan_enters_it_once_when_the_user_keeps_it() {
    let fx = fixture();
    let ids = written(&fx);
    let _slot = fx.attach_running_agent();
    let keep = |name: &str, team: Value| {
        let ask = json!({ "worker": agent(), "name": name, "stage": "Now", "team": team });
        fx.call("roadmap/keep", &ask)
    };
    let before = plan(&fx);
    assert_eq!(keep("Two\nlines", Value::Null).unwrap_err(), INVALID_PARAMS);
    assert_eq!(keep("Dates", json!("area-9")).unwrap_err(), INVALID_PARAMS);
    assert_eq!(plan(&fx), before);

    let kept = keep("Dates", Value::Null).unwrap();
    assert_eq!(plan(&fx), kept);
    let new = &kept["tasks"][ids.len()];
    assert_eq!(new["task"]["name"], "Dates");
    assert_eq!(new["status"], "doing");
    assert_eq!(listed(&fx, "agents"), new["task"]["id"]);

    assert_eq!(keep("Again", Value::Null).unwrap_err(), INVALID_PARAMS);
    // The user took it out of the plan, so the work is new again.
    let old = json!({ "text": before["text"], "from": kept["text"] });
    fx.call("roadmap/write", &old).unwrap();
    keep("Again", Value::Null).unwrap();
}

#[test]
fn two_windows_that_keep_the_same_work_make_one_task() {
    let fx = fixture();
    let _slot = fx.attach_running_agent();
    let both = Barrier::new(2);
    let keep = || {
        both.wait();
        let ask = json!({ "worker": agent(), "name": "Dates" });
        fx.call("roadmap/keep", &ask).is_ok()
    };
    for _ in 0..ROUNDS {
        let empty = json!({ "text": "", "from": plan(&fx)["text"] });
        fx.call("roadmap/write", &empty).unwrap();
        let kept = thread::scope(|scope| {
            let other = scope.spawn(keep);
            [keep(), other.join().unwrap()]
        });
        assert_eq!(kept.iter().filter(|kept| **kept).count(), 1);
        assert_eq!(plan(&fx)["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(listed(&fx, "agents"), plan(&fx)["tasks"][0]["task"]["id"]);
    }
}

#[test]
fn a_task_whose_work_cannot_be_linked_does_not_enter_the_plan() {
    let fx = fixture();
    let ids = written(&fx);
    let goal = goal(&fx);
    fx.sup.goals.freeze();
    let ask = json!({ "worker": { "goal": goal }, "name": "Dates" });
    assert_eq!(fx.call("roadmap/keep", &ask).unwrap_err(), INVALID_PARAMS);
    assert_eq!(plan(&fx)["tasks"].as_array().unwrap().len(), ids.len());
}

/// The project's chat opened it (decision `0117`): both are kept in one file.
#[test]
fn a_task_and_the_line_of_an_opened_agent_leave_each_other_alone() {
    let fx = fixture();
    let ids = written(&fx);
    let slot = fx.attach_running_agent();
    let agents = &fx.sup.project_chats.agents;
    agents.add(&slot.chat, &fx.repo, "part");
    let ends = || fx.sup.note_opened(&slot, &Err((-1, "x".to_owned())));
    let link = |task: &str| {
        let ask = json!({ "worker": agent(), "task": task });
        fx.call("roadmap/link", &ask).unwrap();
    };
    let kept = || {
        let chat = fx.sup.chats.load(&slot.chat).unwrap();
        (chat.opened.and_then(|its| its.ended), chat.plan_task)
    };
    link(&ids[0]);
    ends();
    assert_eq!(kept(), (Some(Ended::Failed), Some(ids[0].clone())));
    link(&ids[1]);
    assert_eq!(kept(), (Some(Ended::Failed), Some(ids[1].clone())));
    assert_eq!(agents.list(&fx.sup.agents).len(), 1);
}

/// The saved chat and goal bring it back after the daemon starts again.
#[test]
fn a_link_is_saved_with_the_work() {
    let fx = fixture();
    let ids = written(&fx);
    let goal = goal(&fx);
    for worker in [agent(), json!({ "goal": goal })] {
        let ask = json!({ "worker": worker, "task": ids[2] });
        fx.call("roadmap/link", &ask).unwrap();
    }
    let again = crate::supervisor::Supervisor::with_config(
        fx.sup.collective.data_dir().to_path_buf(),
        crate::config::HarnessConfig::default(),
    );
    let key = crate::chats::ChatKey::new(&fx.repo, ID).unwrap();
    let chat = again.chats.load(&key).unwrap();
    assert_eq!(chat.plan_task.as_ref(), Some(&ids[2]));
    again.goals.load(false).unwrap();
    let its = again.goals.look(&goal, |goal| goal.plan_task.clone());
    assert_eq!(its.flatten().as_ref(), Some(&ids[2]));
}
