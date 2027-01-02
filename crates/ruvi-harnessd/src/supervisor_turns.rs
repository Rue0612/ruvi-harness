//! `turn/*` JSON-RPC handlers on [`Supervisor`]: a turn goes on without the
//! Ruvi that sent its message, and the next one gets all of it (decision
//! 0077).

use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::AgentSlot;
use crate::kept_turn::{KeptPeer, KeptTurn};
use crate::peer::{PeerAsk, TURNS_KEPT};
use crate::supervisor::leases::turn_text;
use crate::supervisor::{
    AGENT_ERROR, METHOD_NOT_FOUND, RESTARTING, RpcResult, Supervisor, parse_params,
};
use crate::supervisor_agent::{AgentIdParams, AgentPromptParams};
use crate::supervisor_opened_ask::KeptAsks;

/// How every method here starts.
pub(crate) const TURN_METHODS: &str = "turn/";
/// What a chat shows of the answer to `agent/prompt`. The rest, such as the
/// whole reply again, is not kept.
const SHOWN: &[&str] = &[
    "images",
    "planIsOut",
    "proxyKilled",
    "quotaProblem",
    "quotaWarnings",
    "turnUsage",
];

#[derive(Deserialize)]
struct TurnSavedParams {
    #[serde(flatten)]
    chat: AgentIdParams,
    key: String,
}

/// Ends the turn however its request ends, so nobody watches it for ever.
struct Ending<'a>(&'a KeptTurn);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        let error = json!({ "code": AGENT_ERROR, "message": "the agent crashed" });
        self.0.end(json!({ "error": error }));
    }
}

impl Supervisor {
    pub(crate) fn dispatch_turn(
        &self,
        method: &str,
        params: Value,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        match method {
            "turn/watch" => self.handle_turn_watch(params, peer),
            "turn/saved" => self.handle_turn_saved(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// Like [`Self::prompt`], and keeps the turn until a client says that it
    /// saved its blocks.
    pub(crate) fn prompt_kept(
        &self,
        slot: &AgentSlot,
        req: AgentPromptParams,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let mode = match req.mode.unwrap_or(ExecutionMode::Build) {
            ExecutionMode::Plan => "plan",
            ExecutionMode::Build => "build",
        };
        let turn = self.chats.keep_turn(&slot.chat, mode);
        if req
            .message
            .as_ref()
            .is_some_and(|message| message.woke.is_some())
        {
            self.project_chats
                .woke(&slot.chat, &slot.info.repo_root, turn.key());
        }
        let ending = Ending(&turn);
        let answer = self.prompt(slot, req, Some(&mut KeptPeer::new(&turn, peer)));
        if matches!(answer, Err((RESTARTING, _))) {
            // Nothing was done with it, and the client sends it again.
            self.chats.turn_saved(&slot.chat, turn.key());
        } else {
            let end = end_of(&answer, turn.has_output());
            let on_disk = self.config.saved_chats_days > 0;
            self.chats.end_turn(&slot.chat, &turn, end, on_disk);
        }
        drop(ending);
        answer
    }

    /// Runs the turn, and says what `agent/prompt` answers.
    pub(crate) fn prompt(
        &self,
        slot: &AgentSlot,
        req: AgentPromptParams,
        peer: Option<&mut dyn PeerAsk>,
    ) -> RpcResult {
        let collect_images = req.mode.unwrap_or(ExecutionMode::Build) == ExecutionMode::Build;
        let turn = if self.project_chats.agents.has(&slot.chat) {
            let mut kept = KeptAsks {
                supervisor: self,
                chat: &slot.chat,
                peer,
            };
            self.run_turn(slot, req, Some(&mut kept), collect_images)
        } else {
            self.run_turn(slot, req, peer, collect_images)
        };
        self.note_opened(slot, &turn);
        self.close_if_idle(slot);
        let out = turn?;
        let turn_usage = out.usage.summary();
        Ok(json!({
            "report": out.report,
            "text": turn_text(&out.report),
            "images": out.images,
            "planIsOut": out.plan_is_out,
            "proxyKilled": slot.proxy_killed(),
            "quotaProblem": out.quota_problem,
            "quotaWarnings": self.take_soft_warnings(slot),
            "turnUsage": turn_usage,
            "budgetRemaining": self.budget_remaining(),
        }))
    }

    /// Tells the client the chat's turns whose blocks no Ruvi saved, each
    /// from its start, and goes on live with one that runs.
    fn handle_turn_watch(&self, params: Value, peer: Option<&mut dyn PeerAsk>) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        let turns = self.chats.kept_turns(&self.chat_key(&req)?);
        if let Some(peer) = peer {
            let keys: Vec<&str> = turns.iter().map(|turn| turn.key()).collect();
            peer.notify(TURNS_KEPT, &json!({ "turns": keys }));
            for turn in &turns {
                turn.watch(peer, &req.id);
            }
        }
        Ok(json!({}))
    }

    fn handle_turn_saved(&self, params: Value) -> RpcResult {
        let req: TurnSavedParams = parse_params(params)?;
        self.chats.turn_saved(&self.chat_key(&req.chat)?, &req.key);
        Ok(json!({}))
    }
}

/// What is kept of `answer`. The reply is in the output, if any was streamed.
fn end_of(answer: &RpcResult, streamed: bool) -> Value {
    let answer = match answer {
        Ok(answer) => answer,
        Err((code, message)) => {
            return json!({ "error": { "code": code, "message": message } });
        }
    };
    let mut kept = json!({ "report": { "stop_reason": answer["report"]["stop_reason"] } });
    for name in SHOWN {
        kept[name] = answer[name].clone();
    }
    if !streamed {
        kept["text"] = answer["text"].clone();
    }
    json!({ "result": kept })
}

#[cfg(test)]
#[path = "supervisor_turns_tests.rs"]
mod tests;
