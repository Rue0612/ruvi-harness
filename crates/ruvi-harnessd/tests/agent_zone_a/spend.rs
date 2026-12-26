//! Spend caps end to end, on the fake driver.

use ruvi_harnessd::supervisor::Supervisor;
use serde_json::{Value, json};

use super::{COST_MICROS, FAIL_PROMPT, Fixture, SILENT_PROMPT, USAGE_TOKENS, call, start_agent};

/// The spend cap must stop an agent that is already running, not only refuse
/// new ones: the turn that reaches the cap ends normally and reports it, and
/// the next prompt never reaches the driver.
pub fn a_tripped_spend_cap_refuses_the_next_prompt(fx: &Fixture) {
    let sup = fx.supervisor_with(
        &std::env::current_exe().unwrap(),
        &json!({ "max_session_tokens": USAGE_TOKENS }),
        &json!({}),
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

/// A supervisor whose only agent table has `cap`, and a global cap far above.
fn capped(fx: &Fixture, cap: &Value) -> Supervisor {
    fx.supervisor_with(&std::env::current_exe().unwrap(), &json!({}), cap)
}

fn prompt(sup: &Supervisor, fx: &Fixture, id: &str, text: &str) -> Result<Value, String> {
    let params = json!({ "repoPath": fx.repo, "id": id, "prompt": text });
    call(sup, "agent/prompt", &params)
}

fn stop(sup: &Supervisor, fx: &Fixture, id: &str) {
    let params = json!({ "repoPath": fx.repo, "id": id });
    call(sup, "agent/stop", &params).unwrap();
}

/// The cap is per running agent: one agent reaching it leaves another agent
/// of the same table able to work.
pub fn each_agent_has_its_own_cap(fx: &Fixture) {
    let sup = capped(fx, &json!({ "max_session_cost_micros": COST_MICROS }));
    let first = start_agent(&sup, fx);
    let second = start_agent(&sup, fx);

    let turn = prompt(&sup, fx, &first, "check").unwrap();
    let problem = turn["quotaProblem"].as_str().unwrap_or_default();
    assert!(problem.contains("reached its cost limit"), "{turn}");
    assert!(problem.contains("spending limits"), "{turn}");
    assert!(!problem.contains("micro-USD"), "{turn}");
    let err = prompt(&sup, fx, &first, "check").expect_err("past its cap");
    assert!(err.contains(&format!("agent `{first}` reached")), "{err}");
    prompt(&sup, fx, &second, "check").expect("the other agent has its own budget");

    stop(&sup, fx, &first);
    stop(&sup, fx, &second);
    println!("test each_agent_has_its_own_cap ... ok");
}

/// Usage reported by a turn that then fails was still spent.
pub fn a_failed_turn_still_counts(fx: &Fixture) {
    let sup = capped(fx, &json!({ "max_session_tokens": USAGE_TOKENS }));
    let id = start_agent(&sup, fx);

    prompt(&sup, fx, &id, FAIL_PROMPT).expect_err("the turn fails");
    let status = call(&sup, "daemon/status", &Value::Null).unwrap();
    assert_eq!(
        status["quotaSnapshot"]["usage"]["tokens_used"], USAGE_TOKENS,
        "{status}"
    );
    let err = prompt(&sup, fx, &id, "check").expect_err("the failed turn counted");
    assert!(err.contains("reached its token limit"), "{err}");

    stop(&sup, fx, &id);
    println!("test a_failed_turn_still_counts ... ok");
}

/// A cap the daemon cannot enforce stops the agent instead of being ignored.
pub fn a_capped_agent_that_reports_nothing_is_refused(fx: &Fixture) {
    let sup = capped(fx, &json!({ "max_session_tokens": USAGE_TOKENS * 100 }));
    let id = start_agent(&sup, fx);

    let turn = prompt(&sup, fx, &id, SILENT_PROMPT).unwrap();
    let problem = turn["quotaProblem"].as_str().unwrap_or_default();
    assert!(problem.contains("reported no token count"), "{turn}");
    let err = prompt(&sup, fx, &id, "check").expect_err("unmetered agent");
    assert!(err.contains("cannot be enforced"), "{err}");

    stop(&sup, fx, &id);
    println!("test a_capped_agent_that_reports_nothing_is_refused ... ok");
}

/// Crossing 80% of a cap is told in the turn that crosses it, and only there.
pub fn a_soft_warning_is_told_once(fx: &Fixture) {
    let cap = USAGE_TOKENS * 100 / 85;
    let sup = capped(fx, &json!({ "max_session_tokens": cap * 2 }));
    let id = start_agent(&sup, fx);
    let first = prompt(&sup, fx, &id, "check").unwrap();
    assert_eq!(first["quotaWarnings"], json!([]), "{first}");
    stop(&sup, fx, &id);

    let sup = capped(fx, &json!({ "max_session_tokens": cap }));
    let id = start_agent(&sup, fx);
    let turn = prompt(&sup, fx, &id, "check").unwrap();
    let warning = turn["quotaWarnings"][0].as_str().unwrap_or_default();
    assert!(warning.contains("takes no more prompts"), "{turn}");
    let again = prompt(&sup, fx, &id, SILENT_PROMPT).unwrap();
    assert_eq!(again["quotaWarnings"], json!([]), "{again}");
    stop(&sup, fx, &id);
    println!("test a_soft_warning_is_told_once ... ok");
}

/// The user raises the limit of an agent that stopped at it, and it goes on
/// at once, without a restart.
pub fn a_raised_limit_counts_at_once(fx: &Fixture) {
    let sup = capped(fx, &json!({ "max_session_cost_micros": COST_MICROS }));
    let id = start_agent(&sup, fx);
    prompt(&sup, fx, &id, "check").unwrap();
    prompt(&sup, fx, &id, "check").expect_err("past its limit");

    let params = json!({
        "for": "agent",
        "repoPath": fx.repo,
        "id": id,
        "figure": "cost",
        "cap": COST_MICROS * 10,
    });
    let told = call(&sup, "limit/set", &params).unwrap();
    assert_eq!(told["agent"]["cost"]["cap"], COST_MICROS * 10, "{told}");
    prompt(&sup, fx, &id, "check").expect("the limit was raised");

    stop(&sup, fx, &id);
    println!("test a_raised_limit_counts_at_once ... ok");
}
