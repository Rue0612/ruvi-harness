//! What an agent that the project's chat opened may do only with the user's
//! yes (decision `0118`). Nobody has to be there: the call is refused for now
//! and kept, and the agent goes on by itself once the user answered.

use std::path::Path;
use std::thread;
use std::time::Duration;

use collective::team::{Asked, Call, TeamError};
use ruvi_harness_sandbox::ExecutionMode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_confirm::{ALLOW, LATER};
use crate::agents::AgentSlot;
use crate::allowed::requests::Who;
use crate::chats::messages::Block;
use crate::chats::{ChatKey, now};
use crate::lifetime::{Busy, Kind};
use crate::peer::{AGENT_CONFIRM, PeerAsk};
use crate::project_chat::opened::OpenedAgents;
use crate::supervisor::end::restarting;
use crate::supervisor::{
    AGENT_ERROR, CHAT_ERROR, INVALID_PARAMS, NOT_NOW, RESTARTING, RpcError, RpcResult, Supervisor,
    err_code, parse_params,
};
use crate::supervisor_agent::{AgentIdParams, AgentPromptParams};
use crate::supervisor_team_run::LONGEST_WAIT;
use crate::team_asks::call_of;

/// What the agent is told after the answers.
const GO_ON: &str = "(The user answered what you asked. Go on with your part.)";
/// The `writer` of the blocks that say why it waits or could not.
const NOTICE: &str = "go-on";
/// The plan of the agent's AI ran out, as `agent/prompt` says it.
const PLAN_IS_OUT: &str = "planIsOut";

/// Stands between the turn of such an agent and `peer`: keeps for the user
/// what the agent asks.
pub(crate) struct KeptAsks<'a, 'p> {
    pub(crate) supervisor: &'a Supervisor,
    pub(crate) chat: &'a ChatKey,
    pub(crate) peer: Option<&'a mut (dyn PeerAsk + 'p)>,
}

impl PeerAsk for KeptAsks<'_, '_> {
    fn ask(&mut self, method: &str, params: &Value, timeout: Duration) -> Option<Value> {
        if method != AGENT_CONFIRM {
            return self.peer.as_deref_mut()?.ask(method, params, timeout);
        }
        let agents = &self.supervisor.project_chats.agents;
        let asked = agents.ask(self.chat, call_of(params)?)?;
        self.supervisor.save_opened(self.chat);
        self.supervisor.agents.changes().tell();
        match asked {
            Asked::Allowed => Some(json!({ ALLOW: true })),
            Asked::Waits => Some(json!({ LATER: true })),
            Asked::TooMany => None,
        }
    }

    fn keeps(&self, method: &str) -> bool {
        method == AGENT_CONFIRM
    }

    fn notify(&mut self, method: &str, params: &Value) {
        if let Some(peer) = self.peer.as_deref_mut() {
            peer.notify(method, params);
        }
    }
}

#[derive(Deserialize)]
struct AllowParams {
    #[serde(flatten)]
    agent: AgentIdParams,
    /// Of the call the user read.
    hash: String,
    allow: bool,
}

impl Supervisor {
    /// The user answers a call that waits, and its agent goes on. A yes is
    /// for that call, once.
    pub(crate) fn handle_agent_allow(&self, params: Value) -> RpcResult {
        let req: AllowParams = parse_params(params)?;
        let root = self.repo_root_of(&req.agent.repo_path)?;
        let key = ChatKey::new(&root, &req.agent.id).map_err(err_code(CHAT_ERROR))?;
        self.learn_opened(&root, &key);
        self.answer_opened(&root, key, |agents, key| {
            agents.answer(key, &req.hash, req.allow)
        })?;
        Ok(json!({}))
    }

    /// Learns whether the project's chat opened the agent of `key`: after a
    /// restart, nothing may have listed it.
    pub(crate) fn learn_opened(&self, root: &Path, key: &ChatKey) {
        if let Ok(chat) = self.chats.load(key) {
            self.project_chats.agents.learn(root, &chat);
        }
    }

    /// Takes an answer of the user with `answer`, which says whether the
    /// agent of `key` has to go on, and makes it.
    pub(crate) fn answer_opened(
        &self,
        root: &Path,
        key: ChatKey,
        answer: impl FnOnce(&OpenedAgents, &ChatKey) -> Result<bool, TeamError>,
    ) -> Result<(), RpcError> {
        // Before the answer is taken, so none is lost.
        let busy = self.life.enter(Kind::Turn).ok_or_else(restarting)?;
        let agents = &self.project_chats.agents;
        let starts = {
            let _closing = agents.closing();
            answer(agents, &key)
        };
        let starts = starts.map_err(|err| (INVALID_PARAMS, err.to_string()))?;
        self.save_opened(&key);
        self.agents.changes().tell();
        if starts {
            let (supervisor, root) = (self.clone(), root.to_owned());
            thread::spawn(move || supervisor.go_on_opened(&root, &key, busy));
        }
        Ok(())
    }

