//! Starting an agent on [`Supervisor`]: a new one, or the one a saved chat
//! goes on with (harness ADR `0003`, decision `0024`).

use std::path::PathBuf;
use std::sync::Arc;

use ruvi_harness_sandbox::{RunStop, WorktreeSecretIndex};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_accepted::{AcceptedCode, WithAcceptedCode};
use crate::agent_chat_read::MarkedMessages;
use crate::agent_diagnostics::EditorDiagnostics;
use crate::agent_help::WithHelp;
use crate::agent_mcp_service::AgentToolService;
use crate::agent_rules::{self, MAX_PROJECT_RULES_BYTES, PROJECT_RULES_FILE};
use crate::agent_shell_cargo::TurnMode;
use crate::agent_stats::AgentStats;
use crate::agent_team_forms::WithTeamForms;
use crate::agent_turn_asks::TurnAsks;
use crate::agents::{AGENTS_DIR, AgentInfo, AgentSlot, Claim, LaunchInputs, launch};
use crate::agents_launch::LaunchError;
use crate::allowed::request_tool::WithRequests;
use crate::backend::BackendCapabilities;
use crate::chats::{Chat, ChatKey, Hold, Talk, WorksFor, now};
use crate::config_backends::BackendConfig;
use crate::last_agent;
use crate::models::ModelUse;
use crate::project_chat::tools::ProjectChatTools;
use crate::sign_in::SignInError;
use crate::supervisor::end::restarting;
use crate::supervisor::{
    AGENT_ERROR, CHAT_ERROR, NOT_SIGNED_IN, RpcError, RpcResult, Supervisor, WORKTREE_ERROR,
    err_code, parse_params,
};
use crate::supervisor_agent::{AgentIdParams, ConsolePlace};
use crate::supervisor_models::check_name;
use crate::supervisor_project_chat::{is_project_chat, only_answers};
use crate::supervisor_team_talk::AgentTalk;
use crate::worktrees::closed::delete;
use crate::worktrees::{AgentGit, AgentWorktree, WorktreeStore, project_key};

/// The agent's own git directory, inside its directory.
const GIT_DIR: &str = "git";
/// The lease of an agent that takes no place. Real ones count from 1.
const NO_LEASE: u64 = 0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentStartParams {
    repo_path: PathBuf,
    backend: String,
    /// The model of this agent alone, instead of the one chosen for chats.
    #[serde(default)]
    model: Option<String>,
}

/// What an agent starts with.
struct Start<'a> {
    backend: &'a str,
    config: &'a BackendConfig,
    model: Option<String>,
    store: &'a WorktreeStore,
    worktree: &'a AgentWorktree,
    lease_id: u64,
    hold: Hold,
    /// The chat to go on with.
    resume: Option<&'a Chat>,
    /// The user's saved files, when they were just looked up.
    saved: Option<&'a str>,
    /// It answers in the project's chat, and only reads.
    reads: Option<Reads>,
}

/// An agent of the project's chat.
struct Reads {
    /// What it hears when its conversation starts.
    told: Option<String>,
}

impl Supervisor {
    pub(crate) fn handle_agent_start(&self, params: Value) -> RpcResult {
        let req: AgentStartParams = parse_params(params)?;
        check_name(req.model.as_deref())?;
        let config = self.agent_config(&req.backend)?;
        let chosen = || self.model_of(ModelUse::Chats, &req.backend);
        let model = req.model.clone().or_else(chosen);
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        self.repo_cache.insert(&req.repo_path, &store);
        let lease_id = self.acquire_agent_lease(&req.backend)?;
        let started = self.start_new(&store, (&req.backend, &config, model), lease_id, |_| Ok(()));
        self.answer(lease_id, started)
    }

    /// Starts an agent on the user's saved files in a new worktree, after `prepare` changed it. Leaves
    /// neither behind when it fails; the lease stays the caller's.
    pub(crate) fn start_new(
        &self,
        store: &WorktreeStore,
        (backend, config, model): (&str, &BackendConfig, Option<String>),
        lease_id: u64,
        prepare: impl FnOnce(&AgentWorktree) -> Result<(), RpcError>,
    ) -> Result<(AgentInfo, BackendCapabilities), RpcError> {
        self.make_room(store)?;
        let start = self.saved_start(store).map_err(err_code(WORKTREE_ERROR))?;
        // No cleanup sees the worktree before its agent has it.
        let alone = self.chats.alone();
        store
            .create_at(backend, &start)
            .map_err(err_code(WORKTREE_ERROR))
            .and_then(|worktree| {
                // An id can come again: what another agent had is not for it.
                let _ = self.requests.forget(store.repo_root(), &worktree.id);
                let key = ChatKey::new(store.repo_root(), &worktree.id);
                let started = key
                    .and_then(move |key| alone.hold(&key))
                    .map_err(err_code(CHAT_ERROR))
                    .and_then(|hold| prepare(&worktree).map(|()| hold))
                    .and_then(|hold| {
                        self.start(Start {
                            backend,
                            config,
                            model,
                            store,
                            worktree: &worktree,
                            lease_id,
                            hold,
                            resume: None,
                            saved: Some(&start),
                            reads: None,
                        })
                    });
                started.inspect_err(|_| {
                    let _ = store.remove(&worktree.id, true);
                    if let Ok(key) = ChatKey::new(store.repo_root(), &worktree.id) {
                        self.tidy_chat(&key);
                    }
                })
            })
    }

