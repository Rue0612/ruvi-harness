//! `task/*` and `repo/list` JSON-RPC handlers on [`Supervisor`]: tasks and the
//! repositories the user approved for them.

use std::path::PathBuf;

use collective::capsule::TaskCapsule;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    INTERNAL_ERROR, REGISTRY_ERROR, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::registry::{TaskAttachment, TaskRecord};
use crate::worktrees::{WorktreeStore, own::project_of};

/// Default agent name used when `task/attach_repo` provisions a worktree without
/// an explicit agent label.
const DEFAULT_ATTACH_AGENT: &str = "task";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskCreateParams {
    task_id: String,
    goal: String,
    #[serde(default)]
    constraints: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskAttachParams {
    task_id: String,
    repo_path: PathBuf,
    #[serde(default)]
    create_worktree: bool,
    #[serde(default)]
    agent_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskDetachParams {
    task_id: String,
    repo_id: String,
}

impl Supervisor {
    pub(super) fn handle_task_create(&self, params: Value) -> RpcResult {
        let req: TaskCreateParams = parse_params(params)?;
        let mut capsule =
            TaskCapsule::new(&req.task_id, &req.goal).map_err(err_code(REGISTRY_ERROR))?;
        capsule.constraints = req.constraints;

        let task_json = {
            let mut state = self.lock_state()?;
            if state.registry.get_task(&req.task_id).is_some() {
                return Err((
                    REGISTRY_ERROR,
                    format!("task `{}` already exists", req.task_id),
                ));
            }
            self.collective
                .save_capsule(&capsule)
                .map_err(err_code(INTERNAL_ERROR))?;
            let task = state
                .registry
                .create_task(&req.task_id, &req.goal)
                .map_err(err_code(REGISTRY_ERROR))?;
            serde_json::to_value(task).map_err(err_code(INTERNAL_ERROR))?
        };
        Ok(json!({ "task": task_json }))
    }

    pub(super) fn handle_task_list(&self) -> RpcResult {
        let state = self.lock_state()?;
        let tasks = state.registry.list_tasks();
        Ok(json!({ "tasks": tasks }))
    }

    pub(super) fn handle_task_attach(&self, params: Value) -> RpcResult {
        let req: TaskAttachParams = parse_params(params)?;
        {
            let state = self.lock_state()?;
            if state.registry.get_task(&req.task_id).is_none() {
                return Err((REGISTRY_ERROR, format!("unknown task `{}`", req.task_id)));
            }
        }
        // An agent's worktree is not in the project's own Git.
        let project = project_of(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?
            .unwrap_or_else(|| req.repo_path.clone());
        let worktree = if req.create_worktree {
            let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
                .map_err(err_code(WORKTREE_ERROR))?;
            let agent = req.agent_name.as_deref().unwrap_or(DEFAULT_ATTACH_AGENT);
            let created = store.create(agent).map_err(err_code(WORKTREE_ERROR))?;
            Some((created.id, created.path))
        } else {
            None
        };

        let (attachment, shared, goal, repos) = {
            let mut state = self.lock_state()?;
            let (attachment, shared) = state
                .registry
                .attach_repo(&req.task_id, &project, worktree)
                .map_err(err_code(REGISTRY_ERROR))?;
            let task = state
                .registry
                .get_task(&req.task_id)
                .ok_or_else(|| (REGISTRY_ERROR, format!("unknown task `{}`", req.task_id)))?;
            (attachment, shared, task.goal.clone(), capsule_repos(task))
        };
        self.sync_capsule_repos(&req.task_id, &goal, repos)?;
        Ok(json!({ "attachment": attachment, "shared": shared }))
    }

    pub(super) fn handle_task_detach(&self, params: Value) -> RpcResult {
        let req: TaskDetachParams = parse_params(params)?;
        let (removed, goal, repos) = {
            let mut state = self.lock_state()?;
            let removed = state
                .registry
                .detach_repo(&req.task_id, &req.repo_id)
                .map_err(err_code(REGISTRY_ERROR))?;
            let task = state
                .registry
                .get_task(&req.task_id)
                .ok_or_else(|| (REGISTRY_ERROR, format!("unknown task `{}`", req.task_id)))?;
            (removed, task.goal.clone(), capsule_repos(task))
        };
        self.sync_capsule_repos(&req.task_id, &goal, repos)?;
        Ok(json!({ "removed": removed }))
    }

    pub(super) fn handle_repo_list(&self) -> RpcResult {
        let state = self.lock_state()?;
        Ok(json!({ "repos": state.registry.list_repos() }))
    }
}

fn capsule_repos(task: &TaskRecord) -> Vec<collective::capsule::AttachedRepo> {
    task.attached_repos
        .values()
        .map(TaskAttachment::to_capsule_repo)
        .collect()
}
