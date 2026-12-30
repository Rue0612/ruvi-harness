//! The capsule of each chat, written after its turns (decision `0106`), and
//! deterministic [`collective::capsule::TaskCapsule`] turn updates and
//! `QuotaExhausted` freeze/wait/fallback JSON-RPC handlers on [`Supervisor`].

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use collective::capsule::{AttachedRepo, TaskCapsule, TurnUpdate};
use collective::store::StoreError;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::AgentSlot;
use crate::backend::lifecycle::{handle_quota_exhausted, record_turn, resume_task};
use crate::backend::{QuotaExhaustedEvent, TurnReport};
use crate::git_reader::ObjectId;
use crate::supervisor::{
    INTERNAL_ERROR, REGISTRY_ERROR, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code,
    parse_params,
};
use crate::supervisor_project_chat::is_project_chat;
use crate::worktrees::tree_now::Work;
use crate::worktrees::{WorktreeStore, project_key};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskRecordTurnParams {
    task_id: String,
    update: TurnUpdate,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskQuotaExhaustedParams {
    task_id: String,
    event: QuotaExhaustedEvent,
    #[serde(default)]
    now_epoch_secs: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskResumeParams {
    task_id: String,
    provider_id: String,
}

impl Supervisor {
    /// Gives the chat its capsule when its first turn starts, so what the
    /// agent leaves behind during that turn can name the task.
    pub(crate) fn start_capsule(&self, slot: &AgentSlot) {
        if self.chats.capsule(&slot.chat).is_none() {
            self.change_capsule_of(slot, |_| {});
        }
    }

    /// Changes the capsule of the agent's chat. A problem is told in the log
    /// and never fails the turn.
    fn change_capsule_of(&self, slot: &AgentSlot, change: impl FnOnce(&mut TaskCapsule)) {
        // Every turn has a message, but one of spaces is no task.
        let Some(goal) = slot.activity.doing().task else {
            return;
        };
        let on_disk = self.config.saved_chats_days > 0;
        if let Err(err) = self
            .chats
            .change_capsule(&slot.chat, &goal, on_disk, change)
        {
            tell(slot, &err);
        }
    }

    /// Writes what the turn that just ended changed in the capsule of its
    /// chat. Spends no tokens. `report` is `None` for a turn that failed.
    pub(crate) fn keep_capsule(&self, slot: &AgentSlot, report: Option<&TurnReport>) {
        let info = &slot.info;
        // The project's chat changes no file, so git has nothing to say.
        let files = (!is_project_chat(slot.chat.id())).then(|| {
            let files = self.work_files(&info.repo_root, &info.id);
            files.map(|(_, base, work)| (base, work))
        });
        let files = files.and_then(|files| files.inspect_err(|(_, err)| tell(slot, err)).ok());
        let facts = slot.stats.take_facts();
        let now = current_epoch_secs();
        let update = TurnUpdate {
            provider_id: Some(slot.info.backend.clone()),
            provider_session_id: Some(slot.info.session_id.clone()),
            touched_symbols: facts.symbols,
            checks: facts.checks,
            changed_files: files.as_ref().map(|(_, work)| work.changed.clone()),
            updated_at_epoch_secs: now,
            ..TurnUpdate::default()
        };
        let root = &slot.info.repo_root;
        self.change_capsule_of(slot, |capsule| {
            capsule.apply_turn_update(&update);
            if let Some((base, work)) = files {
                capsule.attached_repos = vec![AttachedRepo {
                    repo_id: project_key(root),
                    root: root.clone(),
                    base_tree: Some(base),
                    current_tree: Some(work.tree),
                }];
            }
            if let Some(out) = report.and_then(|report| report.quota_exhausted.as_ref()) {
                capsule.freeze_for_quota(&out.reason, now);
            }
        });
    }

    /// The commit and the tree that the work of agent `id` is on, and that
    /// work. Accepted code is in both trees, so it is not among the changed
    /// paths.
    pub(crate) fn work_files(
        &self,
        repo_root: &Path,
        id: &str,
    ) -> Result<(ObjectId, String, Work), RpcError> {
        let problem = |err| err_code(WORKTREE_ERROR)(err);
        let store = WorktreeStore::open(repo_root, self.collective.data_dir()).map_err(problem)?;
        let range = store.review_range(id).map_err(problem)?;
        let commit = self.with_accepted(&store, &range.fork, &range.tip)?;
        let base = store.tree_of(commit.as_str()).map_err(problem)?;
        let work = store.work_since(id, &base).map_err(problem)?;
        Ok((commit, base, work))
    }

    /// Keeps the task's capsule in step with the repositories it has.
    pub(crate) fn sync_capsule_repos(
        &self,
        task_id: &str,
        goal: &str,
        repos: Vec<AttachedRepo>,
    ) -> Result<(), RpcError> {
        let mut capsule = match self.collective.load_capsule(task_id) {
            Ok(existing) => existing,
            Err(StoreError::NotFound(_)) => {
                TaskCapsule::new(task_id, goal).map_err(err_code(INTERNAL_ERROR))?
            }
            Err(err) => return Err((INTERNAL_ERROR, err.to_string())),
        };
        capsule.attached_repos = repos;
        self.collective
            .save_capsule(&capsule)
            .map_err(err_code(INTERNAL_ERROR))?;
        Ok(())
    }

    pub(crate) fn handle_task_record_turn(&self, params: Value) -> RpcResult {
        let req: TaskRecordTurnParams = parse_params(params)?;
        let capsule = record_turn(&self.collective, &req.task_id, &req.update)
            .map_err(|err| map_store_error(&err))?;
        Ok(json!({ "capsule": capsule }))
    }

    pub(crate) fn handle_task_quota_exhausted(&self, params: Value) -> RpcResult {
        let req: TaskQuotaExhaustedParams = parse_params(params)?;
        let now = req.now_epoch_secs.unwrap_or_else(current_epoch_secs);
        let (capsule, decision) = handle_quota_exhausted(
            &self.collective,
            &req.task_id,
            &req.event,
            self.config.on_quota_exhausted,
            &self.config.fallback_agents,
            now,
        )
        .map_err(|err| map_store_error(&err))?;
        Ok(json!({
            "capsule": capsule,
            "decision": decision,
        }))
    }

    pub(crate) fn handle_task_resume(&self, params: Value) -> RpcResult {
        let req: TaskResumeParams = parse_params(params)?;
        let (capsule, session) = resume_task(&self.collective, &req.task_id, &req.provider_id)
            .map_err(|err| map_store_error(&err))?;
        Ok(json!({
            "capsule": capsule,
            "providerSessionId": session,
        }))
    }
}

fn tell(slot: &AgentSlot, err: &impl std::fmt::Display) {
    eprintln!("ruvi-harnessd: capsule of `{}`: {err}", slot.chat.id());
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn map_store_error(err: &StoreError) -> RpcError {
    match err {
        StoreError::NotFound(_) => (REGISTRY_ERROR, err.to_string()),
        other => (INTERNAL_ERROR, other.to_string()),
    }
}

#[cfg(test)]
#[path = "supervisor_capsule_tests.rs"]
mod tests;
