//! `model/*` and `agent/model` on [`Supervisor`]: the user chooses the AI
//! models inside the harness (decision `0042`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agents::{AgentSlot, harness_mcp_servers};
use crate::backend::{AgentBackend, BackendKind, ModelDescriptor, SessionOpenRequest};
use crate::chats::ChatKey;
use crate::hidden_chars::show_hidden;
use crate::last_agent;
use crate::model_probe;
use crate::models::{ModelChoice, ModelUse, is_model_name};
use crate::supervisor::{
    AGENT_ERROR, CHAT_ERROR, INVALID_PARAMS, RpcError, RpcResult, Supervisor, err_code,
    parse_params,
};
use crate::supervisor_handover::ENDED;
use crate::supervisor_project_chat::is_project_chat;

/// Most characters of why a driver could not say its models.
const MAX_PROBLEM: usize = 200;

#[derive(Deserialize)]
struct ModelSetParams {
    #[serde(rename = "for")]
    for_what: ModelUse,
    /// `None` goes back to the default.
    #[serde(default)]
    choice: Option<ModelChoice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentModelParams {
    repo_path: PathBuf,
    id: String,
    /// Another agent of the config, to take the place of this one.
    #[serde(default)]
    agent: Option<String>,
    /// `None` for the one the agent uses by itself.
    #[serde(default)]
    model: Option<String>,
}

/// The model of a running agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunningModel {
    /// What its session was opened with.
    pub now: Option<String>,
    /// What its next turn runs.
    pub next: Option<String>,
}

impl RunningModel {
    /// One that runs `model`.
    #[must_use]
    pub fn new(model: Option<String>) -> Self {
        Self {
            now: model.clone(),
            next: model,
        }
    }
}

impl Supervisor {
    /// What the user chose for `for_what`, with the default as the fallback.
    pub(crate) fn chosen_model(&self, for_what: ModelUse) -> Option<ModelChoice> {
        self.models.chosen(for_what, |agent| self.can_start(agent))
    }

    /// The model that `agent` runs for `for_what`. `None` when the choice is
    /// about another agent.
    pub(crate) fn model_of(&self, for_what: ModelUse, agent: &str) -> Option<String> {
        self.chosen_model(for_what)
            .filter(|choice| choice.agent == agent)?
            .model
    }

    /// Whether the config has `agent`, of a kind that starts.
    pub(crate) fn can_start(&self, agent: &str) -> bool {
        let config = self.config.agents.get(agent);
        config.is_some_and(|config| config.kind != BackendKind::Acp)
    }

    /// The configured agents, for completion and the home: id and kind only,
    /// never the command, environment or credentials of an agent. `last` is
    /// the one chosen for chats, or else the one started last.
    pub(crate) fn handle_backend_list(&self) -> Value {
        let backends: Vec<Value> = self
            .config
            .agents
            .iter()
            .map(|(id, backend)| json!({ "id": id, "kind": backend.kind }))
            .collect();
        let chosen = self
            .chosen_model(ModelUse::Chats)
            .map(|chosen| chosen.agent);
        let last = chosen
            .or_else(|| last_agent::load(&self.shared))
            .filter(|id| self.config.agents.contains_key(id));
        json!({ "backends": backends, "last": last })
    }

    /// The choices, and the models of each agent as it told them last.
    pub(crate) fn handle_model_list(&self) -> Value {
        self.list_models(&BTreeMap::new())
    }

    /// `model/list`. With `ask`, a driver that never said which models it has
    /// is started to say it, and the list tells why one couldn't.
    pub(crate) fn handle_model_ask(&self, params: &Value) -> Value {
        let ask = params.get("ask").and_then(Value::as_bool) == Some(true);
        let problems = if ask {
            self.ask_for_models()
        } else {
            BTreeMap::new()
        };
        self.list_models(&problems)
    }

    fn ask_for_models(&self) -> BTreeMap<&str, String> {
        let _one_at_a_time = self.models.probing();
        let mut problems = BTreeMap::new();
        for (id, config) in &self.config.agents {
            if config.kind != BackendKind::Driver || self.models.has_seen(id) {
                continue;
            }
            let asked = self.ask_driver(id);
            let kept = asked.and_then(|models: Vec<ModelDescriptor>| {
                let kept = self.models.learn(id, &models);
                kept.map_err(|err| err.to_string())
            });
            if let Err(problem) = kept {
                // The driver wrote it, so it isn't trusted.
                let problem = show_hidden(&problem);
                problems.insert(id.as_str(), problem.chars().take(MAX_PROBLEM).collect());
            }
        }
        problems
    }

    fn ask_driver(&self, id: &str) -> Result<Vec<ModelDescriptor>, String> {
        let config = self.agent_config(id).map_err(|(_, problem)| problem)?;
        let own_program = self.own_program.as_deref();
        let own_program = own_program.ok_or("there is no sandbox to start it in")?;
        let data_dir = self.collective.data_dir();
        model_probe::models_of(id, &config, data_dir, own_program).map_err(|err| err.to_string())
    }

