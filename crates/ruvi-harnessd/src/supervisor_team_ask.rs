//! How an agent of a team asks for a tool that needs the user's yes, and how
//! the user answers (decision `0049`). Nobody watches these turns, so the
//! call is refused at once and kept: the agent closes, and opens again with
//! the answer.

use std::time::Duration;

use collective::team::{Asked, TeamError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_confirm::{ALLOW, LATER};
use crate::peer::{AGENT_CONFIRM, PeerAsk};
use crate::supervisor::{RpcResult, Supervisor, parse_params};
use crate::supervisor_team::refused;
use crate::team_asks::{call_hash, call_of};
use crate::team_goals::{Goal, Goals};

/// Stands where the client of a chat would: keeps for the user what `agent`
/// asks.
pub(crate) struct KeptForUser<'a> {
    pub goals: &'a Goals,
    pub goal: &'a str,
    pub agent: &'a str,
}

impl PeerAsk for KeptForUser<'_> {
    fn ask(&mut self, method: &str, params: &Value, _timeout: Duration) -> Option<Value> {
        let call = (method == AGENT_CONFIRM).then(|| call_of(params))??;
        let ask = |goal: &mut Goal| goal.team.ask_user(self.agent, call);
        match self.goals.change(self.goal, ask)?.ok()? {
            Asked::Allowed => Some(json!({ ALLOW: true })),
            Asked::Waits => Some(json!({ LATER: true })),
            Asked::TooMany => None,
        }
    }

    fn keeps(&self, method: &str) -> bool {
        method == AGENT_CONFIRM
    }

    fn notify(&mut self, _method: &str, _params: &Value) {}
}

#[derive(Deserialize)]
struct AllowParams {
    goal: String,
    task: String,
    /// Of the call the user read.
    hash: String,
    allow: bool,
}

impl Supervisor {
    /// The user answers a call that waits. A yes is for that call, once.
    pub(crate) fn handle_team_allow(&self, params: Value) -> RpcResult {
        let req: AllowParams = parse_params(params)?;
        self.change_goal(&req.goal, |goal| {
            let work = goal.team.work(&req.task);
            let read = |call: &&_| call_hash(call) == req.hash;
            let call = work.and_then(|work| work.asks().find(read).cloned());
            let call = call.ok_or(TeamError::NotAsked)?;
            goal.team.answer_ask(&req.task, &call, req.allow)
        })?
        .map_err(refused)?;
        Ok(json!({}))
    }
}
