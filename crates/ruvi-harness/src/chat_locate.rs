//! Where the agent of a chat works.

use std::path::{Path, PathBuf};

use ruvi_harnessd::client::DaemonClient;
use ruvi_harnessd::worktrees::{AgentWorktree, WorktreeError};
use serde_json::{Value, json};

use super::Target;

fn call(target: &Target, method: &str, params: &Value) -> Result<Value, String> {
    DaemonClient::new(&target.socket)
        .call(method, params)
        .map_err(|err| format!("{}: {err}", target.id))
}

/// The worktree of agent `id`, running or not. Blocks on the daemon.
pub fn worktree(target: &Target) -> Result<PathBuf, String> {
    let its = json!({ "repoPath": target.project_root, "id": target.id });
    let found = call(target, "worktree/get", &its)?;
    let worktree: AgentWorktree =
        serde_json::from_value(found["worktree"].clone()).map_err(|err| err.to_string())?;
    if worktree.missing {
        return Err(WorktreeError::Gone(worktree.id).to_string());
    }
    Ok(worktree.path)
}

/// The worktree of running agent `id`, or why there is no chat with it.
/// Blocks on the daemon.
pub fn locate(target: &Target) -> Result<PathBuf, String> {
    let worktree = worktree(target)?;
    let running = call(target, "agent/list", &Value::Null)?;
    if is_running(&running, &target.id, &worktree) {
        Ok(worktree)
    } else {
        Err(format!(
            "{}: not running; start an agent with :Harness start",
            target.id
        ))
    }
}

/// Whether `agent/list` shows agent `id` working in `worktree`: the same id
/// in another repository is another agent.
#[must_use]
pub fn is_running(list: &Value, id: &str, worktree: &Path) -> bool {
    list["agents"].as_array().is_some_and(|agents| {
        agents.iter().any(|a| {
            a["id"].as_str() == Some(id) && a["worktree"].as_str().map(Path::new) == Some(worktree)
        })
    })
}
