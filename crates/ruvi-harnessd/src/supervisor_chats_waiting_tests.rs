//! Which chats wait for a review, over JSON-RPC.

use super::*;
use crate::chats::ChatKey;
use crate::test_agent::{Fixture, ID, fixture, git};

fn waiting(fx: &Fixture) -> Vec<Value> {
    let answer = fx.call("chat/waiting", &Value::Null).unwrap();
    answer["chats"].as_array().unwrap().clone()
}

/// The worktree of the fixture's chat.
fn worktree(fx: &Fixture) -> AgentWorktree {
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    store.get_or_remake(ID, || store.head()).unwrap().0
}

#[test]
fn work_waits_until_the_user_is_done_with_its_review() {
    let fx = fixture();
    assert_eq!(waiting(&fx), [] as [Value; 0], "it has no worktree");
    let own = worktree(&fx);
    assert_eq!(waiting(&fx), [] as [Value; 0], "it did nothing");

    // Ruvi closed before the turn ended, so nothing is committed.
    std::fs::write(own.path.join("new.rs"), "fn new() {}\n").unwrap();
    let due = [json!({ "id": ID, "title": "Fix the counter" })];
    assert_eq!(waiting(&fx), due);
    fx.call("worktree/checkpoint", &Value::Null).unwrap();
    assert_eq!(waiting(&fx), due);

    let head = git(&own.path, &["rev-parse", "HEAD"]);
    let head = head.trim();
    fx.call("chat/reviewed", &json!({ "head": head })).unwrap();
    assert_eq!(waiting(&fx), [] as [Value; 0]);
    std::fs::write(own.path.join("new.rs"), "fn newer() {}\n").unwrap();
    assert_eq!(waiting(&fx), due, "it went on after the review");
}

#[test]
fn a_chat_of_a_team_is_left_to_its_goal() {
    let fx = fixture();
    std::fs::write(worktree(&fx).path.join("new.rs"), "fn new() {}\n").unwrap();
    assert_eq!(waiting(&fx).len(), 1);
    fx.sup.mark_team(&ChatKey::new(&fx.repo, ID).unwrap());
    assert_eq!(waiting(&fx), [] as [Value; 0]);
}

#[test]
fn an_agent_waits_for_a_review_only_between_turns() {
    let fx = fixture();
    std::fs::write(worktree(&fx).path.join("new.rs"), "fn new() {}\n").unwrap();
    let slot = fx.attach_running_agent();
    assert_eq!(waiting(&fx).len(), 1);
    let turn = slot.activity.turn("again");
    assert_eq!(waiting(&fx), [] as [Value; 0]);
    drop(turn);
    assert_eq!(waiting(&fx).len(), 1);
}

/// The line of an agent that the project's chat opened says "review ready"
/// exactly while `chat/waiting` has its chat.
#[test]
fn the_line_of_an_opened_agent_agrees() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    fx.sup.project_chats.agents.add(&key, &fx.repo, "part");
    let own = worktree(&fx);
    let fork = git(&own.path, &["rev-parse", "HEAD"]);
    std::fs::write(own.path.join("new.rs"), "fn new() {}\n").unwrap();
    std::fs::write(own.path.join("two.rs"), "fn two() {}\n").unwrap();
    fx.call("worktree/checkpoint", &Value::Null).unwrap();
    let reviewed = |head: &str| {
        fx.call("chat/reviewed", &json!({ "head": head.trim() }))
            .unwrap();
        let line = fx.sup.project_chats.agents.list(&fx.sup.agents)[0].clone();
        (line["files"].as_u64().unwrap(), waiting(&fx).len())
    };
    // Ruvi says so when the review opens.
    assert_eq!(reviewed(&fork), (2, 1));
    let head = git(&own.path, &["rev-parse", "HEAD"]);
    assert_eq!(reviewed(&head), (0, 0));

    // After a no to all of it, a turn that changes nothing brings nothing back.
    let slot = fx.attach_running_agent();
    fx.sup.note_opened(&slot, &Err((-1, "x".to_owned())));
    let line = &fx.sup.project_chats.agents.list(&fx.sup.agents)[0];
    assert_eq!((line["files"].as_u64(), waiting(&fx).len()), (Some(0), 0));
    std::fs::write(own.path.join("two.rs"), "fn other() {}\n").unwrap();
    fx.sup.note_opened(&slot, &Err((-1, "x".to_owned())));
    let line = &fx.sup.project_chats.agents.list(&fx.sup.agents)[0];
    assert_eq!((line["files"].as_u64(), waiting(&fx).len()), (Some(1), 1));
}