    fn list_models(&self, problems: &BTreeMap<&str, String>) -> Value {
        let known = self.config.agents.keys().filter(|id| self.can_start(id));
        let agents = known.map(|id| {
            let mut agent = json!({
                "id": id,
                "models": self.models.seen(id),
                "resolved": self.models.resolved(id),
            });
            if let Some(problem) = problems.get(id.as_str()) {
                agent["problem"] = json!(problem);
            }
            agent
        });
        let own = |for_what| {
            let choice = self.models.own(for_what);
            choice.filter(|choice| self.can_start(&choice.agent))
        };
        json!({
            "default": own(ModelUse::Default),
            "chats": own(ModelUse::Chats),
            "orchestrator": own(ModelUse::Orchestrator),
            "team": own(ModelUse::Team),
            "agents": agents.collect::<Vec<_>>(),
        })
    }

    /// Changes one choice. Agents that already work keep their model.
    pub(crate) fn handle_model_set(&self, params: Value) -> RpcResult {
        let req: ModelSetParams = parse_params(params)?;
        if let Some(choice) = &req.choice {
            self.check_choice(choice)?;
        }
        self.models
            .choose(req.for_what, req.choice)
            .map_err(err_code(AGENT_ERROR))?;
        Ok(self.handle_model_list())
    }

    /// Changes the model of one agent, or has another take its place. An
    /// agent that had a turn keeps its memory with a new model, from its next
    /// turn on, also when it ended and its chat goes on later.
    pub(crate) fn handle_agent_model(&self, params: Value) -> RpcResult {
        let req: AgentModelParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        let key = ChatKey::new(&root, &req.id).map_err(err_code(CHAT_ERROR))?;
        let is_project = is_project_chat(&req.id);
        let chat = self.chats.load(&key).map_err(err_code(CHAT_ERROR))?;
        let choice = ModelChoice {
            agent: req.agent.unwrap_or_else(|| chat.backend.clone()),
            model: req.model,
        };
        self.check_choice(&choice)?;
        if is_project {
            let (agent, model) = (choice.agent.clone(), choice.model.clone());
            self.change_project_chat_ai(choice)?;
            return Ok(json!({ "id": req.id, "agent": agent, "model": model }));
        }
        let slot = self.agents.get(&root, &req.id);
        if choice.agent == chat.backend && chat.has_session() {
            self.keep_model(&key, choice.model.clone())?;
            if let Some(slot) = slot {
                slot.model().next.clone_from(&choice.model);
                self.agents.changes().tell();
            }
        } else {
            let slot = slot.ok_or_else(|| (INVALID_PARAMS, ENDED.to_owned()))?;
            self.change_agent(&slot, choice.clone())?;
        }
        Ok(json!({ "id": req.id, "agent": choice.agent, "model": choice.model }))
    }

    fn check_choice(&self, choice: &ModelChoice) -> Result<(), RpcError> {
        if !self.can_start(&choice.agent) {
            let agent = show_hidden(&choice.agent);
            return Err((INVALID_PARAMS, format!("no agent `{agent}` in config")));
        }
        check_name(choice.model.as_deref())
    }

    fn keep_model(&self, key: &ChatKey, model: Option<String>) -> Result<(), RpcError> {
        let kept = self.chats.change(key, |chat| chat.model = model);
        kept.map(drop).map_err(err_code(CHAT_ERROR))
    }

    /// Opens the session of the agent again when the user chose another
    /// model for it. The agent keeps its memory. When the provider refuses,
    /// it stays with the model it had.
    pub(crate) fn switch_model(
        &self,
        slot: &AgentSlot,
        backend: &mut dyn AgentBackend,
    ) -> Result<(), RpcError> {
        let wanted = slot.model().clone();
        if wanted.next == wanted.now {
            return Ok(());
        }
        let own_program = self.own_program.as_deref();
        let opened = backend.open_session(&SessionOpenRequest {
            task_id: slot.info.id.clone(),
            cwd: slot.info.worktree.clone(),
            model: wanted.next.clone(),
            resume_session_id: Some(slot.info.session_id.clone()),
            capsule_context: None,
            mcp_servers: own_program.map(harness_mcp_servers).unwrap_or_default(),
        });
        let problem = match opened {
            Ok(session) if session.session_id == slot.info.session_id => {
                slot.model().now = wanted.next;
                return Ok(());
            }
            Ok(_) => "it started another conversation".to_owned(),
            Err(err) => err.to_string(),
        };
        slot.model().next.clone_from(&wanted.now);
        self.keep_model(&slot.chat, wanted.now)?;
        let name = wanted.next.unwrap_or_else(|| "its own model".to_owned());
        let id = &slot.info.id;
        Err((
            AGENT_ERROR,
            format!("agent `{id}` can't change to {name}: {problem}. It keeps the model it had"),
        ))
    }
}

pub(crate) fn check_name(model: Option<&str>) -> Result<(), RpcError> {
    match model {
        Some(name) if !is_model_name(name) => Err((
            INVALID_PARAMS,
            format!("`{}` is not the name of a model", show_hidden(name)),
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[path = "supervisor_models_tests.rs"]
mod tests;
