//! An agent that says its work is for a pull request.

use super::*;
use crate::agent_turn_facts::TurnFacts;

struct NoTools;

impl AgentToolService for NoTools {
    fn handle(&self, _: &McpCaller, _: &Value) -> Option<Value> {
        Some(json!({ "result": { "tools": [] } }))
    }
}

/// What a call in a turn of `mode` answers, and the facts it leaves.
fn call(mode: ExecutionMode) -> (Value, TurnFacts) {
    let (turn, stats) = (TurnMode::default(), Arc::new(AgentStats::disabled()));
    turn.set(mode);
    let tools = WithPullRequests::new(Arc::new(NoTools), Arc::new(turn), Arc::clone(&stats));
    let params = json!({ "name": TOOL_PROPOSE_PULL_REQUEST, "arguments": {} });
    let message = json!({ "id": 1, "method": TOOLS_CALL, "params": params });
    let answer = tools.handle(&McpCaller::new("a-1"), &message).unwrap();
    (answer["result"].clone(), stats.take_facts())
}

#[test]
fn a_turn_that_can_write_notes_it_and_says_that_nothing_was_sent() {
    let (answer, facts) = call(ExecutionMode::Build);
    assert_eq!(answer, tool_text(NOTED));
    assert!(facts.for_pull_request);
}

/// Also between turns, when the mode is Plan again.
#[test]
fn a_turn_that_only_plans_is_refused() {
    let (answer, facts) = call(ExecutionMode::Plan);
    assert_eq!(answer, tool_error(PLAN_REFUSAL));
    assert!(!facts.for_pull_request);
}

#[test]
fn the_tool_is_on_the_list() {
    let stats = Arc::new(AgentStats::disabled());
    let tools = WithPullRequests::new(Arc::new(NoTools), Arc::default(), stats);
    let message = json!({ "id": 1, "method": TOOLS_LIST });
    let answer = tools.handle(&McpCaller::new("a-1"), &message).unwrap();
    let listed = &answer["result"]["tools"][0];
    assert_eq!(listed["name"], TOOL_PROPOSE_PULL_REQUEST);
}

/// A later turn without it takes it back, and no other chat has it.
#[test]
fn a_wish_counts_for_one_review_of_its_own_chat() {
    let wishes = PullWishes::default();
    let key = |id| ChatKey::new(std::path::Path::new("/p"), id).unwrap();
    wishes.note(&key("a-1"), true);
    assert!(!wishes.take(&key("b-1")));
    assert!(wishes.take(&key("a-1")));
    assert!(!wishes.take(&key("a-1")));
    wishes.note(&key("a-1"), true);
    wishes.note(&key("a-1"), false);
    assert!(!wishes.take(&key("a-1")));
}
