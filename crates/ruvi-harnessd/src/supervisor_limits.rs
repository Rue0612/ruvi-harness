//! `limit/*` on [`Supervisor`]: the user sees and changes the spending limits
//! inside the harness (decision `0057`). Only the user reaches the daemon's
//! socket; no tool of an agent leads here.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{AGENT_ERROR, INVALID_PARAMS, NOT_NOW, RpcError, RpcResult, Supervisor, parse_params};
use crate::agents::AgentSlot;
use crate::limits::{Chosen, Figure};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitListParams {
    /// With `id`, the running agent to tell about too.
    #[serde(default)]
    repo_path: Option<PathBuf>,
    #[serde(default)]
    id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum For {
    /// All agents together.
    All,
    /// Each agent that starts from now on.
    Each,
    /// One running agent, while it runs.
    Agent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitSetParams {
    #[serde(rename = "for")]
    for_what: For,
    figure: Figure,
    /// `None` is no limit.
    cap: Option<u64>,
    #[serde(default)]
    repo_path: Option<PathBuf>,
    #[serde(default)]
    id: Option<String>,
}

pub(super) fn not_changed(err: &io::Error) -> RpcError {
    let busy = err.kind() == io::ErrorKind::TimedOut;
    (if busy { NOT_NOW } else { AGENT_ERROR }, err.to_string())
}

impl Supervisor {
    /// What was spent and what may be. An agent that doesn't run is left out.
    pub(crate) fn handle_limit_list(&self, params: Value) -> RpcResult {
        let req: LimitListParams = parse_params(params)?;
        let slot = match (req.repo_path, req.id) {
            (Some(path), Some(id)) => self.agents.get(&self.repo_root_of(&path)?, &id),
            _ => None,
        };
        Ok(self.list_limits(slot.as_ref()))
    }

    /// Changes one limit. It counts at once.
    pub(crate) fn handle_limit_set(&self, params: Value) -> RpcResult {
        let req: LimitSetParams = parse_params(params)?;
        if req.cap == Some(0) {
            return Err((INVALID_PARAMS, "a limit can't be zero".to_owned()));
        }
        let mut slot = None;
        match req.for_what {
            For::All => self.set_all(req.figure, req.cap)?,
            For::Each => self.set_each(req.figure, req.cap)?,
            For::Agent => {
                let (Some(path), Some(id)) = (req.repo_path, req.id) else {
                    return Err((INVALID_PARAMS, "which agent?".to_owned()));
                };
                let agent = self.agent_slot(&path, &id)?;
                agent.spend().set_cap(req.figure, req.cap);
                slot = Some(agent);
            }
        }
        self.agents.changes().tell();
        Ok(self.list_limits(slot.as_ref()))
    }

    /// The breaker always has a limit: it is what stops a runaway team.
    fn set_all(&self, figure: Figure, cap: Option<u64>) -> Result<(), RpcError> {
        let cap = cap.ok_or_else(|| {
            let why = "all agents together always have a limit";
            (INVALID_PARAMS, why.to_owned())
        })?;
        self.limits
            .change(|saved| match figure {
                Figure::Cost => saved.all.cost = Some(cap),
                Figure::Tokens => saved.all.tokens = Some(cap),
            })
            .map_err(|err| not_changed(&err))
    }

    fn set_each(&self, figure: Figure, cap: Option<u64>) -> Result<(), RpcError> {
        let chosen = Some(Chosen { cap });
        self.limits
            .change(|saved| match figure {
                Figure::Cost => saved.each.cost = chosen,
                Figure::Tokens => saved.each.tokens = chosen,
            })
            .map_err(|err| not_changed(&err))
    }

    fn list_limits(&self, slot: Option<&Arc<AgentSlot>>) -> Value {
        let snapshot = self.quota_snapshot();
        let (limits, usage) = (snapshot.limits, snapshot.usage);
        let each = self.limits.get().each;
        // Whether an agent table of the config sets one.
        let tables = &self.config.agents;
        let config_cost = tables.values().any(|t| t.max_session_cost_micros.is_some());
        let config_tokens = tables.values().any(|t| t.max_session_tokens.is_some());
        let each_of = |chosen: Option<Chosen>, in_config: bool| {
            json!({
                "cap": chosen.and_then(|chosen| chosen.cap),
                "fromConfig": chosen.is_none() && in_config,
            })
        };
        let agent = slot.map(|slot| {
            let spend = slot.spend();
            let (used, cap) = (spend.spent(), spend.cap());
            json!({
                "id": slot.info.id,
                "cost": { "used": used.cost_micros, "cap": cap.cost_micros },
                "tokens": { "used": used.tokens, "cap": cap.tokens },
                "cached": used.cached_tokens,
            })
        });
        json!({
            "all": {
                "cost": {
                    "used": usage.cost_micros_used,
                    "cap": limits.max_session_cost_micros,
                },
                "tokens": { "used": usage.tokens_used, "cap": limits.max_session_tokens },
                "cached": usage.cached_tokens_used,
            },
            "each": {
                "cost": each_of(each.cost, config_cost),
                "tokens": each_of(each.tokens, config_tokens),
            },
            "agent": agent,
        })
    }
}
