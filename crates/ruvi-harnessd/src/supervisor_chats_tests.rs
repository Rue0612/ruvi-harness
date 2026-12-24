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
    let (worktree, _) = store.get_or_remake(ID).unwrap();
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
