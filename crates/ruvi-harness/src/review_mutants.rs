//! Mutation testing from the review map (`docs/reviewer-design.md` §3): its
//! key "Test the tests" runs `review/mutants`, and each broken function says
//! on its box what that showed. Each costs a build.

use ruvi_harnessd::walkthrough::{MUTATE_HINT, SUMMARY_NODE_ID};
use serde_json::{Value, json};

use crate::daemon::DaemonClient;
use crate::review_checks::{Nodes, OpenMap, Reviewed, add_tag, add_to_line, box_of};
use crate::review_words::with_fact;

/// Daemon method that runs the mutants.
const REVIEW_MUTANTS: &str = "review/mutants";
/// What the bar says of the key while the daemon works.
const RUNNING_HINT: &str = "testing the tests…";
/// The same after a run that broke no function, whose reason is on the
/// map's first box.
const NOTHING_HINT: &str = "test the tests (nothing ran: see the first box)";
/// What the box of a function says after a run, and its style.
const UNNOTICED: (&str, &str) = (" · no test notices", "risk");
const PROTECTED: (&str, &str) = (" · tests protect it", "ok");
/// Filter tag of risk nodes.
const RISK_TAG: &str = "risk";

/// Breaks the changed functions of `work` and shows on `map` what the tests
/// noticed.
pub(crate) async fn run(map: &OpenMap, work: &Reviewed) {
    map.show(|_| ()).await;
    let (socket, mut params) = (work.target.socket.clone(), work.params());
    params["run"] = json!(map.run);
    let call = move || DaemonClient::new(socket).call(REVIEW_MUTANTS, &params);
    let answer = match tokio::task::spawn_blocking(call).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(err)) => did_not_run(&err),
        Err(err) => did_not_run(&err),
    };
    map.show(|open| open.mutants = Some(answer)).await;
}

fn did_not_run(why: &dyn std::fmt::Display) -> Value {
    json!({ "errors": [format!("mutation testing did not run: {why}")] })
}

/// What the bar says of the key, after `answer` or while it `runs`.
pub(crate) fn hint(runs: bool, answer: Option<&Value>) -> &'static str {
    let none = |answer: &Value| answer["results"].as_array().is_none_or(Vec::is_empty);
    match answer {
        _ if runs => RUNNING_HINT,
        Some(answer) if none(answer) => NOTHING_HINT,
        _ => MUTATE_HINT,
    }
}

/// Puts `answer` on the boxes it is about: each function's, and the first
/// one, which has the summary and any errors.
pub(crate) fn add_to(answer: &Value, nodes: &Nodes, found: &mut Nodes) {
    for result in answer["results"].as_array().into_iter().flatten() {
        let id = result["node"].as_str().unwrap_or_default();
        if let Some(node) = box_of(id, nodes, found) {
            add_result(node, result);
        }
    }
    let errors = answer["errors"].as_array().into_iter().flatten();
    let lines = std::iter::once(&answer["summary"]).chain(errors);
    let lines: Vec<&str> = lines.filter_map(Value::as_str).collect();
    if let Some(first) = box_of(SUMMARY_NODE_ID, nodes, found) {
        add_fact(first, &lines.join(" "));
    }
}

/// Puts the checked `fact` in the text of `node`.
pub(crate) fn add_fact(node: &mut Value, fact: &str) {
    let body = with_fact(node["body"].as_str().unwrap_or_default(), fact);
    node["body"] = json!(body);
}

/// Puts the `result` of breaking a function on its `node`.
fn add_result(node: &mut Value, result: &Value) {
    add_fact(node, result["sentence"].as_str().unwrap_or_default());
    if result["risk"] == true {
        add_to_line(node, UNNOTICED.0, UNNOTICED.1);
        node["kind"] = json!("risk");
        add_tag(node, RISK_TAG);
    } else if result["caught"] == true {
        add_to_line(node, PROTECTED.0, PROTECTED.1);
    }
}
