//! `access/*` JSON-RPC handlers on [`Supervisor`]: agents ask for a command,
//! and the user writes one or not (decision `0102`). Only the user's side
//! reaches these methods: an agent has no way to the daemon but its tools.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_shell_cargo::TurnMode;
use crate::agent_zone_c::ZoneCCommand;
use crate::agents::AgentSlot;
use crate::allowed::files::look;
use crate::allowed::request_tool::AskAccess;
use crate::allowed::requests::Who;
use crate::allowed::store::Allowed;
use crate::allowed::tool::{AllowedCommandTool, AllowedIn, TOOL_ALLOWED_COMMAND, ZoneCAllowed};
use crate::supervisor::{
    INTERNAL_ERROR, INVALID_PARAMS, METHOD_NOT_FOUND, RpcError, RpcResult, Supervisor,
    WORKTREE_ERROR, err_code, parse_params,
};
use crate::supervisor_agent::AgentIdParams;
use crate::supervisor_team_talk::AgentTalk;
use crate::team_goals::TeamRequest;
use crate::worktrees::WorktreeStore;

/// How every method here starts.
pub(crate) const ACCESS_METHODS: &str = "access/";
/// The request has its answer, or went with its agent.
const NOT_WAITING: &str = "this request does not wait any more";
/// The user must read the command again.
const CHANGED: &str = "a file of this command changed since you looked; look again";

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

/// Where a request waits.
enum Waiting {
    Chat,
    Team(TeamRequest),
}

impl Supervisor {
    pub(crate) fn dispatch_access(&self, method: &str, params: Value) -> RpcResult {
        match method {
            "access/check" => self.handle_access_check(params),
            "access/answer" => self.handle_access_answer(params),
            _ => Err((METHOD_NOT_FOUND, format!("unknown method `{method}`"))),
        }
    }

    /// Whether the command can be allowed, and which files it names that are
    /// not as in the user's own checkout. Allows nothing.
    fn handle_access_check(&self, params: Value) -> RpcResult {
        let req: CheckParams = parse_params(params)?;
        let (who, worktree) = self.asker(&req.agent)?;
        let allowed = read(&req.command, &worktree)?;
        let differs = |path: &&str| {
            let theirs = look(&worktree, path);
            // One that can't be read counts too.
            !look(&who.root, path).is_ok_and(|own| theirs.is_ok_and(|theirs| own == theirs))
        };
        let files: Vec<&str> = allowed.paths().filter(differs).collect();
        Ok(json!({
            "command": allowed.command().text(),
            "seen": allowed.seen(),
            "differs": files,
        }))
    }

    fn handle_access_answer(&self, params: Value) -> RpcResult {
        let req: AnswerParams = parse_params(params)?;
        let (who, worktree) = self.asker(&req.agent)?;
        let waiting = if self.requests.waits(&who, &req.request) {
            Waiting::Chat
        } else {
            let team = self.goals.access_of(&who.root, &who.agent, &req.request);
            Waiting::Team(team.ok_or_else(not_waiting)?)
        };
        // Allowed before the agent can hear of it.
        let news = req.allow.map(|yes| self.allow(&who, &worktree, &yes));
        self.answered(&who, &req.request, waiting, news.transpose()?)?;
        Ok(json!({}))
    }

    /// Allows the command, and returns what the agent hears.
    fn allow(&self, who: &Who, worktree: &Path, yes: &Yes) -> Result<String, RpcError> {
        let allowed = read(&yes.command, worktree)?;
        if allowed.seen() != yes.seen {
            return Err((INVALID_PARAMS, CHANGED.to_owned()));
        }
        let text = allowed.command().text().to_owned();
        if yes.always {
            self.allowed
                .keep(&who.root, allowed)
                .map_err(err_code(INTERNAL_ERROR))?;
            return Ok(format!(
                "The user allowed a command in this project. Run it with {TOOL_ALLOWED_COMMAND}, \
                 exactly so:\n{text}"
            ));
        }
        self.requests.allow_once(who, allowed);
        Ok(format!(
            "The user allowed a command once, until the end of this turn. Run it with \
             {TOOL_ALLOWED_COMMAND}, exactly so:\n{text}"
        ))
    }

    /// Takes the request away and has the agent hear `news`, if any.
    fn answered(
        &self,
        who: &Who,
        request: &str,
        waiting: Waiting,
        news: Option<String>,
    ) -> Result<(), RpcError> {
        match waiting {
            Waiting::Chat => {
                if !self.requests.answered(who, request) {
                    return Err(not_waiting());
                }
                if let Some(news) = news {
                    self.requests.tell(who, news);
                }
                self.agents.changes().tell();
                Ok(())
            }
            Waiting::Team(team) => {
                let answer = self.goals.change(&team.goal, |goal| {
                    goal.team.answer_access(&team.task, &team.call, news)
                });
                answer.ok_or_else(not_waiting)?.map_err(|_| not_waiting())
            }
        }
    }

    /// The agent that `params` names, and its worktree.
    fn asker(&self, params: &AgentIdParams) -> Result<(Who, PathBuf), RpcError> {
        let store = WorktreeStore::open(&params.repo_path, self.collective.data_dir())
            .map_err(err_code(WORKTREE_ERROR))?;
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
        let allowed_in = AllowedIn {
            store: self.allowed.clone(),
            requests: self.requests.clone(),
            who,
            worktree: zone.worktree.clone(),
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
                "why": request.why,
            })
        });
        let teams = self.goals.access().into_iter().map(|request| {
            json!({
                "id": request.agent,
                "repoRoot": request.root,
                "request": request.id(),
                "why": request.call.summary,
                "goal": request.goal,
                "task": request.task,
            })
        });
        chats.chain(teams).collect()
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

fn not_waiting() -> RpcError {
    (INVALID_PARAMS, NOT_WAITING.to_owned())
}

impl AskAccess for AgentTalk {
    fn ask(&self, why: &str) {
        let limits = self.supervisor.config.access_limits();
        let goals = &self.supervisor.goals;
        if let Some(goal) = goals.of_agent(&self.root, &self.agent) {
            // An agent that lost its task meanwhile has nobody to ask for.
            let ask = |goal: &mut crate::team_goals::Goal| {
                let _ = goal.team.request_access(&self.agent, why, limits);
            };
            goals.change(&goal, ask);
            return;
        }
        let who = Who::new(&self.root, &self.agent);
        if self.supervisor.requests.ask(&who, why, limits) {
            self.supervisor.agents.changes().tell();
        }
    }
}

#[cfg(test)]
#[path = "supervisor_access_tests.rs"]
mod tests;
