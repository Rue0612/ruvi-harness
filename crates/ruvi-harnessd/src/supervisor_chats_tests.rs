//! Tests for the saved chats over JSON-RPC, without an agent.

use std::path::Path;

use super::*;
use crate::config::HarnessConfig;
use crate::supervisor::{AGENT_ERROR, INVALID_PARAMS};
use crate::test_agent::{Fixture, ID, fixture, fixture_with_config, git};
use crate::worktrees::BRANCH_PREFIX;
use crate::worktrees::WorktreeStore;

#[test]
fn a_chat_is_saved_listed_read_and_deleted() {
    let fx = fixture();
    let blocks = json!([{ "writer": "a", "block": 1, "kind": "user", "text": "hi" }]);
    let saved = fx.call("chat/save", &json!({ "blocks": blocks }));
    assert_eq!(saved, Ok(json!({ "saved": true })));
    let list = fx.call("chat/list", &Value::Null).unwrap();
    let chat = &list["chats"][0];
    assert_eq!(chat["title"], "Fix the counter", "{list}");
    assert_eq!((&chat["id"], &chat["running"]), (&json!(ID), &json!(false)));
    assert_eq!(chat.get("sessionId"), None, "the client has no use for it");
    let read = fx.call("chat/read", &Value::Null);
    assert_eq!(read, Ok(json!({ "blocks": blocks, "next": null })));
    fx.call("chat/delete", &Value::Null).unwrap();
    let list = fx.call("chat/list", &Value::Null);
    assert_eq!(list, Ok(json!({ "chats": [] })));
    let late = fx.call("chat/save", &json!({ "blocks": blocks }));
    assert_eq!(late, Ok(json!({ "saved": false })));
    assert_eq!(fx.call("chat/read", &Value::Null), Err(CHAT_ERROR));
}

#[test]
fn a_chat_in_use_is_neither_deleted_nor_continued() {
    let fx = fixture();
    let key = ChatKey::new(&fx.repo, ID).unwrap();
    let hold = fx.sup.chats.hold(&key).unwrap();
    for method in ["chat/delete", "chat/continue"] {
        assert_eq!(fx.call(method, &Value::Null), Err(CHAT_ERROR), "{method}");
    }
    drop(hold);
    assert!(fx.call("chat/delete", &Value::Null).is_ok());
}

/// Deleting a chat, or its time running out, is about the chat only.
#[test]
fn the_worktree_and_its_branch_outlive_the_chat() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    fx.call("chat/delete", &Value::Null).unwrap();
    fx.sup.tidy_chats();
    assert!(worktree.path.exists());
    let branch = format!("refs/heads/{BRANCH_PREFIX}{ID}");
    git(store.common_dir(), &["rev-parse", "--verify", &branch]);
}

#[test]
fn a_chat_whose_agent_left_the_config_is_kept() {
    let fx = fixture();
    assert_eq!(fx.call("chat/continue", &Value::Null), Err(AGENT_ERROR));
    let list = fx.call("chat/list", &Value::Null).unwrap();
    assert_eq!(list["chats"].as_array().map(Vec::len), Some(1));
}

#[test]
fn an_unknown_chat_or_method_is_an_error() {
    let fx = fixture();
    let unknown = json!({ "id": "claude-2" });
    for method in ["chat/read", "chat/delete", "chat/continue"] {
        assert_eq!(fx.call(method, &unknown), Err(CHAT_ERROR), "{method}");
    }
    let outside = json!({ "id": "../../agents" });
    assert_eq!(fx.call("chat/delete", &outside), Err(CHAT_ERROR));
    assert_eq!(fx.call("chat/save", &Value::Null), Err(INVALID_PARAMS));
    assert_eq!(fx.call("chat/rename", &Value::Null), Err(METHOD_NOT_FOUND));
}

/// Where a review of the agent's work starts when the client names no commit.
fn base(fx: &Fixture, store: &WorktreeStore) -> String {
    let range = store.review_range(ID).unwrap();
    let base = fx.sup.review_base(store, ID, &range).unwrap();
    base.as_str().to_owned()
}

fn commit(dir: &Path, message: &str) -> String {
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = ["commit", "--quiet", "--allow-empty", "-m", message];
    git(dir, &[&identity[..], &commit].concat());
    git(dir, &["rev-parse", "HEAD"])
}

