//! Tests for `ruvi-harnessd` supervisor JSON-RPC handlers, cross-project
//! global quotas, N:N `Task <-> Repo` capsule sync, and worktree maintenance.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use super::*;

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(dir.join("lib.rs"), "pub fn v() {}\n").unwrap();
    run_git(dir, &["add", "lib.rs"]);
    run_git(dir, &["commit", "--quiet", "-m", "init"]);
    dir.canonicalize().unwrap()
}

#[test]
fn supervisor_answers_ping_and_status_with_global_quotas() {
    let tmp = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(tmp.path(), GlobalQuotas::default());

    let ping = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "daemon/ping" }))
        .unwrap();
    assert_eq!(ping["result"]["ok"], true);

    let status = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 2, "method": "daemon/status" }))
        .unwrap();
    assert_eq!(
        status["result"]["quotas"]["max_global_agents"],
        DEFAULT_MAX_GLOBAL_AGENTS
    );
    assert_eq!(status["result"]["capsules"], 0);
    assert_eq!(status["result"]["tasks"], 0);
    assert_eq!(status["result"]["repos"], 0);
}

#[test]
fn quota_rpc_enforces_concurrency_and_usage_circuit_breakers() {
    let tmp = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(
        tmp.path(),
        GlobalQuotas {
            max_global_agents: 1,
            max_session_tokens: 100,
            ..GlobalQuotas::default()
        },
    );

    let first = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "quota/acquire",
            "params": { "taskId": "task-a", "kind": "agent" }
        }))
        .unwrap();
    let lease_id = first["result"]["leaseId"].as_u64().unwrap();

    let second = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "quota/acquire",
            "params": { "taskId": "task-b", "kind": "agent" }
        }))
        .unwrap();
    assert_eq!(second["error"]["code"], QUOTA_EXHAUSTED);

    let released = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "quota/release",
            "params": { "leaseId": lease_id }
        }))
        .unwrap();
    assert_eq!(released["result"]["kind"], "agent");

    let trip = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "quota/record_usage",
            "params": { "tokens": 100, "costMicros": 50 }
        }))
        .unwrap();
    assert_eq!(trip["error"]["code"], QUOTA_EXHAUSTED);
}

#[test]
fn task_and_worktree_rpcs_persist_capsule_and_enforce_hardening() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let repo = init_repo(&tmp.path().join("project"));
    let sup = Supervisor::new(&data, GlobalQuotas::default());

    for id in ["task-1", "task-2"] {
        let res = sup
            .handle_request(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "task/create",
                "params": { "taskId": id, "goal": "Verify N:N attach", "constraints": ["no-net"] }
            }))
            .unwrap();
        assert_eq!(res["result"]["task"]["task_id"], id);
    }

    let att1 = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "task/attach_repo",
            "params": {
                "taskId": "task-1",
                "repoPath": repo,
                "createWorktree": true,
                "agentName": "claude"
            }
        }))
        .unwrap();
    let repo_id = att1["result"]["attachment"]["repo_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(att1["result"]["shared"], false);
    assert_eq!(att1["result"]["attachment"]["worktree_id"], "claude-1");

    let att2 = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "task/attach_repo",
            "params": {
                "taskId": "task-2",
                "repoPath": repo,
                "createWorktree": true,
                "agentName": "codex"
            }
        }))
        .unwrap();
    assert_eq!(att2["result"]["shared"], true);

    let capsule = sup.collective().load_capsule("task-1").unwrap();
    assert_eq!(capsule.attached_repos.len(), 1);
    assert_eq!(capsule.attached_repos[0].repo_id, repo_id);

    let status = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 12, "method": "daemon/status" }))
        .unwrap();
    assert_eq!(status["result"]["tasks"], 2);
    assert_eq!(status["result"]["repos"], 1);
    assert_eq!(status["result"]["sharedRepos"], 1);

    let tasks = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 120, "method": "task/list" }))
        .unwrap();
    assert_eq!(tasks["result"]["tasks"].as_array().unwrap().len(), 2);

    let repos = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 121, "method": "repo/list" }))
        .unwrap();
    assert_eq!(repos["result"]["repos"].as_array().unwrap().len(), 1);

    let unlocked = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 122,
            "method": "worktree/unlock_stale",
            "params": { "repoPath": repo }
        }))
        .unwrap();
    assert_eq!(unlocked["result"]["unlocked"], json!([]));

    let pruned = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "worktree/prune_finished",
            "params": { "repoPath": repo, "maxFinished": 1 }
        }))
        .unwrap();
    assert_eq!(pruned["result"]["removed"], json!(["claude-1"]));

    let detached = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "task/detach_repo",
            "params": { "taskId": "task-1", "repoId": repo_id }
        }))
        .unwrap();
    assert_eq!(detached["result"]["removed"]["worktree_id"], "claude-1");
    assert_eq!(
        sup.collective()
            .load_capsule("task-1")
            .unwrap()
            .attached_repos,
        [] as [collective::capsule::AttachedRepo; 0]
    );
}

