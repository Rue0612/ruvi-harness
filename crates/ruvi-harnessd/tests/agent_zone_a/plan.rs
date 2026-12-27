//! A plan that runs out on an account that can go on for money: no turn
//! reaches the driver without the user's yes (decision `0075`).

use serde_json::{Value, json};

use super::{BACKEND, Fixture, call, start_agent};

/// The plan of a turn with this prompt is out.
pub const PLAN_PROMPT: &str = "use the plan";
/// What the driver says each time a turn reaches it.
const REACHED: &str = "reached";
const HOUR_SECS: u64 = 3_600;

/// The driver's side: ends the turn, unless it may cost money. Returns the
/// stop reason.
pub fn turn(msg: &Value, emit: &mut dyn FnMut(Value)) -> &'static str {
    emit(json!({ "type": "text_delta", "text": REACHED }));
    if msg["params"]["extraUsage"] == true {
        return "end_turn";
    }
    emit(
        json!({ "type": "quota_exhausted", "provider_id": BACKEND, "reason": "limit reached",
            "retry_after_secs": HOUR_SECS, "http_status": 429, "extra_usage": true }),
    );
    "quota_exhausted"
}

pub fn nothing_is_paid_without_a_yes(fx: &Fixture) {
    let sup = fx.supervisor(&std::env::current_exe().unwrap());
    let id = start_agent(&sup, fx);
    let prompt = json!({ "repoPath": fx.repo, "id": id, "prompt": PLAN_PROMPT });
    let said = || {
        let turn = call(&sup, "agent/prompt", &prompt).unwrap();
        (turn["planIsOut"] == true, turn["text"].clone())
    };
    let answer = |answer: &str| {
        let params = json!({ "agent": BACKEND, "answer": answer });
        call(&sup, "plan/answer", &params)
    };
    let plan = || call(&sup, "agent/list", &json!({})).unwrap()["plans"][0].clone();

    assert_eq!(said(), (true, json!(REACHED)));
    assert_eq!(plan()["extraUsage"], true);
    assert_eq!(plan()["answer"], Value::Null);
    let renews = plan()["renews"].as_str().unwrap().to_owned();
    assert!(renews.starts_with("at "), "{renews}");
    assert_eq!(said(), (true, json!("")), "the driver is not asked again");
    answer("wait").unwrap();
    assert_eq!(said(), (true, json!("")), "waiting is no yes to pay");
    assert!(answer("now").is_err(), "it would cost money");

    answer("extra").unwrap();
    assert_eq!(said(), (false, json!(REACHED)));
    assert_eq!(said(), (false, json!(REACHED)), "until the plan renews");
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    std::fs::remove_file(fx.data.join("plan-limits.json")).unwrap();
    println!("test nothing_is_paid_without_a_yes ... ok");
}