/// A new Ruvi names no commit: the review must still start where the user's
/// last one ended, or what they accepted then counts as their own change.
#[test]
fn a_review_starts_where_the_last_one_the_user_ended_did() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
    let fork = git(&fx.repo, &["rev-parse", "HEAD"]);
    let first = commit(&worktree.path, "one");
    commit(&worktree.path, "two");
    assert_eq!(base(&fx, &store), fork);
    fx.call("chat/reviewed", &json!({ "head": first })).unwrap();
    assert_eq!(base(&fx, &store), first);

    // Merged since: the work before the fork point is the user's by now.
    let own = store.common_dir().to_string_lossy();
    let branch = format!("{BRANCH_PREFIX}{ID}");
    let local = "protocol.file.allow=always";
    git(
        &fx.repo,
        &["-c", local, "pull", "--quiet", "--ff-only", &own, &branch],
    );
    assert_eq!(base(&fx, &store), git(&fx.repo, &["rev-parse", "HEAD"]));
}

/// The branch can be made again or rebased: a commit it no longer holds says
/// nothing about it.
#[test]
fn a_reviewed_commit_the_branch_lost_is_ignored() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    store.get_or_remake(ID, || store.head()).unwrap();
    let fork = git(&fx.repo, &["rev-parse", "HEAD"]);
    for head in ["f".repeat(40), commit(&fx.repo, "elsewhere")] {
        fx.call("chat/reviewed", &json!({ "head": head })).unwrap();
        assert_eq!(base(&fx, &store), fork);
    }
    let bad = fx.call("chat/reviewed", &json!({ "head": "HEAD~1" }));
    assert_eq!(bad, Err(INVALID_PARAMS));
}

#[test]
fn a_chat_saved_between_two_pages_is_read_to_its_end() {
    let fx = fixture();
    let payload = "m".repeat(32 * 1024);
    let blocks: Vec<Value> = (1..=50)
        .map(|n| json!({ "writer": "a", "block": n, "kind": "agent", "text": payload }))
        .collect();
    fx.call("chat/save", &json!({ "blocks": blocks })).unwrap();
    let first = fx.call("chat/read", &json!({ "from": 0 })).unwrap();
    let next = first["next"].as_u64().expect("expected multiple pages");
    let revision = first["revision"].as_u64().expect("expected revision token");
    assert!(next > 0);
    let update = json!([{ "writer": "a", "block": 1, "kind": "agent", "text": "updated" }]);
    fx.call("chat/save", &json!({ "blocks": update })).unwrap();
    let second = fx
        .call("chat/read", &json!({ "from": next, "revision": revision }))
        .unwrap();
    assert_eq!(second.get("reset"), None);
    assert_ne!(second["blocks"], json!([]));
}

#[test]
fn stop_if_running_stops_agent_releases_lease_and_deletes_chat() {
    let fx = fixture();
    let slot = fx.attach_running_agent();

    let list = fx.call("chat/list", &Value::Null).unwrap();
    assert_eq!(list["chats"][0]["running"], true);
    let status = fx.call("daemon/status", &Value::Null).unwrap();
    assert_eq!(status["quotaSnapshot"]["usage"]["active_agents"], 1);

    // Default (omitted) and explicit `false` preserve backward-compatible `InUse` refusal.
    assert_eq!(fx.call("chat/delete", &Value::Null), Err(CHAT_ERROR));
    assert_eq!(
        fx.call("chat/delete", &json!({ "stopIfRunning": false })),
        Err(CHAT_ERROR)
    );
    assert!(!slot.is_stopped());

    // `stopIfRunning: true` stops the agent, releases its lease and Hold, and deletes the chat.
    let deleted = fx.call("chat/delete", &json!({ "stopIfRunning": true }));
    assert_eq!(deleted, Ok(json!({ "deleted": ID })));
    assert!(slot.is_stopped());
    assert!(fx.sup.agents.get(&fx.repo, ID).is_none());
    let status = fx.call("daemon/status", &Value::Null).unwrap();
    assert_eq!(status["quotaSnapshot"]["usage"]["active_agents"], 0);
    assert_eq!(
        fx.call("chat/list", &Value::Null),
        Ok(json!({ "chats": [] }))
    );
    assert_eq!(fx.call("chat/read", &Value::Null), Err(CHAT_ERROR));
}

#[test]
fn stop_if_running_succeeds_when_saved_chats_days_is_zero() {
    let config = HarnessConfig {
        saved_chats_days: 0,
        ..HarnessConfig::default()
    };
    let fx = fixture_with_config(config);
    let slot = fx.attach_running_agent();

    let deleted = fx.call("chat/delete", &json!({ "stopIfRunning": true }));
    assert_eq!(deleted, Ok(json!({ "deleted": ID })));
    assert!(slot.is_stopped());
    assert_eq!(
        fx.call("chat/list", &Value::Null),
        Ok(json!({ "chats": [] }))
    );
}

