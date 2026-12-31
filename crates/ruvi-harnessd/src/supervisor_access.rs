//! `access/*` JSON-RPC handlers on [`Supervisor`]: agents ask for a command,
//! and the user writes one or not (decision `0102`). Only the user's side
//! reaches these methods: an agent has no way to the daemon but its tools.
//!
//! They also list what the user allowed in a project, and change it (decision
//! `0112`).

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use collective::team::Call;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_shell_cargo::TurnMode;
use crate::agent_zone_c::ZoneCCommand;
use crate::agents::AgentSlot;
use crate::allowed::change::Change;
use crate::allowed::files::look;
use crate::allowed::request_tool::AskAccess;
use crate::allowed::requests::{Given, Who};
use crate::allowed::store::Allowed;
use crate::allowed::tool::{AllowedCommandTool, AllowedIn, TOOL_ALLOWED_COMMAND, ZoneCAllowed};
use crate::chats::ChatKey;
use crate::supervisor::{
    CHAT_ERROR, INTERNAL_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, RpcError, RpcResult, Supervisor,
    WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_agent::AgentIdParams;
use crate::supervisor_team_talk::AgentTalk;
use crate::team_asks::call_hash;
use crate::team_goals::{Goal, TeamRequest};
use crate::worktrees::WorktreeStore;

/// How every method here starts.
pub(crate) const ACCESS_METHODS: &str = "access/";
/// The request has its answer, or went with its agent.
const NOT_WAITING: &str = "this request does not wait any more";
/// The user must read the command again.
const CHANGED: &str = "a file of this command changed since you looked; look again";
/// The user removed it from the list.
const NOT_LISTED: &str = "you don't allow this command in the project any more";
/// The answer is for another command than the question.
const ANOTHER: &str = "this question is about another command";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckParams {
    #[serde(flatten)]
    agent: AgentIdParams,
    /// What the user wrote.
    command: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangedParams {
    #[serde(flatten)]
    agent: AgentIdParams,
    /// The id of the request.
    request: String,
}

/// The project, and one of its commands.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListParams {
    repo_path: PathBuf,
    /// What to add or remove.
    #[serde(default)]
    command: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerParams {
    #[serde(flatten)]
    agent: AgentIdParams,
    /// The id of the request.
    request: String,
    /// The command the user allows. Without it, the answer is no.
    #[serde(default)]
    allow: Option<Yes>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Yes {
    /// What the user wrote.
    command: String,
    /// What `access/check` said of it, so the yes is for what they read.
    seen: String,
    /// In this project from now on, and not only once.
    always: bool,
}

/// What the user allows with an answer, after it was looked at.
struct Grant {
    allowed: Allowed,
    /// In this project from now on, and not only once.
    always: bool,
}

impl Grant {
    /// What the agent hears of it.
    fn news(&self) -> String {
        let how = if self.always {
            "in this project"
        } else {
            "once, until the end of this turn"
        };
        let text = self.allowed.command().text();
        format!(
            "The user allowed a command {how}. Run it with {TOOL_ALLOWED_COMMAND}, exactly so:\n\
             {text}"
        )
    }
}

/// Where a request waits.
enum Waiting {
    Chat(Call),
    Team(TeamRequest),
    /// Of an agent that the project's chat opened.
    Opened(Call),
}

impl Waiting {
    /// The allowed command that it is about, when a file of one changed.
    fn changed_command(&self) -> Option<&str> {
        let (Self::Chat(call) | Self::Opened(call) | Self::Team(TeamRequest { call, .. })) = self;
        call.changed_command()
    }
}

impl Supervisor {
    pub(crate) fn dispatch_access(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "access/check" => self.handle_access_check(params),
            "access/changed" => self.handle_access_changed(params),
            "access/answer" => self.handle_access_answer(params),
            "access/list" => self.handle_access_list(params),
            "access/add" => self.handle_access_add(params),
            "access/remove" => self.handle_access_remove(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// Whether the command can be allowed, and how the files it names are not
    /// as in the user's own checkout. Allows nothing.
    fn handle_access_check(&self, params: Value) -> RpcResult {
        let req: CheckParams = parse_params(params)?;
        let (who, worktree) = self.asker(&req.agent)?;
        let allowed = read(&req.command, &worktree)?;
        let own = |path: &str| look(&who.root, path).ok().map(Cow::Owned);
        let changes = allowed.changes_from(own);
        Ok(shown(&allowed, &changes.map_err(err_code(INVALID_PARAMS))?))
    }

    /// The same for an allowed command that stopped: how its files are not as
    /// the user allowed them.
    fn handle_access_changed(&self, params: Value) -> RpcResult {
        let req: ChangedParams = parse_params(params)?;
        let (who, worktree) = self.asker(&req.agent)?;
        let waiting = self.waiting(&who, &req.request)?;
        let command = waiting.changed_command().ok_or_else(not_waiting)?;
        let list = self.allowed.list(&who.root);
        let list = list.map_err(err_code(INTERNAL_ERROR))?;
        let old = list.iter().find(|old| old.command().text() == command);
        let old = old.ok_or((INVALID_PARAMS, NOT_LISTED.to_owned()))?;
        let new = read(command, &worktree)?;
        let changes = new.changes_from(|path| old.named(path).map(Cow::Borrowed));
        Ok(shown(&new, &changes.map_err(err_code(INVALID_PARAMS))?))
    }

    /// What agents may run in the project, the oldest first.
    fn handle_access_list(&self, params: Value) -> RpcResult {
        let req: ListParams = parse_params(params)?;
        self.allowed_in(self.store(&req.repo_path)?.repo_root())
    }

    /// The user allows a command, with its files as they are in the project
    /// itself, where no agent writes.
    fn handle_access_add(&self, params: Value) -> RpcResult {
        let req: ListParams = parse_params(params)?;
        let store = self.store(&req.repo_path)?;
        let root = store.repo_root();
        let allowed = read(&req.command, root)?;
        self.allowed
            .keep(root, allowed)
            .map_err(err_code(INTERNAL_ERROR))?;
        self.allowed_in(root)
    }

    /// The user takes a command back. No agent is asked about it any more.
    fn handle_access_remove(&self, params: Value) -> RpcResult {
        let req: ListParams = parse_params(params)?;
        let store = self.store(&req.repo_path)?;
        let root = store.repo_root();
        self.allowed
            .remove(root, &req.command)
            .map_err(err_code(INTERNAL_ERROR))?;
        let about_it = |call: &Call| call.changed_command() == Some(&*req.command);
        for (who, request) in self.requests.waiting() {
            if who.root == *root && about_it(&request.call) {
                // It may have got its answer meanwhile.
                let _ = self.answered(&who, &request.id, Waiting::Chat(request.call), None);
            }
        }
        for (who, call) in self.project_chats.agents.requests() {
            if who.root == *root && about_it(&call) {
                let _ = self.answered(&who, &call_hash(&call), Waiting::Opened(call), None);
            }
        }
        for request in self.goals.access() {
            if request.root == *root && about_it(&request.call) {
                let who = Who::new(root, &request.agent);
                let _ = self.answered(&who, &request.id(), Waiting::Team(request), None);
            }
        }
        self.allowed_in(root)
    }

    fn allowed_in(&self, root: &Path) -> RpcResult {
        let list = self.allowed.list(root);
        let list = list.map_err(err_code(INTERNAL_ERROR))?;
        let one = |allowed: &Allowed| {
            let since = allowed.since().duration_since(SystemTime::UNIX_EPOCH);
            json!({
                "command": allowed.command().text(),
                "since": since.unwrap_or_default().as_secs(),
            })
        };
        Ok(json!({ "commands": list.iter().map(one).collect::<Vec<_>>() }))
    }

    /// The request `id` of `who`, while it waits.
    fn waiting(&self, who: &Who, id: &str) -> Result<Waiting, RpcError> {
        if let Some(call) = self.requests.waits(who, id) {
            return Ok(Waiting::Chat(call));
        }
        if let Ok(key) = ChatKey::new(&who.root, &who.agent) {
            self.learn_opened(&who.root, &key);
        }
        let mut opened = self.project_chats.agents.requests().into_iter();
        if let Some((_, call)) = opened.find(|(its, call)| its == who && call_hash(call) == id) {
            return Ok(Waiting::Opened(call));
        }
        let team = self.goals.access_of(&who.root, &who.agent, id);
        team.map(Waiting::Team).ok_or_else(not_waiting)
    }

    fn handle_access_answer(&self, params: Value) -> RpcResult {
        let req: AnswerParams = parse_params(params)?;
        let (who, worktree) = self.asker(&req.agent)?;
        let waiting = self.waiting(&who, &req.request)?;
        if let (Some(yes), Some(command)) = (&req.allow, waiting.changed_command())
            && yes.command != command
        {
            return Err((INVALID_PARAMS, ANOTHER.to_owned()));
        }
        let grant = req.allow.map(|yes| grant(&worktree, &yes));
        self.answered(&who, &req.request, waiting, grant.transpose()?)?;
        Ok(json!({}))
    }

    /// Allows what `grant` says, if anything.
    fn allow(&self, who: &Who, grant: Option<Grant>) -> Result<(), RpcError> {
        match grant {
            Some(grant) if grant.always => self.keep(who, grant.allowed),
            Some(grant) => {
                self.requests.allow_once(who, grant.allowed);
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Puts `allowed` in the list of the project of `who`.
    fn keep(&self, who: &Who, allowed: Allowed) -> Result<(), RpcError> {
        let kept = self.allowed.keep(&who.root, allowed);
        kept.map_err(err_code(INTERNAL_ERROR))
    }

    /// Takes the request away, allows what `grant` says and has the agent
    /// hear of it. All of it or nothing: an answer to a request that does not
    /// wait any more allows nothing, and the agent never hears of a command
    /// that it may not run yet.
    fn answered(
        &self,
        who: &Who,
        request: &str,
        waiting: Waiting,
        grant: Option<Grant>,
    ) -> Result<(), RpcError> {
        let news = grant.as_ref().map(Grant::news);
        match waiting {
            Waiting::Chat(_) => {
                let (kept, once) = match grant {
                    Some(grant) if grant.always => (Some(grant.allowed), None),
                    grant => (None, grant.map(|grant| grant.allowed)),
                };
                let keep = || kept.map_or(Ok(()), |allowed| self.keep(who, allowed));
                let given = Given { news, once };
                if !self.requests.answered(who, request, given, keep)? {
                    return Err(not_waiting());
                }
                self.agents.changes().tell();
                Ok(())
            }
            Waiting::Opened(call) => {
                let key = ChatKey::new(&who.root, &who.agent).map_err(err_code(CHAT_ERROR))?;
                self.answer_opened(&who.root, key, |agents, key| {
                    let starts =
                        agents.answer_request(key, &call, news, || self.allow(who, grant))?;
                    starts.ok_or_else(not_waiting)
                })
            }
            Waiting::Team(team) => {
                let answer = |goal: &mut Goal| {
                    let work = goal.team.work(&team.task);
                    if !work.is_some_and(|work| work.asks().any(|call| *call == team.call)) {
                        return Err(not_waiting());
                    }
                    self.allow(who, grant)?;
                    let answer = goal.team.answer_access(&team.task, &team.call, news);
                    answer.map_err(|_| not_waiting())
                };
                let answer = self.goals.change(&team.goal, answer);
                answer.ok_or_else(not_waiting)?
            }
        }
    }

    fn store(&self, project: &Path) -> Result<WorktreeStore, RpcError> {
        WorktreeStore::open(project, self.collective.data_dir()).map_err(err_code(WORKTREE_ERROR))
    }

    /// The agent that `params` names, and its worktree.
    fn asker(&self, params: &AgentIdParams) -> Result<(Who, PathBuf), RpcError> {
        let store = self.store(&params.repo_path)?;
        let worktree = store.get(&params.id).map_err(err_code(WORKTREE_ERROR))?;
        let who = Who::new(store.repo_root(), &params.id);
        Ok((who, worktree.path))
    }

    /// The `allowed_command` tool of `who`, whose commands run in `zone` with
    /// the user's `home` of Cargo.
    pub(crate) fn allowed_tool(
        &self,
        who: Who,
        zone: &Arc<ZoneCCommand>,
        home: Option<PathBuf>,
        mode: &Arc<TurnMode>,
    ) -> AllowedCommandTool {
        let talk = AgentTalk {
            supervisor: self.clone(),
            root: who.root.clone(),
            agent: who.agent.clone(),
        };
        let allowed_in = AllowedIn {
            store: self.allowed.clone(),
            requests: self.requests.clone(),
            who,
            worktree: zone.worktree.clone(),
            asks: Arc::new(talk),
        };
        let zone = Arc::clone(zone);
        let runner = Box::new(ZoneCAllowed { zone, home });
        AllowedCommandTool::new(allowed_in, runner, Arc::clone(mode))
    }

    /// Every request that waits, for `agent/list`.
    pub(crate) fn list_access(&self) -> Vec<Value> {
        let chats = self.requests.waiting().into_iter().map(|(who, request)| {
            json!({
                "id": who.agent,
                "repoRoot": who.root,
                "request": request.id,
                "why": request.call.summary,
                "command": request.call.changed_command(),
            })
        });
        let opened = self.project_chats.agents.requests();
        let opened = opened.into_iter().map(|(who, call)| {
            json!({
                "id": who.agent,
                "repoRoot": who.root,
                "request": call_hash(&call),
                "why": call.summary,
                "command": call.changed_command(),
            })
        });
        let teams = self.goals.access().into_iter().map(|request| {
            json!({
                "id": request.agent,
                "repoRoot": request.root,
                "request": request.id(),
                "why": request.call.summary,
                "command": request.call.changed_command(),
                "goal": request.goal,
                "task": request.task,
            })
        });
        chats.chain(opened).chain(teams).collect()
    }

    /// A turn of `slot` starts: what the agent hears of its requests.
    pub(crate) fn access_news(&self, slot: &AgentSlot) -> Option<String> {
        let who = Who::new(&slot.info.repo_root, &slot.info.id);
        self.requests.turn_starts(&who)
    }
}

/// `text` as a command, with its files as they are in `worktree`.
fn read(text: &str, worktree: &Path) -> Result<Allowed, RpcError> {
    Allowed::new(text, worktree, SystemTime::now()).map_err(err_code(INVALID_PARAMS))
}

/// What `yes` allows, when its files are still those that the user read.
fn grant(worktree: &Path, yes: &Yes) -> Result<Grant, RpcError> {
    let allowed = read(&yes.command, worktree)?;
    if allowed.seen() != yes.seen {
        return Err((INVALID_PARAMS, CHANGED.to_owned()));
    }
    let always = yes.always;
    Ok(Grant { allowed, always })
}

/// What the user reads before they allow `allowed`.
fn shown(allowed: &Allowed, changes: &[Change]) -> Value {
    json!({
        "command": allowed.command().text(),
        "seen": allowed.seen(),
        "changes": changes,
    })
}

fn not_waiting() -> RpcError {
    (INVALID_PARAMS, NOT_WAITING.to_owned())
}

impl AskAccess for AgentTalk {
    fn ask(&self, call: Call) {
        let limits = self.supervisor.config.access_limits();
        let goals = &self.supervisor.goals;
        if let Some(goal) = goals.of_agent(&self.root, &self.agent) {
            // An agent that lost its task meanwhile has nobody to ask for.
            let ask = |goal: &mut Goal| {
                let _ = goal.team.request_access(&self.agent, call, limits);
            };
            goals.change(&goal, ask);
            return;
        }
        let who = Who::new(&self.root, &self.agent);
        if self.supervisor.request_opened(&who, &call) {
            return;
        }
        if self.supervisor.requests.ask(&who, call, limits) {
            self.supervisor.agents.changes().tell();
        }
    }
}

#[cfg(test)]
#[path = "supervisor_access_tests.rs"]
mod tests;