#[test]
fn worktree_rpcs_use_trusted_config_policy_and_identity() {
    use crate::config::{HarnessConfig, WritePolicy};

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let repo = init_repo(&tmp.path().join("repo"));
    let cfg = HarnessConfig {
        checkpoint_name: "Trusted User".to_owned(),
        checkpoint_email: "trusted@example.invalid".to_owned(),
        checkpoint_message: "Trusted default msg".to_owned(),
        write_policy: WritePolicy::Direct,
        ..HarnessConfig::default()
    };
    let sup = Supervisor::with_config(&data, cfg);

    let status = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "daemon/status" }))
        .unwrap();
    assert_eq!(status["result"]["writePolicy"], "direct");

    let created = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "worktree/new",
            "params": { "repoPath": repo, "agent": "claude" }
        }))
        .unwrap();
    let wt_path = PathBuf::from(created["result"]["worktree"]["path"].as_str().unwrap());
    std::fs::write(wt_path.join("edit.txt"), "ok\n").unwrap();

    let ck = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "worktree/checkpoint",
            "params": { "repoPath": repo, "id": "claude-1" }
        }))
        .unwrap();
    assert!(ck["result"]["commit"].as_str().is_some());

    let listed = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "worktree/list",
            "params": { "repoPath": repo }
        }))
        .unwrap();
    assert_eq!(listed["result"]["worktrees"].as_array().unwrap().len(), 1);

    let fetched = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "worktree/get",
            "params": { "repoPath": repo, "id": "claude-1" }
        }))
        .unwrap();
    assert_eq!(fetched["result"]["worktree"]["id"], "claude-1");

    let removed = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "worktree/remove",
            "params": { "repoPath": repo, "id": "claude-1", "discard": true }
        }))
        .unwrap();
    assert_eq!(removed["result"]["worktree"]["id"], "claude-1");
}

#[test]
fn task_capsule_turn_quota_exhausted_and_resume_rpcs_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let config = crate::config::HarnessConfig {
        on_quota_exhausted: crate::config::OnQuotaExhausted::Fallback,
        fallback_agents: vec!["claude".to_owned(), "opencode".to_owned()],
        ..crate::config::HarnessConfig::default()
    };
    let sup = Supervisor::with_config(tmp.path(), config);

    let status = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "daemon/status" }))
        .unwrap();
    assert_eq!(status["result"]["onQuotaExhausted"], "fallback");

    sup.handle_request(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "task/create",
        "params": { "taskId": "task-cap", "goal": "Migrate ACP" }
    }))
    .unwrap();

    let recorded = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "task/record_turn",
            "params": {
                "taskId": "task-cap",
                "update": {
                    "provider_id": "claude",
                    "provider_session_id": "sess-99",
                    "touched_symbols": ["src/backend/acp.rs#AcpBackend"],
                    "verification_notes": ["cargo test -p ruvi-harnessd passed"],
                    "updated_at_epoch_secs": 100
                }
            }
        }))
        .unwrap();
    assert_eq!(recorded["result"]["capsule"]["turn_count"], 1);
    assert_eq!(recorded["result"]["capsule"]["active_provider"], "claude");

    let quota = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "task/quota_exhausted",
            "params": {
                "taskId": "task-cap",
                "event": {
                    "provider_id": "claude",
                    "reason": "429 rate limit",
                    "retry_after_secs": 30,
                    "http_status": 429,
                    "recoverable": true
                },
                "nowEpochSecs": 200
            }
        }))
        .unwrap();
    assert_eq!(quota["result"]["decision"]["action"], "fallback");
    assert_eq!(quota["result"]["decision"]["to_provider"], "opencode");
    assert_eq!(
        quota["result"]["capsule"]["paused_reason"],
        "429 rate limit"
    );

    let resumed_same = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "task/resume",
            "params": { "taskId": "task-cap", "providerId": "claude" }
        }))
        .unwrap();
    assert_eq!(resumed_same["result"]["providerSessionId"], "sess-99");
    assert!(resumed_same["result"]["capsule"]["paused_reason"].is_null());

    let missing = sup
        .handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "task/resume",
            "params": { "taskId": "does-not-exist", "providerId": "claude" }
        }))
        .unwrap();
    assert_eq!(missing["error"]["code"], REGISTRY_ERROR);
}

#[test]
fn backend_list_names_backends_without_their_secrets() {
    use crate::config::HarnessConfig;

    let mut config = HarnessConfig::default();
    config.agents.insert(
        "claude".to_owned(),
        serde_json::from_value(json!({
            "kind": "driver",
            "command": ["/bin/claude-driver"],
            "env": { "SECRET_LOOKING": "value" },
        }))
        .unwrap(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let sup = Supervisor::with_config(tmp.path(), config);

    let answer = sup
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "backend/list" }))
        .unwrap();

    assert_eq!(
        answer["result"],
        json!({ "backends": [{ "id": "claude", "kind": "driver" }], "last": null }),
        "completion needs ids and kinds only, never commands or env"
    );
}