#[test]
fn stop_if_running_handles_idle_and_unknown_chats() {
    let fx = fixture();
    assert_eq!(
        fx.call(
            "chat/delete",
            &json!({ "id": "claude-missing", "stopIfRunning": true })
        ),
        Err(CHAT_ERROR)
    );
    assert_eq!(
        fx.call("chat/delete", &json!({ "stopIfRunning": true })),
        Ok(json!({ "deleted": ID }))
    );
    assert_eq!(
        fx.call("chat/list", &Value::Null),
        Ok(json!({ "chats": [] }))
    );
}

#[test]
fn chat_rpcs_hit_repo_root_cache_after_cold_start() {
    let fx = fixture();
    assert_eq!(fx.sup.repo_cache.open_count(), 0);
    let blocks = json!([{ "writer": "a", "block": 1, "kind": "user", "text": "hi" }]);

    assert_eq!(
        fx.call("chat/save", &json!({ "blocks": blocks })),
        Ok(json!({ "saved": true }))
    );
    assert_eq!(fx.sup.repo_cache.open_count(), 1);
    assert_eq!(fx.sup.repo_cache.len(), 1);

    for i in 2..=6 {
        let next = json!([{ "writer": "a", "block": i, "kind": "agent", "text": "ok" }]);
        assert_eq!(
            fx.call("chat/save", &json!({ "blocks": next })),
            Ok(json!({ "saved": true }))
        );
        assert!(fx.call("chat/list", &Value::Null).is_ok());
        assert!(fx.call("chat/read", &Value::Null).is_ok());
    }
    assert_eq!(
        fx.sup.repo_cache.open_count(),
        1,
        "steady-state chat RPCs must not re-open WorktreeStore"
    );
}

#[test]
fn chat_continue_prepopulates_repo_root_cache() {
    let fx = fixture();
    assert_eq!(fx.sup.repo_cache.open_count(), 0);
    // `claude` is not configured in default HarnessConfig, so `chat/continue`
    // fails after `open_store` succeeds and pre-populates the cache.
    assert_eq!(fx.call("chat/continue", &Value::Null), Err(AGENT_ERROR));
    assert_eq!(fx.sup.repo_cache.open_count(), 1);
    let blocks = json!([{ "writer": "a", "block": 1, "kind": "user", "text": "hi" }]);
    assert_eq!(
        fx.call("chat/save", &json!({ "blocks": blocks })),
        Ok(json!({ "saved": true }))
    );
    assert_eq!(
        fx.sup.repo_cache.open_count(),
        1,
        "first chat/save after chat/continue must hit the pre-populated cache"
    );
}

#[test]
fn disallowed_git_config_invalidates_cache_and_returns_worktree_error() {
    use std::io::Write as _;

    let fx = fixture();
    let blocks = json!([{ "writer": "a", "block": 1, "kind": "user", "text": "hi" }]);
    assert_eq!(
        fx.call("chat/save", &json!({ "blocks": blocks })),
        Ok(json!({ "saved": true }))
    );
    assert_eq!(
        fx.call("chat/save", &json!({ "blocks": blocks })),
        Ok(json!({ "saved": true }))
    );
    assert_eq!(fx.sup.repo_cache.open_count(), 1);

    let config_path = fx.repo.join(".git").join("config");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&config_path)
        .unwrap();
    writeln!(file, "\n[core]\n\tsshCommand = /bin/true").unwrap();
    file.sync_all().unwrap();

    assert_eq!(
        fx.call("chat/save", &json!({ "blocks": blocks })),
        Err(WORKTREE_ERROR)
    );
    assert_eq!(fx.sup.repo_cache.open_count(), 2);
    assert_eq!(fx.sup.repo_cache.len(), 0);
    assert_eq!(
        fx.call("chat/save", &json!({ "blocks": blocks })),
        Err(WORKTREE_ERROR)
    );
    assert_eq!(fx.sup.repo_cache.open_count(), 3);
}

#[test]
fn a_project_is_found_again_without_the_git_file_of_a_worktree() {
    let fx = fixture();
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();

    assert!(
        fx.call("chat/list", &json!({ "repoPath": worktree.path }))
            .is_ok()
    );
    assert!(
        fx.call("chat/list", &json!({ "repoPath": worktree.path }))
            .is_ok()
    );
    assert_eq!(fx.sup.repo_cache.open_count(), 1);

    std::fs::write(worktree.path.join(".git"), "gitdir: /nonexistent/path\n").unwrap();
    let chats = fx.call("chat/list", &json!({ "repoPath": worktree.path }));
    assert_eq!(chats, fx.call("chat/list", &json!({ "repoPath": fx.repo })));
    assert_eq!(fx.sup.repo_cache.open_count(), 3);
}

#[path = "supervisor_team_turn_tests.rs"]
mod team_turn;
