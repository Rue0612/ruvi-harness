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

fn save_chat(fx: &Fixture, id: &str, title: &str, last_used: u64, reviewed: Option<String>) {
    use crate::chats::{Chat, Talk, WhyUnread, WorksFor};

    let key = ChatKey::new(&fx.repo, id).unwrap();
    let chat = Chat {
        id: id.to_owned(),
        backend: "claude".to_owned(),
        session_id: format!("s-{id}"),
        title: Some(title.to_owned()),
        last_used,
        remade: false,
        reviewed,
        reviewed_test: false,
        model: None,
        unread: false,
        memory: 0,
        why_unread: WhyUnread::default(),
        works_for: WorksFor::default(),
        plan_task: None,
        talk: Talk::default(),
        opened: None,
    };
    fx.sup
        .chats
        .store(&fx.sup.chats.hold(&key).unwrap(), &chat)
        .unwrap();
}

fn count_git_cmd(calls: &[Vec<String>], subcmd: &str) -> usize {
    calls
        .iter()
        .filter(|args| args.first().map(String::as_str) == Some(subcmd))
        .count()
}

#[test]
fn many_clean_saved_chats_hoist_shared_git_queries_and_scale_linearly() {
    use crate::chats::now;

    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let base_time = now();

    // 12 saved chats: 4 untouched (1..=4), 3 reviewed (5..=7), 3 unreviewed (8..=10),
    // 1 dirty (11), 1 missing worktree with committed work (12), plus 1 team chat (13)
    // and 1 broken start ref (14) that must not hide other waiting chats.
    for index in 1..=14u64 {
        let id = format!("claude-{index}");
        let own = store.get_or_remake(&id, || store.head()).unwrap().0;
        let mut reviewed = None;
        if (5..=10).contains(&index) || index == 12 {
            std::fs::write(
                own.path.join(format!("f_{index}.rs")),
                format!("fn f{index}() {{}}\n"),
            )
            .unwrap();
            fx.call("worktree/checkpoint", &json!({ "id": id }))
                .unwrap();
            if (5..=7).contains(&index) {
                reviewed = Some(git(&own.path, &["rev-parse", "HEAD"]).trim().to_owned());
            }
            if index == 12 {
                std::fs::remove_dir_all(&own.path).unwrap();
            }
        } else if index == 11 || index == 13 {
            std::fs::write(own.path.join("dirty.rs"), "fn dirty() {}\n").unwrap();
        } else if index == 14 {
            git(
                store.common_dir(),
                &["update-ref", "-d", &format!("refs/ruvi/start/{id}")],
            );
        }
        save_chat(
            &fx,
            &id,
            &format!("Chat {index}"),
            base_time + index,
            reviewed,
        );
        if index == 13 {
            fx.sup.mark_team(&ChatKey::new(&fx.repo, &id).unwrap());
        }
    }

    let (result, calls) = crate::git::trace::capture(|| waiting(&fx));
    // Ordered last-used first: 12 (missing+committed), 11 (dirty), 10, 9, 8 (unreviewed).
    let expected = vec![
        json!({ "id": "claude-12", "title": "Chat 12" }),
        json!({ "id": "claude-11", "title": "Chat 11" }),
        json!({ "id": "claude-10", "title": "Chat 10" }),
        json!({ "id": "claude-9", "title": "Chat 9" }),
        json!({ "id": "claude-8", "title": "Chat 8" }),
    ];
    assert_eq!(result, expected);

    // Shared repository queries run exactly once per RPC.
    assert_eq!(count_git_cmd(&calls, "worktree"), 1);
    assert_eq!(count_git_cmd(&calls, "for-each-ref"), 1);
    let head_lookups = calls
        .iter()
        .filter(|args| args.as_slice() == ["rev-parse", "--verify", "HEAD^{commit}"])
        .count();
    assert_eq!(head_lookups, 1);
    // Dirty-check fast path never scans the index.
    assert_eq!(count_git_cmd(&calls, "ls-files"), 0);
    // Untouched (4) and reviewed (3) chats short-circuit without `rev-list`;
    // only the 3 clean unreviewed + 1 missing committed chat run `rev-list`.
    assert_eq!(count_git_cmd(&calls, "rev-list"), 4);
}
