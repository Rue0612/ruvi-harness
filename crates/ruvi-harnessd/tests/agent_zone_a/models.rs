//! The AI model an agent runs: chosen for chats, for one agent alone, and
//! kept with its chat.

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::saved_chats::{NOTE, REMEMBER_PROMPT, ask, on};
use super::{BACKEND, Fixture, call, start_agent};

const SMALL: &str = "small";
const LARGE: &str = "large";
/// One the fake driver lists but doesn't open.
pub const REFUSED: &str = "refused";

/// Set for a driver that must be asked without the user's files.
pub const BARE_ENV: &str = "RUVI_AGENT_TEST_BARE";

/// The exact model the fake driver names behind `SMALL`.
const SMALL_EXACT: &str = "small-1";

/// A driver that never ran says its models when asked, confined and without
/// the user's login.
pub fn a_driver_is_asked_for_its_models(fx: &Fixture) {
    const NEVER_RAN: &str = "never-ran";
    let exe = std::env::current_exe().unwrap();
    let mut agent = fx.agent(&exe);
    agent["env"][BARE_ENV] = json!("1");
    let agents = json!({ "agents": { NEVER_RAN: agent } });
    let sup = fx.supervisor_with(&exe, &agents, &json!({}));
    let list = call(&sup, "model/list", &json!({ "ask": true })).unwrap();
    let listed = list["agents"].as_array().unwrap();
    let asked = listed
        .iter()
        .find(|agent| agent["id"] == NEVER_RAN)
        .unwrap();
    let resolved = json!({ SMALL: SMALL_EXACT });
    let expected =
        json!({ "id": NEVER_RAN, "models": [SMALL, LARGE, REFUSED], "resolved": resolved });
    assert_eq!(asked, &expected);
    println!("test a_driver_is_asked_for_its_models ... ok");
}

/// What the fake driver says it can do.
pub fn capabilities() -> Value {
    let mut models = [SMALL, LARGE, REFUSED].map(|id| json!({ "id": id, "label": id }));
    models[0]["resolved_model"] = json!(SMALL_EXACT);
    json!({ "protocolVersion": 1, "models": models, "supportsPlanUsage": true })
}

fn change(sup: &Supervisor, fx: &Fixture, id: &str, model: &str) -> Result<Value, String> {
    let params = json!({ "repoPath": fx.repo, "id": id, "model": model });
    call(sup, "agent/model", &params)
}

fn listed(sup: &Supervisor, id: &str) -> Value {
    let list = call(sup, "agent/list", &Value::Null).unwrap();
    let agents = list["agents"].as_array().unwrap();
    agents.iter().find(|agent| agent["id"] == id).unwrap()["model"].clone()
}

pub fn an_agent_runs_the_model_chosen_for_it(fx: &Fixture) {
    let exe = std::env::current_exe().unwrap();
    let sup = fx.supervisor(&exe);
    let choice = json!({ "agent": BACKEND, "model": SMALL });
    let set = json!({ "for": "default", "choice": choice });
    call(&sup, "model/set", &set).unwrap();
    let id = start_agent(&sup, fx);
    let list = call(&sup, "model/list", &Value::Null).unwrap();
    assert_eq!(
        list["agents"][0]["models"],
        json!([SMALL, LARGE, REFUSED]),
        "the agent told them as it started"
    );
    // Before its first turn there is no session, so it starts again.
    change(&sup, fx, &id, LARGE).unwrap();
    assert_eq!(listed(&sup, &id), LARGE);
    change(&sup, fx, &id, SMALL).unwrap();
    let first = ask(&sup, fx, &id);
    assert_eq!(
        (&first["model"], &first["resumed"]),
        (&json!(SMALL), &json!(null))
    );

    // Its next turn has the new model and goes on with the same session.
    change(&sup, fx, &id, LARGE).unwrap();
    assert_eq!(listed(&sup, &id), LARGE);
    let next = ask(&sup, fx, &id);
    assert_eq!(
        (&next["model"], &next["resumed"]),
        (&json!(LARGE), &json!("s-1"))
    );

    // One that doesn't open is told once, and the agent keeps what it had.
    change(&sup, fx, &id, REFUSED).unwrap();
    let params = json!({ "repoPath": fx.repo, "id": id, "prompt": "go on" });
    let refused = call(&sup, "agent/prompt", &params).unwrap_err();
    assert!(refused.contains(REFUSED), "{refused}");
    assert_eq!(listed(&sup, &id), LARGE);
    assert_eq!(ask(&sup, fx, &id)["model"], LARGE);
    on(&sup, fx, "agent/stop", &id).unwrap();

    // Its own model stays with its chat, and a new agent has the default.
    let sup = fx.supervisor(&exe);
    on(&sup, fx, "chat/continue", &id).unwrap();
    assert_eq!(ask(&sup, fx, &id)["model"], LARGE);
    let other = start_agent(&sup, fx);
    assert_eq!(ask(&sup, fx, &other)["model"], SMALL);
    for id in [id, other] {
        on(&sup, fx, "agent/stop", &id).unwrap();
    }
    call(&sup, "model/set", &json!({ "for": "default" })).unwrap();
    println!("test an_agent_runs_the_model_chosen_for_it ... ok");
}

/// Another agent takes over: it reads the chat, never the memory of the one
/// before it. When it can't start, the one before it comes back.
pub fn another_agent_takes_over(fx: &Fixture) {
    const OTHER: &str = "other";
    const BROKEN: &str = "broken";
    let exe = std::env::current_exe().unwrap();
    let (mut other, mut broken) = (fx.agent(&exe), fx.agent(&exe));
    other["max_session_tokens"] = json!(1_000_000);
    broken["command"] = json!(["/nonexistent/driver"]);
    let agents = json!({ "agents": { BACKEND: fx.agent(&exe), OTHER: other, BROKEN: broken } });
    let sup = fx.supervisor_with(&exe, &agents, &json!({}));
    let id = start_agent(&sup, fx);
    let change = |agent: &str| {
        let params = json!({ "repoPath": fx.repo, "id": id, "agent": agent });
        call(&sup, "agent/model", &params)
    };
    assert_eq!(ask(&sup, fx, &id)["memory"], "");
    let said = json!([{ "writer": "a", "block": 1, "kind": "user", "text": REMEMBER_PROMPT }]);
    let save = json!({ "repoPath": fx.repo, "id": id, "blocks": said });
    call(&sup, "chat/save", &save).unwrap();

    let refused = change(BROKEN).unwrap_err();
    assert!(refused.contains("`fake` goes on"), "{refused}");
    let back = ask(&sup, fx, &id);
    assert_eq!(
        (&back["memory"], &back["resumed"]),
        (&json!(NOTE), &json!("s-1"))
    );

    change(OTHER).unwrap();
    let list = call(&sup, "agent/list", &Value::Null).unwrap();
    assert_eq!(list["agents"][0]["backend"], OTHER, "{list}");
    let new = ask(&sup, fx, &id);
    let seen = (&new["memory"], &new["resumed"], &new["told"]);
    assert_eq!(seen, (&json!(""), &json!(null), &json!(true)));
    on(&sup, fx, "agent/stop", &id).unwrap();
    on(&sup, fx, "chat/continue", &id).unwrap();
    let later = ask(&sup, fx, &id);
    let seen = (&later["memory"], &later["resumed"], &later["told"]);
    assert_eq!(seen, (&json!(NOTE), &json!("s-1"), &json!(false)));
    on(&sup, fx, "agent/stop", &id).unwrap();
    println!("test another_agent_takes_over ... ok");
}
