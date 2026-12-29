//! What the user decides about a task that its agents gave up on:
//! `team/retry`, `team/change_task` and `team/leave_out` (decision `0098`).
//!
//! Like every `team/*` method, only a client of the daemon's socket can send
//! these, and no sandbox has that socket.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::supervisor::{RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params};
use crate::supervisor_drafts::{changed, refused as draft_refused};
use crate::supervisor_team::{TaskParams, no_goal, refused};
use crate::worktrees::WorktreeStore;

/// The next text of the plan, in the place of the one of `hash`. Only `task`
/// is another one in it.
#[derive(Deserialize)]
struct ChangeTaskParams {
    goal: String,
    task: String,
    hash: String,
    text: String,
}

impl Supervisor {
    pub(crate) fn handle_team_retry(&self, params: Value) -> RpcResult {
        let req: TaskParams = parse_params(params)?;
        self.change_goal(&req.goal, |goal| goal.team.retry(&req.task))?
            .map_err(refused)?;
        Ok(json!({}))
    }

    /// Goes on without a task, and without those that can't be done then.
    /// What their agents did stays for the user.
    pub(crate) fn handle_team_leave_out(&self, params: Value) -> RpcResult {
        let req: TaskParams = parse_params(params)?;
        let (root, open) = self.change_goal(&req.goal, |goal| {
            let open = goal.leave_out(&req.task);
            (goal.repo_root.clone(), open)
        })?;
        for agent in open.map_err(refused)? {
            self.close_agent(&root, &agent);
        }
        Ok(json!({}))
    }

    /// The user's own text for a stuck task. No agent starts. What is wrong
    /// with it is an answer and no error, as with a draft.
    pub(crate) fn handle_team_change_task(&self, params: Value) -> RpcResult {
        let req: ChangeTaskParams = parse_params(params)?;
        // Tried on a copy: what the project says of it comes before it counts.
        let tried = self.goals.look(&req.goal, |goal| {
            let mut team = goal.team.clone();
            let tried = team.change_task(&req.task, &req.text);
            tried.map(|()| (goal.repo_root.clone(), team.plan().clone()))
        });
        if let Ok((root, mut plan)) = tried.ok_or_else(|| no_goal(&req.goal))? {
            let store = WorktreeStore::open(&root, self.collective.data_dir())
                .map_err(err_code(WORKTREE_ERROR))?;
            // The project has the tests of those the user accepted.
            plan.tasks.retain(|task| task.id == req.task);
            self.check_new_tests(&store, &plan)?;
        }
        let change = self.change_goal(&req.goal, |goal| {
            goal.change_task(&req.task, &req.hash, &req.text)
        })?;
        changed(change).map_err(|err| draft_refused(&err))
    }
}