    /// Goes on with a saved chat: the same agent, with its memory, in its
    /// worktree. One that is gone is made again, which `remade` tells.
    pub(crate) fn handle_chat_continue(&self, params: Value) -> RpcResult {
        let req: AgentIdParams = parse_params(params)?;
        // It would be an agent that can write.
        if is_project_chat(&req.id) {
            return Err(only_answers());
        }
        let store = WorktreeStore::open(&req.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
        self.repo_cache.insert(&req.repo_path, &store);
        let key = ChatKey::new(store.repo_root(), &req.id).map_err(err_code(CHAT_ERROR))?;
        let hold = self.chats.hold(&key).map_err(err_code(CHAT_ERROR))?;
        let mut chat = self.chats.load(&key).map_err(err_code(CHAT_ERROR))?;
        let config = self.agent_config(&chat.backend)?;
        let lease_id = self.acquire_agent_lease(&chat.backend)?;
        let started = self.go_on(&store, &config, lease_id, hold, &mut chat);
        // What was made stays: nothing here says that nobody else uses it.
        let mut answer = self.answer(lease_id, started)?;
        answer["remade"] = json!(chat.remade);
        self.bring_clashing(&store, &req.id);
        Ok(answer)
    }

    fn go_on(
        &self,
        store: &WorktreeStore,
        config: &BackendConfig,
        lease_id: u64,
        hold: Hold,
        chat: &mut Chat,
    ) -> Result<(AgentInfo, BackendCapabilities), RpcError> {
        if store
            .get(&chat.id)
            .map_or(true, |worktree| worktree.missing)
        {
            self.make_room(store)?;
        }
        // Git keeps the record of a locked worktree whose directory is gone,
        // and then refuses to make it again.
        let (worktree, remade) = store
            .unlock_left(&chat.id)
            .and_then(|()| store.get_or_remake(&chat.id, || self.saved_start(store)))
            .map_err(err_code(WORKTREE_ERROR))?;
        // Kept before the agent starts, and until it had a turn: it must be
        // told even if this start fails.
        chat.remade |= remade;
        self.chats
            .store(&hold, chat)
            .map_err(err_code(CHAT_ERROR))?;
        self.start_again(store, &worktree, config, lease_id, hold, chat)
    }

    /// Starts the agent of `chat` in its worktree.
    pub(crate) fn start_again(
        &self,
        store: &WorktreeStore,
        worktree: &AgentWorktree,
        config: &BackendConfig,
        lease_id: u64,
        hold: Hold,
        chat: &Chat,
    ) -> Result<(AgentInfo, BackendCapabilities), RpcError> {
        self.start(Start {
            backend: &chat.backend,
            config,
            model: chat.model.clone(),
            store,
            worktree,
            lease_id,
            hold,
            resume: Some(chat),
            saved: None,
            reads: None,
        })
    }

    /// Starts the agent that answers in the project's chat, told `told` when
    /// its conversation starts. It is in no list and has no place of the
    /// other agents, and it is the caller's to end.
    pub(crate) fn start_reading(
        &self,
        (store, worktree, config): (&WorktreeStore, &AgentWorktree, &BackendConfig),
        hold: Hold,
        chat: &Chat,
        (saved, told): (&str, Option<String>),
    ) -> Result<AgentSlot, RpcError> {
        let started = self.start_apart(Start {
            backend: &chat.backend,
            config,
            model: chat.model.clone(),
            store,
            worktree,
            lease_id: NO_LEASE,
            hold,
            resume: Some(chat),
            saved: Some(saved),
            reads: Some(Reads { told }),
        });
        started.map(|(slot, _)| slot)
    }

    /// Answers with the agent that `started`. One that didn't gives its
    /// lease back.
    fn answer(
        &self,
        lease_id: u64,
        started: Result<(AgentInfo, BackendCapabilities), RpcError>,
    ) -> RpcResult {
        match started {
            Ok((agent, capabilities)) => {
                Ok(json!({ "agent": agent, "capabilities": capabilities }))
            }
            Err(err) => {
                self.release_lease(lease_id);
                Err(err)
            }
        }
    }

    pub(crate) fn agent_config(&self, backend: &str) -> Result<BackendConfig, RpcError> {
        let entry = self
            .config
            .agents
            .get(backend)
            .ok_or_else(|| (AGENT_ERROR, format!("no agent `{backend}` in config")))?;
        entry
            .resolve(backend, &self.sidecars_dir)
            .map_err(err_code(AGENT_ERROR))
    }

    /// The forms that the agent in `worktree` can send, once it is in a team.
    fn agent_talk(&self, store: &WorktreeStore, worktree: &AgentWorktree) -> AgentTalk {
        AgentTalk {
            supervisor: self.clone(),
            root: store.repo_root().to_path_buf(),
            agent: worktree.id.clone(),
        }
    }

    /// What the agent hears before anything else: the rules, when its
    /// conversation starts, and what happened to a chat that goes on.
    fn told_at_start(&self, start: &Start<'_>) -> Result<Option<String>, RpcError> {
        let mut told = Vec::new();
        if !start.resume.is_some_and(Chat::has_session) {
            told.extend(self.rules(start.store, start.saved)?);
        }
        if let Some(reads) = &start.reads {
            told.extend(reads.told.clone());
        } else if let Some(chat) = start.resume {
            told.extend(self.told_first(chat, start.hold.key())?);
        }
        Ok((!told.is_empty()).then(|| told.join("\n\n")))
    }

    /// The user's rules and the project's, from the user's `saved` files and
    /// never from an agent's (decision 0090).
    fn rules(
        &self,
        store: &WorktreeStore,
        saved: Option<&str>,
    ) -> Result<Option<String>, RpcError> {
        let project = saved
            .map_or_else(|| self.saved_start(store), |saved| Ok(saved.to_owned()))
            .and_then(|saved| store.text_at(&saved, PROJECT_RULES_FILE, MAX_PROJECT_RULES_BYTES))
            .map_err(err_code(WORKTREE_ERROR))?;
        Ok(agent_rules::tell(&self.config.rules, &project))
    }

    /// An agent's own `tools`, with what it shares with others: its requests
    /// for access, accepted code, the talk of its team and Ruvi's help.
    fn shared_tools(
        &self,
        tools: Arc<dyn AgentToolService>,
        accepted: &Arc<AcceptedCode>,
        talk: AgentTalk,
        mode: &Arc<TurnMode>,
        stats: &Arc<AgentStats>,
    ) -> Arc<dyn AgentToolService> {
        let asks = Box::new(talk.clone());
        let tools = WithRequests::new(tools, asks, Arc::clone(mode), Arc::clone(stats));
        let tools = Arc::new(WithAcceptedCode::new(Arc::new(tools), Arc::clone(accepted)));
        let tools = Arc::new(WithTeamForms::new(tools, Box::new(talk), Arc::clone(stats)));
        Arc::new(WithHelp::new(tools, self.help.clone(), Arc::clone(stats)))
    }

    /// Starts the agent in its worktree, keeps its chat and lists it.
    fn start(&self, start: Start<'_>) -> Result<(AgentInfo, BackendCapabilities), RpcError> {
        let (store, backend) = (start.store, start.backend);
        let (slot, capabilities) = self.start_apart(start)?;
        let slot = self.agents.insert(slot);
        self.clean_worktrees_later(store);
        // The home only offers another agent first without it.
        let _ = last_agent::save(&self.shared, backend);
        Ok((slot.info.clone(), capabilities))
    }

    /// Starts the agent in its worktree and keeps its chat, but lists it
    /// nowhere. Leaves nothing of its own behind when it fails.
    fn start_apart(&self, start: Start<'_>) -> Result<(AgentSlot, BackendCapabilities), RpcError> {
        let (backend, worktree, store) = (start.backend, start.worktree, start.store);
        let own_program = self.own_program.clone().ok_or_else(|| {
            let problem = "cannot find the ruvi-harnessd executable";
            (AGENT_ERROR, problem.to_owned())
        })?;
        let data_dir = self.collective.data_dir();
        let agent_dir = data_dir
            .join(AGENTS_DIR)
            .join(project_key(store.repo_root()))
            .join(&worktree.id);
        let git = AgentGit::new(agent_dir.join(GIT_DIR));
        let turn_mode = Arc::new(TurnMode::default());
        let asks = Arc::new(TurnAsks::default());
        let commands = RunStop::default();
        let diagnostics = Arc::new(EditorDiagnostics::new(worktree.path.clone()));
        let marked = Arc::new(MarkedMessages::default());
        let stats = Arc::new(AgentStats::open(data_dir, &worktree.id));
        let secret_index = Arc::new(WorktreeSecretIndex::new(worktree.path.clone()));
        let place = ConsolePlace {
            repo_root: store.repo_root(),
            backend,
            worktree,
            git: &git,
            own_git: store
                .worktree_git(worktree)
                .map_err(err_code(WORKTREE_ERROR))?,
            agent_dir: &agent_dir,
            own_program: &own_program,
            commands: commands.clone(),
            secret_index: Arc::clone(&secret_index),
        };
        let (tools, accepted) = self.console_tools(place, &turn_mode, &asks);
        let accepted = Arc::new(accepted);
        let tools = tools
            .with_stats(Arc::clone(&stats))
            .with_diagnostics(Arc::clone(&diagnostics))
            .with_marked(Arc::clone(&marked));
        let talk = self.agent_talk(store, worktree);
        let tools = Arc::new(tools);
        let mut tools = self.shared_tools(tools, &accepted, talk, &turn_mode, &stats);
        if start.reads.is_some() {
            let (root, chat) = (store.repo_root().to_path_buf(), start.hold.key().clone());
            tools = Arc::new(ProjectChatTools::new(tools, self.clone(), root, chat));
        }
        let number = start.resume.map_or(0, |chat| chat.memory);
        let told_first = self.told_at_start(&start)?;
        let claim = Arc::new(claim(store, worktree, start.hold)?);
        let sign_in = self.sign_in_of(backend, start.config);
        let launched = launch(&LaunchInputs {
            limits: self.limits.get(),
            backend_id: backend,
            config: start.config,
            worktree,
            only_reads: start.reads.is_some(),
            store,
            git,
            agent_dir: agent_dir.clone(),
            own_program: &own_program,
            lease_id: start.lease_id,
            mcp_service: tools,
            turn_mode,
            asks,
            commands,
            editor_diagnostics: diagnostics,
            marked,
            accepted,
            stats,
            changes: Arc::clone(self.agents.changes()),
            claim: Arc::clone(&claim),
            memory: self.chats.memory_dir(claim.chat.key(), number),
            model: start.model.clone(),
            resume: start.resume,
            told_first,
            sign_in: sign_in.as_ref(),
            max_env_secrets: self.config.max_env_secrets,
            secret_index: Some(&secret_index),
        });
        let kept = launched
            .map_err(|err| launch_error(&err))
            .and_then(|started| {
                let chat = Chat {
                    model: start.model.clone(),
                    memory: number,
                    ..chat_of(&started.0.info, start.resume)
                };
                match self.chats.store(&claim.chat, &chat) {
                    Ok(()) => Ok(started),
                    Err(err) => {
                        started.0.stop();
                        Err((CHAT_ERROR, err.to_string()))
                    }
                }
            });
        let (slot, capabilities) = kept.inspect_err(|_| {
            let _ = delete(&agent_dir);
        })?;
        // The list to choose from only misses them.
        let _ = self.models.learn(backend, &capabilities.models);
        Ok((slot, capabilities))
    }
}

/// Locks the worktree of the agent that has `chat`.
fn claim(store: &WorktreeStore, worktree: &AgentWorktree, chat: Hold) -> Result<Claim, RpcError> {
    let lock = store.lock_for_agent(&worktree.id);
    Ok(Claim {
        _worktree: Some(lock.map_err(err_code(WORKTREE_ERROR))?),
        chat,
    })
}

/// The chat of the agent `info`, which goes on with `resume` if there is one.
fn chat_of(info: &AgentInfo, resume: Option<&Chat>) -> Chat {
    Chat {
        id: info.id.clone(),
        backend: info.backend.clone(),
        session_id: info.session_id.clone(),
        title: resume.and_then(|chat| chat.title.clone()),
        last_used: now(),
        remade: resume.is_some_and(|chat| chat.remade),
        reviewed: resume.and_then(|chat| chat.reviewed.clone()),
        reviewed_test: resume.is_some_and(|chat| chat.reviewed_test),
        model: None,
        unread: resume.is_some_and(|chat| chat.unread),
        memory: 0,
        works_for: resume.map_or_else(WorksFor::default, |chat| chat.works_for),
        talk: resume.map_or_else(Talk::default, |chat| chat.talk),
    }
}

fn launch_error(err: &LaunchError) -> RpcError {
    let code = match err {
        LaunchError::SignIn(SignInError::Leaves) => return restarting(),
        LaunchError::NotSignedIn(_) => NOT_SIGNED_IN,
        _ => AGENT_ERROR,
    };
    (code, err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::RESTARTING;

    /// The client sends it again, and a team isn't paused for it.
    #[test]
    fn a_start_that_the_end_of_the_daemon_cut_is_no_failure() {
        let code = |err| launch_error(&LaunchError::SignIn(err)).0;
        assert_eq!(code(SignInError::Leaves), RESTARTING);
        assert_eq!(code(SignInError::Failed(String::new())), AGENT_ERROR);
    }
}