    /// An agent that the project's chat opened needs the user for a command.
    /// `false` for any other agent.
    pub(crate) fn request_opened(&self, who: &Who, call: &Call) -> bool {
        let Ok(key) = ChatKey::new(&who.root, &who.agent) else {
            return false;
        };
        let limits = self.config.access_limits();
        let agents = &self.project_chats.agents;
        let Some(is_asked) = agents.request(&key, call.clone(), limits) else {
            return false;
        };
        if is_asked {
            self.save_opened(&key);
            self.agents.changes().tell();
        }
        true
    }

    /// Runs turns of the agent of `key` until it heard every answer.
    fn go_on_opened(&self, root: &Path, key: &ChatKey, busy: Busy) {
        if let Err((code, why)) = self.tell_answers(root, key, busy) {
            eprintln!("ruvi-harnessd: agent `{}` does not go on: {why}", key.id());
            if code != RESTARTING {
                self.show_notice(key, &format!("It could not go on: {why}"));
            }
        }
        // Only what went wrong leaves any.
        if !self.project_chats.agents.rests(key) {
            self.project_chats.agents.cannot_go_on(key);
            self.save_opened(key);
        }
        self.agents.changes().tell();
    }

    fn tell_answers(&self, root: &Path, key: &ChatKey, mut busy: Busy) -> Result<(), RpcError> {
        let mut waits = false;
        loop {
            if let Some(slot) = self.agents.get(root, key.id()) {
                // A turn that runs may use a yes by itself.
                drop(slot.backend.lock());
            }
            if self.project_chats.agents.rests(key) {
                return Ok(());
            }
            let seen = self.agents.changes().count();
            let slot = match self.open_slot(root, key.id()) {
                // It waits for a place, also for one that this project has.
                // Meanwhile it holds nothing, not even the daemon.
                Err((NOT_NOW, why)) => {
                    drop(busy);
                    if !std::mem::replace(&mut waits, true) {
                        self.show_notice(key, &format!("It waits for a place: {why}"));
                    }
                    self.agents.changes().wait(seen, LONGEST_WAIT);
                    busy = self.life.enter(Kind::Turn).ok_or_else(restarting)?;
                    continue;
                }
                slot => slot?,
            };
            let answer = self.prompt_kept(&slot, go_on(root, key.id()), None);
            // The kept turn says why it failed.
            let went_on = answer.is_ok_and(|answer| answer[PLAN_IS_OUT] != true);
            if !went_on {
                return Ok(());
            }
        }
    }

    /// Says `text` in the agent's chat: why it waits, or could not go on.
    fn show_notice(&self, key: &ChatKey, text: &str) {
        let at = now();
        let block = Block {
            writer: NOTICE.to_owned(),
            block: at,
            kind: "notice".to_owned(),
            text: text.to_owned(),
            names: None,
            at: Some(at),
        };
        if let Err(err) = self.save_blocks(key, vec![block]) {
            eprintln!("ruvi-harnessd: chat `{}`: {err}", key.id());
        }
    }

    /// The agent `id`, opened again if it ended.
    fn open_slot(&self, root: &Path, id: &str) -> Result<std::sync::Arc<AgentSlot>, RpcError> {
        if let Some(slot) = self.agents.get(root, id) {
            return Ok(slot);
        }
        self.handle_chat_continue(json!({ "repoPath": root, "id": id }))?;
        let closed = || (AGENT_ERROR, "it ended at once".to_owned());
        self.agents.get(root, id).ok_or_else(closed)
    }

    /// A turn of `slot` starts: what its agent hears of the user's answers to
    /// all it asked.
    pub(crate) fn answers(&self, slot: &AgentSlot) -> Vec<String> {
        let mut heard: Vec<String> = self.access_news(slot).into_iter().collect();
        let agents = &self.project_chats.agents;
        if agents.has(&slot.chat) {
            heard.extend(agents.turn_starts(&slot.chat));
            self.save_opened(&slot.chat);
        }
        heard
    }
}

/// The turn that makes the agent go on.
fn go_on(root: &Path, id: &str) -> AgentPromptParams {
    AgentPromptParams {
        repo_path: root.to_owned(),
        id: id.to_owned(),
        prompt: GO_ON.to_owned(),
        mode: Some(ExecutionMode::Build),
        confirm: true,
        keep: true,
        cancelled: None,
        message: None,
        goal: None,
        diagnostics: None,
        marked: Vec::new(),
        images: Vec::new(),
    }
}
