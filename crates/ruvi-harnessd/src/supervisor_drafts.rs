//! What the user does with a plan that waits: `team/plan`, `team/change`,
//! `team/undo`, `team/approve` and `team/refuse` (decision `0038`), and how
//! an agent leaves a plan for the user.
//!
//! Like every `team/*` method, only a client of the daemon's socket can send
//! these, and no sandbox has that socket: an agent can write a plan, never
//! approve one.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use collective::plan::Plan;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_shell_cargo::TurnMode;
use crate::agent_team::{PlanDrafts, TeamProposals, Waiting};
use crate::agent_turn_asks::TurnAsks;
use crate::hidden_chars::{show_hidden, show_hidden_lines};
use crate::supervisor::{
    INVALID_PARAMS, RpcError, RpcResult, Supervisor, WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_project_chat::is_project_chat;
use crate::team_goals::{DraftError, Goal, NewDraft};
use crate::worktrees::WorktreeStore;

/// Said of a plan that has no text for an editor, which no plan that was read
/// is.
const NO_TEXT: &str = "that plan can't be written as text";

#[derive(Deserialize)]
struct PlanParams {
    goal: String,
    /// With the text proposed for this task, which is stuck.
    #[serde(default)]
    fix: Option<String>,
}

/// An answer to a draft. It is for the text of `hash` only.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DraftParams {
    goal: String,
    hash: String,
    #[serde(default)]
    max_tokens: Option<u64>,
}

/// The next text of a draft, in the place of the one of `hash`.
#[derive(Deserialize)]
struct ChangeParams {
    goal: String,
    hash: String,
    text: String,
}

/// The plans of one agent, for its `propose_team` tool.
#[derive(Debug)]
struct AgentDrafts {
    supervisor: Supervisor,
    repo_root: PathBuf,
    backend: String,
    agent: String,
}

impl PlanDrafts for AgentDrafts {
    fn keep(&self, text: &str, plan: &Plan, replaces: Option<&str>) -> Result<Waiting, String> {
        let supervisor = &self.supervisor;
        let own = (self.repo_root.as_path(), self.agent.as_str());
        let message = supervisor.planning_message(own, replaces)?;
        let store = WorktreeStore::open(&self.repo_root, supervisor.collective.data_dir())
            .map_err(|err| err.to_string())?;
        if let Some(goal) = replaces.filter(|id| supervisor.runs_plan_of(own, id)) {
            let task = supervisor.keep_fix(&store, goal, text)?;
            message.inspect(|message| message.names_plan(goal, &show_hidden(&plan.goal)));
            return Ok(Waiting::Fix(task));
        }
        let new_tests = supervisor.check_new_tests(&store, plan);
        new_tests.map_err(|(_, why)| why)?;
        let stubs = supervisor.check_stubs(&store, plan);
        stubs.map_err(|(_, why)| why)?;
        let new = NewDraft {
            repo_root: self.repo_root.clone(),
            backend: self.backend.clone(),
            by: self.agent.clone(),
            text: text.to_owned(),
        };
        let kept = supervisor.goals.propose(&new, replaces);
        let id = kept.map_err(|err| err.to_string())?;
        message.inspect(|message| message.names_plan(&id, &show_hidden(&plan.goal)));
        Ok(Waiting::Draft(id))
    }

    fn text(&self, id: &str) -> Result<String, String> {
        let own = (self.repo_root.as_path(), self.agent.as_str());
        if self.supervisor.runs_plan_of(own, id) {
            let text = self.supervisor.goals.look(id, Goal::text).flatten();
            return text.map(|(text, _)| text).ok_or_else(|| NO_TEXT.to_owned());
        }
        let text = self.supervisor.goals.text_for(own, id);
        text.map_err(|err| err.to_string())
    }
}

