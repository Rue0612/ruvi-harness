//! Spend caps end to end, on the fake driver.

use serde_json::{Value, json};

use super::{Fixture, USAGE_TOKENS, call, start_agent};

/// The spend cap must stop an agent that is already running, not only refuse
/// new ones: the turn that reaches the cap ends normally and reports it, and
/// the next prompt never reaches the driver.
pub fn a_tripped_spend_cap_refuses_the_next_prompt(fx: &Fixture) {
    let sup = fx.supervisor_with(
        &std::env::current_exe().unwrap(),
        &json!({ "max_session_tokens": USAGE_TOKENS }),
    );
    let id = start_agent(&sup, fx);
    let params = json!({ "repoPath": fx.repo, "id": id, "prompt": "check" });

    let turn = call(&sup, "agent/prompt", &params).unwrap();
    let problem = turn["quotaProblem"].as_str().unwrap_or_default();
    assert!(problem.contains("token budget exceeded"), "{turn}");

    let err = call(&sup, "agent/prompt", &params).expect_err("prompt past the cap");
    assert!(err.contains("token budget exceeded"), "{err}");
    let status = call(&sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(
        status["quotaSnapshot"]["usage"]["tokens_used"], USAGE_TOKENS,
        "the refused prompt spent nothing: {status}"
    );
    call(
        &sup,
        "agent/stop",
        &json!({ "repoPath": fx.repo, "id": id }),
    )
    .unwrap();
    println!("test a_tripped_spend_cap_refuses_the_next_prompt ... ok");
}
