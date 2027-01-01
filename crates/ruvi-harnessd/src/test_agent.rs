//! A daemon with one saved chat, and an agent for it that needs no sandbox.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ruvi_harness_sandbox::{CanaryRegistry, EgressPolicy, EgressProxyServer, RunStop, StubGuard};
use serde_json::{Value, json};

use crate::agent_accepted::{AcceptedCode, AcceptedFile, Deliver, Delivered};
use crate::agent_activity::{Activity, Changes};
use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_mcp::AgentMcpServer;
use crate::agent_mcp_service::{AgentToolService, McpCaller};
use crate::agent_memory_search::AgentNotes;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_turn_asks::TurnAsks;
use crate::agents::{AgentInfo, AgentSlot, Claim, ZoneResources};
use crate::backend::AgentBackend;
use crate::backend::driver::DriverBackend;
use crate::chats::{Chat, ChatKey, Talk, WhyUnread, WorksFor, now};
use crate::config::HarnessConfig;
use crate::spend::{AgentSpend, SpendCap};
use crate::supervisor::Supervisor;
use crate::supervisor_models::RunningModel;
use crate::worktrees::{AgentGit, BRANCH_PREFIX, WorktreeStore};

pub const ID: &str = "claude-1";
pub const TITLE: &str = "Fix the counter";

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

pub struct Fixture {
    pub tmp: tempfile::TempDir,
    pub repo: PathBuf,
    pub sup: Supervisor,
    /// What the next agent reads of the project's memory.
    pub notes: Option<Arc<AgentNotes>>,
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    crate::git::Git::in_dir(dir).run(args).unwrap()
}

/// A repository and a daemon with one saved chat.
pub fn fixture() -> Fixture {
    fixture_with_config(HarnessConfig::default())
}

pub fn fixture_with_config(config: HarnessConfig) -> Fixture {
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
        title: Some(TITLE.to_owned()),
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
    sup.chats
        .store(&sup.chats.hold(&key).unwrap(), &chat)
        .unwrap();
    Fixture {
        tmp,
        repo,
        sup,
        notes: None,
    }
}

impl Fixture {
    pub fn call(&self, method: &str, more: &Value) -> Result<Value, i64> {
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
    /// real quota lease, without needing a sandbox.
    pub fn attach_running_agent(&self) -> Arc<AgentSlot> {
        self.attach(&self.repo, None)
    }

    /// The same, in a worktree of its own and with `backend` doing its turns.
    pub fn attach_working_agent(&self, backend: Box<dyn AgentBackend + Send>) -> Arc<AgentSlot> {
        let store = WorktreeStore::open(&self.repo, self.sup.collective.data_dir()).unwrap();
        let (worktree, _) = store.get_or_remake(ID, || store.head()).unwrap();
        self.attach(&worktree.path, Some(backend))
    }

    fn attach(
        &self,
        worktree: &Path,
        works: Option<Box<dyn AgentBackend + Send>>,
    ) -> Arc<AgentSlot> {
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
        let mut backend = DriverBackend::new("claude", command);
        let cancel = backend.cancel_handle("s-1").unwrap();
        let slot = AgentSlot {
            kind: crate::backend::BackendKind::Driver,
            images_dir: None,
            info: AgentInfo {
                id: ID.to_owned(),
                backend: "claude".to_owned(),
                repo_root: self.repo.clone(),
                worktree: worktree.to_owned(),
                branch: format!("{BRANCH_PREFIX}{ID}"),
                session_id: "s-1".to_owned(),
                log: agent_dir.join("agent.log"),
            },
            git: AgentGit::new(agent_dir.join("git")),
            backend: Arc::new(Mutex::new(works.unwrap_or_else(|| Box::new(backend)))),
            cancel,
            mcp_servers: Vec::new(),
            lease_id,
            permission_timeout: Duration::from_secs(30),
            turn_mode: Arc::new(TurnMode::default()),
            asks: Arc::new(TurnAsks::default()),
            commands: RunStop::default(),
            editor_diagnostics: Arc::new(EditorDiagnostics::new(self.repo.clone())),
            marked: Arc::new(MarkedMessages::default()),
            notes: self.notes.clone(),
            accepted: Arc::new(AcceptedCode::new(Box::new(NoopTools))),
            stats: Arc::new(AgentStats::disabled()),
            activity: Activity::new(
                Arc::new(Changes::default()),
                Some(TITLE.to_owned()),
                Arc::default(),
            ),
            chat: key,
            plan_task: Mutex::default(),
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

/// Its agents' servers run until they are stopped.
impl Drop for Fixture {
    fn drop(&mut self) {
        for agent in self.sup.agents.list() {
            self.sup.close_agent(&agent.info.repo_root, &agent.info.id);
        }
    }
}
