//! Regression tests for [`Supervisor::run_turn`] pre-turn refusal paths.

use std::process::Command;
use std::sync::mpsc;

use ruvi_harness_sandbox::CanaryRegistry;

use super::*;
use crate::agent_accepted::{AcceptedFile, Deliver, Delivered};
use crate::agent_activity::{Activity, AgentState, Changes};
use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_stats::AgentStats;
use crate::agents::AgentInfo;
use crate::backend::driver::DriverBackend;
use crate::chats::ChatKey;
use crate::config::HarnessConfig;
use crate::spend::{AgentSpend, SpendCap, TurnUsage};
use crate::supervisor_models::RunningModel;

#[derive(Debug)]
struct NoDeliver;

impl Deliver for NoDeliver {
    fn deliver(&self, _files: &[AcceptedFile]) -> Delivered {
        Delivered::default()
    }
}

fn capped_slot(dir: &Path) -> AgentSlot {
    let mut backend = DriverBackend::from_command("fake", Command::new("true"));
    let cancel = backend.cancel_handle("s-1").unwrap();
    let mut spend = AgentSpend::new(
        "c-1",
        "fake",
        SpendCap {
            tokens: Some(10),
            cost_micros: None,
        },
    );
    spend.record(
        &TurnUsage {
            tokens: 10,
            cost_micros: 0,
            has_tokens: true,
            has_cost: false,
        },
        true,
    );
    AgentSlot {
        info: AgentInfo {
            id: "c-1".to_owned(),
            backend: "fake".to_owned(),
            repo_root: dir.to_path_buf(),
            worktree: dir.to_path_buf(),
            branch: "ruvi/agent/c-1".to_owned(),
            session_id: "s-1".to_owned(),
            log: dir.join("agent.log"),
        },
        git: AgentGit::new(dir.join("git")),
        backend: Arc::new(Mutex::new(Box::new(backend))),
        cancel,
        lease_id: 1,
        permission_timeout: Duration::from_secs(1),
        turn_mode: Arc::new(TurnMode::default()),
        asks: Arc::new(TurnAsks::default()),
        commands: RunStop::default(),
        editor_diagnostics: Arc::new(EditorDiagnostics::new(dir.to_path_buf())),
        marked: Arc::new(MarkedMessages::default()),
        accepted: Arc::new(AcceptedCode::new(Box::new(NoDeliver))),
        stats: Arc::new(AgentStats::open(dir, "c-1")),
        activity: Activity::new(Arc::new(Changes::default()), None),
        chat: ChatKey::new(dir, "c-1").unwrap(),
        secrets: Arc::new(CanaryRegistry::new()),
        stopped: AtomicBool::new(false),
        turns: AtomicU64::new(0),
        spend: Mutex::new(spend),
        model: Mutex::new(RunningModel::new(None)),
        resources: Mutex::new(None),
    }
}

#[test]
fn run_turn_refuses_capped_agent_without_deadlock() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let sup = Supervisor::with_config(dir.join("data"), HarnessConfig::default());
        let slot = capped_slot(&dir);
        let req = AgentPromptParams {
            repo_path: dir.clone(),
            id: "c-1".to_owned(),
            prompt: "again".to_owned(),
            mode: None,
            confirm: false,
            cancelled: None,
            diagnostics: None,
            marked: Vec::new(),
        };
        let err = sup.run_turn(&slot, req, None).unwrap_err();
        let doing = slot.activity.doing();
        let _ = tx.send((err, doing));
    });
    let ((code, msg), doing) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("run_turn deadlocked while refusing a spend-capped agent");
    assert_eq!(code, QUOTA_EXHAUSTED);
    assert!(
        msg.contains("spend cap") || msg.contains("reached"),
        "{msg}"
    );
    assert_eq!(doing.state, AgentState::Blocked);
    assert_eq!(doing.now.as_deref(), Some("Spend cap reached"));
}
