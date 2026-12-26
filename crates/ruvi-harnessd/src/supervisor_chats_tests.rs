//! Tests for the saved chats over JSON-RPC, without an agent.

use std::path::Path;

use super::*;
use crate::chats::Chat;
use crate::config::HarnessConfig;
use crate::supervisor::{AGENT_ERROR, INVALID_PARAMS};
use crate::worktrees::BRANCH_PREFIX;

const ID: &str = "claude-1";

struct Fixture {
    _tmp: tempfile::TempDir,
    repo: PathBuf,
    sup: Supervisor,
}

fn git(dir: &Path, args: &[&str]) -> String {
    crate::git::Git::in_dir(dir).run(args).unwrap()
}

/// A repository and a daemon with one saved chat.
fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = ["commit", "--quiet", "--allow-empty", "-m", "init"];
    git(&repo, &[&identity[..], &commit].concat());
    let sup = Supervisor::with_config(tmp.path().join("data"), HarnessConfig::default());
    let repo = repo.canonicalize().unwrap();
    let key = ChatKey::new(&repo, ID).unwrap();
    let chat = Chat {
        id: ID.to_owned(),
        backend: "claude".to_owned(),
        session_id: "s-1".to_owned(),
        title: Some("Fix the counter".to_owned()),
        last_used: now(),
        remade: false,
        reviewed: None,
        reviewed_test: false,
        model: None,
        unread: false,
        memory: 0,
    };
    sup.chats
        .store(&sup.chats.hold(&key).unwrap(), &chat)
        .unwrap();
    Fixture {
        _tmp: tmp,
        repo,
        sup,
    }
}

impl Fixture {
    fn call(&self, method: &str, more: &Value) -> Result<Value, i64> {
        let mut params = json!({ "repoPath": self.repo, "id": ID });
        let extra = more.as_object().into_iter().flatten();
        for (name, value) in extra {
            params[name] = value.clone();
        }
        let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let answer = self.sup.handle_request(&ask).unwrap();
        match answer.get("error") {
            Some(err) => Err(err["code"].as_i64().unwrap()),
            None => Ok(answer["result"].clone()),
        }
    }
}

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
    git(&fx.repo, &["rev-parse", "--verify", &branch]);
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
    git(
        &fx.repo,
        &[
            "merge",
            "--quiet",
            "--ff-only",
            &format!("{BRANCH_PREFIX}{ID}"),
        ],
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
fn multi_page_chat_read_carries_revision_and_resets_on_concurrent_save() {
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

    let stale = fx
        .call("chat/read", &json!({ "from": next, "revision": revision }))
        .unwrap();
    assert_eq!(stale["reset"], json!(true));
    assert_eq!(stale["blocks"], json!([]));

    let (mut from, mut rev, mut count, mut first_text) = (Some(0u64), None, 0usize, String::new());
    while let Some(start) = from {
        let mut params = json!({ "from": start });
        if let Some(r) = rev {
            params["revision"] = json!(r);
        }
        let page = fx.call("chat/read", &params).unwrap();
        assert_ne!(page.get("reset"), Some(&json!(true)));
        let list = page["blocks"].as_array().unwrap();
        if count == 0 {
            first_text = list[0]["text"].as_str().unwrap().to_owned();
        }
        count += list.len();
        rev = page.get("revision").and_then(Value::as_u64).or(rev);
        from = page["next"].as_u64();
    }
    assert_eq!(count, 50);
    assert_eq!(first_text, "updated");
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
    // fails after `WorktreeStore::open` succeeds and pre-populates the cache.
    assert_eq!(fx.call("chat/continue", &Value::Null), Err(AGENT_ERROR));
    let blocks = json!([{ "writer": "a", "block": 1, "kind": "user", "text": "hi" }]);
    assert_eq!(
        fx.call("chat/save", &json!({ "blocks": blocks })),
        Ok(json!({ "saved": true }))
    );
    assert_eq!(
        fx.sup.repo_cache.open_count(),
        0,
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
fn tampering_with_worktree_dot_git_invalidates_cache() {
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
    assert_eq!(
        fx.call("chat/list", &json!({ "repoPath": worktree.path })),
        Err(WORKTREE_ERROR)
    );
    assert_eq!(fx.sup.repo_cache.open_count(), 2);
}
