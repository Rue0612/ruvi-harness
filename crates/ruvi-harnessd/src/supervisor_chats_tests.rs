//! Tests for the saved chats over JSON-RPC, without an agent.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ruvi_harness_sandbox::{CanaryRegistry, EgressPolicy, EgressProxyServer, RunStop, StubGuard};

use super::*;
use crate::agent_accepted::{AcceptedCode, AcceptedFile, Deliver, Delivered};
use crate::agent_activity::{Activity, Changes};
use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_mcp_service::{AgentToolService, McpCaller};
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_turn_asks::TurnAsks;
use crate::agents::{AgentInfo, AgentSlot, Claim, ZoneResources};
use crate::backend::AgentBackend;
use crate::backend::driver::DriverBackend;
use crate::chats::{Chat, WorksFor};
use crate::config::HarnessConfig;
use crate::spend::{AgentSpend, SpendCap};
use crate::supervisor::{AGENT_ERROR, INVALID_PARAMS};
use crate::supervisor_models::RunningModel;
use crate::worktrees::{AgentGit, BRANCH_PREFIX};

const ID: &str = "claude-1";

#[derive(Debug)]
struct NoopTools;

impl AgentToolService for NoopTools {
    fn handle(&self, _caller: &McpCaller, _message: &Value) -> Option<Value> {
        None
    }
}

impl Deliver for NoopTools {
    fn deliver(&self, _files: &[AcceptedFile]) -> Delivered {
        Delivered::default()
    }
}

struct Fixture {
    tmp: tempfile::TempDir,
    repo: PathBuf,
    sup: Supervisor,
}

fn git(dir: &Path, args: &[&str]) -> String {
    crate::git::Git::in_dir(dir).run(args).unwrap()
}

/// A repository and a daemon with one saved chat.
fn fixture() -> Fixture {
    fixture_with_config(HarnessConfig::default())
}

fn fixture_with_config(config: HarnessConfig) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    let identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
    let commit = ["commit", "--quiet", "--allow-empty", "-m", "init"];
    git(&repo, &[&identity[..], &commit].concat());
    let sup = Supervisor::with_config(tmp.path().join("data"), config);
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
        works_for: WorksFor::default(),
    };
    sup.chats
        .store(&sup.chats.hold(&key).unwrap(), &chat)
        .unwrap();
    Fixture { tmp, repo, sup }
}

impl Fixture {
    fn call(&self, method: &str, more: &Value) -> Result<Value, i64> {
        let mut params = json!({ "repoPath": self.repo, "id": ID });
        let extra = more.as_object().into_iter().flatten();
        extra.for_each(|(name, value)| params[name] = value.clone());
        let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let answer = self.sup.handle_request(&ask).unwrap();
        match answer.get("error") {
            Some(err) => Err(err["code"].as_i64().unwrap()),
            None => Ok(answer["result"].clone()),
        }
    }

    /// Inserts a live running `AgentSlot` holding the chat's `Hold` and a
    /// real quota lease, without needing `bwrap`.
    fn attach_running_agent(&self) -> Arc<AgentSlot> {
        let lease = self
            .call("quota/acquire", &json!({ "taskId": ID, "kind": "agent" }))
            .unwrap();
        let lease_id = lease["leaseId"].as_u64().unwrap();
        let key = ChatKey::new(&self.repo, ID).unwrap();
        let claim = Arc::new(Claim::of_chat(self.sup.chats.hold(&key).unwrap()));
        let agent_dir = self.tmp.path().join("agent-run");
        std::fs::create_dir_all(&agent_dir).unwrap();
        let secrets = Arc::new(CanaryRegistry::default());
        let proxy = EgressProxyServer::start(
            agent_dir.join("proxy.sock"),
            EgressPolicy::new([]),
            Arc::clone(&secrets),
            None,
        )
        .unwrap();
        let mcp =
            AgentMcpServer::start(agent_dir.join("mcp.sock"), ID, Arc::new(NoopTools)).unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 60"]);
        let mut backend = DriverBackend::from_command("claude", command);
        let cancel = backend.cancel_handle("s-1").unwrap();
        let slot = AgentSlot {
            images_dir: None,
            info: AgentInfo {
                id: ID.to_owned(),
                backend: "claude".to_owned(),
                repo_root: self.repo.clone(),
                worktree: self.repo.clone(),
                branch: format!("{BRANCH_PREFIX}{ID}"),
                session_id: "s-1".to_owned(),
                log: agent_dir.join("agent.log"),
            },
            git: AgentGit::new(agent_dir.join("git")),
            backend: Arc::new(Mutex::new(Box::new(backend))),
            cancel,
            lease_id,
            permission_timeout: Duration::from_secs(30),
            turn_mode: Arc::new(TurnMode::default()),
            asks: Arc::new(TurnAsks::default()),
            commands: RunStop::default(),
            editor_diagnostics: Arc::new(EditorDiagnostics::new(self.repo.clone())),
            marked: Arc::new(MarkedMessages::default()),
            accepted: Arc::new(AcceptedCode::new(Box::new(NoopTools))),
            stats: Arc::new(AgentStats::disabled()),
            activity: Activity::new(
                Arc::new(Changes::default()),
                Some("Fix the counter".to_owned()),
            ),
            chat: key,
            secrets,
            stopped: AtomicBool::new(false),
            turns: AtomicU64::new(0),
            spend: Mutex::new(AgentSpend::new(ID, SpendCap::default())),
            model: Mutex::new(RunningModel::new(None)),
            resources: Mutex::new(Some(ZoneResources {
                proxy,
                mcp,
                _guard: StubGuard::default(),
                agent_dir,
                _renewal: None,
                _claim: claim,
            })),
        };
        self.sup.agents.insert(slot)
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
