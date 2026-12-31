//! What the user does with one agent of a team, `team/pause_agent`,
//! `team/go_on_agent`, `team/stop_agent` and `team/replace_agent`, and what
//! they say to all of them, `team/write` (decision `0099`).
//!
//! Like every `team/*` method, only a client of the daemon's socket can send
//! these, and no sandbox has that socket: no agent can steer another one.
//! They have names of their own, so a service from before an update never
//! takes one for the whole goal.

use collective::team::{Team, TeamError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::supervisor::{RpcResult, Supervisor, parse_params};
use crate::supervisor_team::{TaskParams, refused};

/// The agent is named too: the task may have another one by now.
#[derive(Deserialize)]
struct AgentParams {
    goal: String,
    task: String,
    agent: String,
}

#[derive(Deserialize)]
struct WriteParams {
    goal: String,
    text: String,
}

impl Supervisor {
    /// The agent starts no turn. One that runs ends first, as with a goal.
    pub(crate) fn handle_team_pause_agent(&self, params: Value) -> RpcResult {
        let req: AgentParams = parse_params(params)?;
        self.change_goal(&req.goal, |goal| {
            goal.team.pause_agent(&req.task, &req.agent)
        })?
        .map_err(refused)?;
        Ok(json!({}))
    }

    pub(crate) fn handle_team_go_on_agent(&self, params: Value) -> RpcResult {
        let req: TaskParams = parse_params(params)?;
        self.change_goal(&req.goal, |goal| goal.team.go_on_with(&req.task))?
            .map_err(refused)?;
        Ok(json!({}))
    }

    /// Ends the agent. The user decides what happens to its task.
    pub(crate) fn handle_team_stop_agent(&self, params: Value) -> RpcResult {
        self.end_agent_of_team(params, Team::stop_agent)
    }

    /// Ends the agent, and a new one starts its task.
    pub(crate) fn handle_team_replace_agent(&self, params: Value) -> RpcResult {
        self.end_agent_of_team(params, Team::replace_agent)
    }

    fn end_agent_of_team(
        &self,
        params: Value,
        change: impl FnOnce(&mut Team, &str, &str) -> Result<(), TeamError>,
    ) -> RpcResult {
        let req: AgentParams = parse_params(params)?;
        let (root, changed) = self.change_goal(&req.goal, |goal| {
            let changed = change(&mut goal.team, &req.task, &req.agent);
            (goal.repo_root.clone(), changed)
        })?;
        changed.map_err(refused)?;
        // None when it was closed and waited for others.
        self.close_agent(&root, &req.agent);
        Ok(json!({}))
    }

    /// The user writes to every agent of a goal.
    pub(crate) fn handle_team_write(&self, params: Value) -> RpcResult {
        let req: WriteParams = parse_params(params)?;
        let told = self.change_goal(&req.goal, |goal| goal.team.say(&req.text))?;
        Ok(json!({ "agents": told.map_err(refused)? }))
    }
}
