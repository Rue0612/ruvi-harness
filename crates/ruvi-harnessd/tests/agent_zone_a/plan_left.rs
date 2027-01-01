//! `plan/left` end to end, on the fake driver: what is left of the plan is
//! asked in an empty zone, and no turn runs for it.

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{BACKEND, LOGIN_TARGET, call};

/// More than a week away in any year that runs this test.
const LATER: u64 = 4_102_488_000;

/// What the fake driver answers: the name says what it sees.
pub fn usage() -> Value {
    let home = std::env::home_dir().unwrap();
    let login = home.join(LOGIN_TARGET).exists();
    let name = format!("login {login}");
    json!({ "plan": { "name": name, "limits": [
        { "name": "Day", "usedPercent": 38, "renewsAt": LATER },
        { "name": "Week", "usedPercent": 91, "renewsAt": null },
    ] } })
}

/// For an agent that somebody signed in for.
pub fn is_asked_with_the_login(sup: &Supervisor) {
    let left = call(sup, "plan/left", &Value::Null).unwrap();
    let plan = &left["plans"][0];
    assert_eq!(plan["agent"], BACKEND, "{left}");
    assert_eq!(plan["name"], "login true", "{left}");
    assert_eq!(plan["limits"][0]["leftPercent"], 62);
    assert!(plan["limits"][0]["renews"].is_string(), "{left}");
    assert_eq!(plan["limits"][1]["leftPercent"], 9);
    assert_eq!(plan["limits"][1]["renews"], Value::Null);
}

/// Nobody is signed in any more: the last answer is not told again.
pub fn is_gone_with_the_login(sup: &Supervisor) {
    let left = call(sup, "plan/left", &Value::Null);
    assert_eq!(left, Ok(json!({ "plans": [] })));
}
