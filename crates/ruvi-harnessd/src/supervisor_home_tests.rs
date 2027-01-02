//! Tests for `home/facts` on [`Supervisor`]: parity with individual RPCs,
//! non-git/null repository handling, `repo_cache` reuse, and count accuracy.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::chats::{Chat, ChatKey, Talk, WhyUnread, WorksFor, now};
use crate::code_organize::ORGANIZER;
use crate::config::HarnessConfig;
use crate::config_agents::AgentConfig;
use crate::project_chat::PROJECT_CHAT;
use crate::supervisor::Supervisor;
use crate::test_agent::{Fixture, fixture_with_config};
use crate::worktrees::WorktreeStore;

fn rpc(sup: &Supervisor, method: &str, params: &Value) -> Value {
    let req = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let resp = sup.handle_request(&req).unwrap();
    assert!(resp.get("error").is_none(), "{method} failed: {resp}");
    resp["result"].clone()
}

fn config_with_agents(teams: bool) -> HarnessConfig {
    let mut agents = BTreeMap::new();
    agents.insert(
        "claude".to_owned(),
        serde_json::from_value::<AgentConfig>(json!({ "kind": "driver", "command": ["/x"] }))
            .unwrap(),
    );
    agents.insert(
        "old".to_owned(),
        serde_json::from_value::<AgentConfig>(json!({ "kind": "acp", "command": ["/x"] })).unwrap(),
    );
    HarnessConfig {
        teams,
        agents,
        ..HarnessConfig::default()
    }
}

fn save_chat(fx: &Fixture, id: &str, title: Option<&str>) {
    let key = ChatKey::new(&fx.repo, id).unwrap();
    let chat = Chat {
        id: id.to_owned(),
        backend: "claude".to_owned(),
        session_id: format!("s-{id}"),
        title: title.map(str::to_owned),
        last_used: now(),
        remade: false,
        reviewed: None,
        reviewed_test: false,
        model: None,
        unread: false,
        why_unread: WhyUnread::default(),
        memory: 0,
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

#[test]
fn home_facts_matches_legacy_rpcs_and_reuses_repo_cache() {
    let fx = fixture_with_config(config_with_agents(true));
    // Add extra chats: a valid one, a titleless one, and an organizer chat.
    save_chat(&fx, "claude-2", Some("Second task"));
    save_chat(&fx, "claude-3", None);
    save_chat(&fx, ORGANIZER, Some("Code map"));

    // Create two user worktrees plus project-chat and organizer worktrees.
    let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    store.create("claude").unwrap();
    store.create("claude").unwrap();
    let head = store.head().unwrap();
    store
        .get_or_remake(PROJECT_CHAT, || Ok(head.clone()))
        .unwrap();
    store.get_or_remake(ORGANIZER, || Ok(head)).unwrap();

    let params = json!({ "repoPath": fx.repo, "includeProjectAi": true });
    let facts = rpc(&fx.sup, "home/facts", &params);
    assert_eq!(fx.sup.repo_cache.open_count(), 1);

    // A second refresh hits repo_cache and does not invoke WorktreeStore::open again.
    let refreshed = rpc(&fx.sup, "home/facts", &params);
    assert_eq!(fx.sup.repo_cache.open_count(), 1);
    assert_eq!(facts, refreshed);

    // Compare against legacy per-method RPCs.
    let backends = rpc(&fx.sup, "backend/list", &Value::Null);
    let models = rpc(&fx.sup, "model/list", &Value::Null);
    let limits = rpc(&fx.sup, "limit/list", &json!({}));
    let notices = rpc(&fx.sup, "notice/list", &Value::Null);
    let repo_only = json!({ "repoPath": fx.repo });
    let worktrees = rpc(&fx.sup, "worktree/list", &repo_only);
    let commands = rpc(&fx.sup, "access/list", &repo_only);
    let notes = rpc(&fx.sup, "memory/notes", &repo_only);
    let chats = rpc(&fx.sup, "chat/list", &repo_only);
    let project = rpc(
        &fx.sup,
        "project_chat/open",
        &json!({ "repoPath": fx.repo, "create": false }),
    );

    assert_eq!(facts["backends"], backends["backends"]);
    assert_eq!(facts["last"], backends["last"]);
    assert_eq!(facts["agents"], json!([]));
    assert_eq!(facts["models"]["default"], models["default"]);
    assert_eq!(facts["models"]["chats"], models["chats"]);
    assert_eq!(facts["limits"]["all"]["cost"], limits["all"]["cost"]);
    assert_eq!(facts["notices"], notices);
    assert_eq!(
        facts["worktrees"].as_u64(),
        Some(worktrees["worktrees"].as_array().unwrap().len() as u64)
    );
    assert_eq!(facts["worktrees"], json!(2));
    assert_eq!(
        facts["commands"].as_u64(),
        Some(commands["commands"].as_array().unwrap().len() as u64)
    );
    assert_eq!(
        facts["notes"].as_u64(),
        Some(notes["notes"].as_array().unwrap().len() as u64)
    );
    assert_eq!(
        facts["chats"].as_u64(),
        Some(chats["chats"].as_array().unwrap().len() as u64)
    );
    assert_eq!(facts["chats"], json!(2));
    assert_eq!(facts["projectAi"]["agent"], project["agent"]);
    assert_eq!(facts["projectAi"]["model"], project["model"]);
}

#[test]
fn home_facts_handles_null_and_non_git_repo_path_without_failing() {
    let fx = fixture_with_config(config_with_agents(false));
    let non_git = tempfile::tempdir().unwrap();

    for params in [
        json!({ "repoPath": null, "includeProjectAi": true }),
        json!({ "repoPath": non_git.path(), "includeProjectAi": true }),
        Value::Null,
    ] {
        let facts = rpc(&fx.sup, "home/facts", &params);
        assert!(facts["backends"].is_array());
        assert_eq!(facts["agents"], json!([]));
        assert!(facts["limits"]["all"]["cost"]["used"].is_u64());
        assert!(facts["notices"].is_null());
        assert!(facts["worktrees"].is_null());
        assert!(facts["commands"].is_null());
        assert!(facts["notes"].is_null());
        assert!(facts["chats"].is_null());
        assert!(facts["projectAi"].is_null());
    }
}