impl Supervisor {
    /// The `propose_team` tool of `agent`, which runs as `backend` in the
    /// project at `repo_root`. `None` unless the config turns teams on.
    pub(crate) fn team_proposals(
        &self,
        (repo_root, backend, agent): (&Path, &str, &str),
        mode: &Arc<TurnMode>,
        asks: &Arc<TurnAsks>,
    ) -> Option<TeamProposals> {
        self.config.teams.then(|| {
            let drafts = AgentDrafts {
                supervisor: self.clone(),
                repo_root: repo_root.to_path_buf(),
                backend: backend.to_owned(),
                agent: agent.to_owned(),
            };
            let tool = TeamProposals::new(Arc::clone(mode), Arc::clone(asks), Box::new(drafts));
            if is_project_chat(agent) {
                tool.of_project_chat()
            } else {
                tool
            }
        })
    }

    /// The plan of a goal or of a draft, for its pages.
    pub(crate) fn handle_team_plan(&self, params: Value) -> RpcResult {
        let req: PlanParams = parse_params(params)?;
        let plan = match &req.fix {
            Some(task) => self.goals.plan_with_fix(&req.goal, task),
            None => self.goals.plan(&req.goal),
        };
        plan.ok_or_else(|| refused(&DraftError::Unknown(show_hidden(&req.goal))))
    }

    /// The user said yes to a plan they read: its agents start.
    pub(crate) fn handle_team_approve(&self, params: Value) -> RpcResult {
        let req: DraftParams = parse_params(params)?;
        let known = self.goals.look_at_draft(&req.goal, &req.hash, |goal| {
            let plan = goal.team.plan().clone();
            (goal.repo_root.clone(), goal.backend.clone(), plan)
        });
        let (root, backend, plan) = known.map_err(|err| refused(&err))?;
        // Checked again: the config and the project may be others now.
        self.agent_config(&backend)?;
        let store = WorktreeStore::open(&root, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        self.check_new_tests(&store, &plan)?;
        self.check_stubs(&store, &plan)?;
        let approved = self.goals.approve(&req.goal, &req.hash, req.max_tokens);
        approved.map_err(|err| refused(&err))?;
        self.run_goal(&req.goal);
        Ok(json!({ "goal": req.goal }))
    }

    /// The user's own text for a draft. What is wrong with it is an answer
    /// and no error: the editor shows each problem on its line.
    pub(crate) fn handle_team_change(&self, params: Value) -> RpcResult {
        let req: ChangeParams = parse_params(params)?;
        let change = self.goals.rewrite(&req.goal, &req.hash, &req.text);
        changed(change).map_err(|err| refused(&err))
    }

    /// Back to the text before the last change.
    pub(crate) fn handle_team_undo(&self, params: Value) -> RpcResult {
        let req: DraftParams = parse_params(params)?;
        let hash = self.goals.undo(&req.goal, &req.hash);
        Ok(json!({ "hash": hash.map_err(|err| refused(&err))? }))
    }

    /// The user said no to a plan: it goes.
    pub(crate) fn handle_team_refuse(&self, params: Value) -> RpcResult {
        let req: DraftParams = parse_params(params)?;
        let gone = self.goals.refuse(&req.goal, &req.hash);
        gone.map_err(|err| refused(&err))?;
        Ok(json!({}))
    }
}

/// What the editor hears of a text the user wrote: its hash, or each problem
/// with its line.
pub(crate) fn changed(change: Result<String, DraftError>) -> Result<Value, DraftError> {
    match change {
        Ok(hash) => Ok(json!({ "hash": hash, "problems": [] })),
        Err(DraftError::Invalid(problems)) => {
            let problems = problems.iter().map(|problem| {
                json!({
                    "line": problem.line,
                    "message": show_hidden_lines(&problem.message),
                })
            });
            Ok(json!({ "problems": problems.collect::<Vec<_>>() }))
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn refused(err: &DraftError) -> RpcError {
    (INVALID_PARAMS, err.to_string())
}
