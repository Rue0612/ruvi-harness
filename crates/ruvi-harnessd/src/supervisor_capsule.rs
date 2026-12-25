//! Deterministic [`collective::capsule::TaskCapsule`] turn updates and
//! `QuotaExhausted` freeze/wait/fallback JSON-RPC handlers on [`Supervisor`].

use std::time::{SystemTime, UNIX_EPOCH};

use collective::capsule::{AttachedRepo, TaskCapsule, TurnUpdate};
use collective::store::StoreError;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::backend::QuotaExhaustedEvent;
use crate::backend::lifecycle::{handle_quota_exhausted, record_turn, resume_task};
use crate::supervisor::{
    INTERNAL_ERROR, REGISTRY_ERROR, RpcError, RpcResult, Supervisor, err_code, parse_params,
};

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
