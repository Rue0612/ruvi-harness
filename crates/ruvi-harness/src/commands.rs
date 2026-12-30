//! `:harness`: one git worktree and branch per AI agent.
//!
//! `:harness new {name}` creates a worktree on a new `ruvi/agent/{name}-{n}`
//! branch, outside the project; `:harness list`, `:harness open {id}`,
//! `:harness checkpoint {id} [message]`, `:harness remove {id}` and
//! `:harness discard {id}` work with them. `:harness start {agent}` starts a
//! configured agent in its own worktree, inside the Zone A
//! sandbox; `:harness prompt {id} {text}`, `:harness cancel {id}`,
//! `:harness stop {id}` and `:harness running` drive it, `:harness chat`
//! lists the chats, `:harness map` shows the agents, and
//! `:harness plan` the project's plan. In plugin mode, commands
//! forward over `daemon.sock` to [`ruvi_harnessd`]; [`run`] remains available
//! for direct in-process callers and tests, without agents.

use crate::daemon::Daemon;
use std::path::{Path, PathBuf};

use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::worktrees::{AgentWorktree, BRANCH_PREFIX, WorktreeError, WorktreeStore};

use ruvi_plugin_sdk::protocol::{Level, METHOD_NOT_FOUND};

use crate::prompt_context::PromptContext;
pub use crate::subcommand::{Subcommand, parse};

/// Name of the command this plugin adds.
pub const COMMAND_NAME: &str = "Harness";
/// The command that opens the start screen for a separate agent, which a key
/// can run.
pub const NEW_COMMAND_NAME: &str = "HarnessNew";
/// The command that lists the worktrees in a window, which a key can run.
pub const WORKTREES_COMMAND_NAME: &str = "HarnessWorktrees";
/// The command that opens the map of agents, which a key can run.
pub const MAP_COMMAND_NAME: &str = "HarnessMap";
/// The command that opens the code map, which a key can run.
pub const CODE_MAP_COMMAND_NAME: &str = "HarnessCodeMap";
/// The command that lists the chats, which a key can run.
pub const CHAT_COMMAND_NAME: &str = "HarnessChat";
/// Title prefix of the tab that `open` shows an agent's worktree in.
const TAB_TITLE_PREFIX: &str = "Agent";
/// Asks you whether an agent may run a tool: gets the daemon's
/// `agent/confirm` params, returns `true` to allow it once (harness ADR
/// `0004`).
pub type ConfirmAsk<'a> = dyn FnMut(&serde_json::Value) -> bool + 'a;

/// The daemon's ask when an agent wants to run a tool.
#[cfg(unix)]
const AGENT_CONFIRM: &str = ruvi_harnessd::peer::AGENT_CONFIRM;

/// What in-process runs answer for agent commands.
const AGENTS_NEED_DAEMON: &str = "agents run only through ruvi-harnessd";
/// What runs without Ruvi answer for the home and `chat`: only the plugin
/// opens their tabs.
const TABS_NEED_RUVI: &str = "the home, the map and chats open only inside Ruvi";

/// What a command answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// The message to show.
    pub message: String,
    /// How to show it.
    pub level: Level,
    /// A worktree to open in a tab, with the tab's title.
    pub open_tab: Option<(PathBuf, String)>,
}

impl Outcome {
    fn info(message: String) -> Self {
        Self {
            message,
            level: Level::Info,
            open_tab: None,
        }
    }

    fn warn(message: String) -> Self {
        Self {
            message,
            level: Level::Warn,
            open_tab: None,
        }
    }
}

/// One-line summary of the agent worktrees.
fn list_text(list: &[AgentWorktree]) -> String {
    if list.is_empty() {
        return "no agent worktrees".to_owned();
    }
    let items: Vec<String> = list
        .iter()
        .map(|w| {
            if w.missing {
                format!("{} (worktree gone, branch kept)", w.id)
            } else {
                w.id.clone()
            }
        })
        .collect();
    items.join(", ")
}

/// Runs `sub` over `daemon.sock` against `ruvi-harnessd`, using the daemon's
/// trusted `~/.config/ruvi/config.toml` settings. A prompt carries
/// `context`, what Ruvi knows.
#[cfg(unix)]
#[must_use]
pub fn run_via_daemon(
    sub: &Subcommand,
    project_root: &Path,
    socket_path: &Daemon,
    confirm: Option<&mut ConfirmAsk<'_>>,
    context: PromptContext,
) -> Outcome {
    let client = crate::daemon::DaemonClient::new(socket_path);
    run_via_client(&client, sub, project_root, confirm, context).unwrap_or_else(Outcome::warn)
}

#[cfg(not(unix))]
#[must_use]
pub fn run_via_daemon(
    _sub: &Subcommand,
    _project_root: &Path,
    _socket_path: &Path,
    _confirm: Option<&mut ConfirmAsk<'_>>,
    _context: PromptContext,
) -> Outcome {
    Outcome::warn("ruvi-harnessd local Unix socket requires Unix (use WSL on Windows)".to_owned())
}

#[cfg(unix)]
fn decode_field<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|err| err.to_string())
}

#[cfg(unix)]
fn run_via_client(
    client: &crate::daemon::DaemonClient,
    sub: &Subcommand,
    project_root: &Path,
    confirm: Option<&mut ConfirmAsk<'_>>,
    context: PromptContext,
) -> Result<Outcome, String> {
    use Subcommand as S;
    use serde_json::{Value, json};

    let call =
        |method: &str, params: &Value| client.call(method, params).map_err(|err| err.to_string());

    Ok(match sub {
        S::New(agent) => {
            let res = call(
                "worktree/new",
                &json!({ "repoPath": project_root, "agent": agent }),
            )?;
            let w: AgentWorktree = decode_field(res["worktree"].clone())?;
            Outcome::info(format!("{}: new worktree on branch {}", w.id, w.branch))
        }
        S::List => {
            let res = call("worktree/list", &json!({ "repoPath": project_root }))?;
            let list: Vec<AgentWorktree> = decode_field(res["worktrees"].clone())?;
            Outcome::info(list_text(&list))
        }
        S::Open(id) => {
            let res = call(
                "worktree/get",
                &json!({ "repoPath": project_root, "id": id }),
            )?;
            let w: AgentWorktree = decode_field(res["worktree"].clone())?;
            if w.missing {
                return Err(WorktreeError::Gone(w.id).to_string());
            }
            Outcome {
                open_tab: Some((w.path.clone(), format!("{TAB_TITLE_PREFIX} {}", w.id))),
                ..Outcome::info(format!("{}: opened in a new tab", w.id))
            }
        }
        S::Checkpoint(id, message) => {
            let params = match message {
                Some(msg) => json!({ "repoPath": project_root, "id": id, "message": msg }),
                None => json!({ "repoPath": project_root, "id": id }),
            };
            let res = call("worktree/checkpoint", &params)?;
            match res.get("commit").and_then(Value::as_str) {
                Some(commit) => {
                    Outcome::info(format!("{id}: committed {commit} on {BRANCH_PREFIX}{id}"))
                }
                None => Outcome::info(format!("{id}: nothing to commit")),
            }
        }
        S::Remove(id) | S::Discard(id) => {
            let discard = matches!(sub, S::Discard(_));
            let res = call(
                "worktree/remove",
                &json!({ "repoPath": project_root, "id": id, "discard": discard }),
            )?;
            let w: AgentWorktree = decode_field(res["worktree"].clone())?;
            match res.get("branchKept").and_then(Value::as_str) {
                None => Outcome::info(format!("{id}: removed")),
                Some(why) => Outcome::warn(branch_stays(id, &w.branch, why)),
            }
        }
        S::Start(backend) => {
            let res = call(
                "agent/start",
                &json!({ "repoPath": project_root, "backend": backend }),
            )?;
            let id = res["agent"]["id"].as_str().unwrap_or_default();
            let branch = res["agent"]["branch"].as_str().unwrap_or_default();
            Outcome::info(format!("{id}: {backend} started on branch {branch}"))
        }
        S::Prompt(id, text) => {
            let prompt = Prompt { id, text, context };
            prompt_outcome(id, &send_prompt(client, project_root, prompt, confirm)?)
        }
        S::Home
        | S::Map
        | S::CodeMap
        | S::Plan
        | S::Teams
        | S::SignIn(_)
        | S::Chat
        | S::Restart => Outcome::warn(TABS_NEED_RUVI.to_owned()),
        S::Cancel(id) | S::Stop(id) => end(client, sub, project_root, id)?,
        S::Running => {
            let res = call("agent/list", &Value::Null)?;
            Outcome::info(crate::usage::running_text(&res))
        }
        S::Usage => {
            let res = call("daemon/status", &Value::Null)?;
            Outcome::info(crate::usage::format_status(&res)?)
        }
    })
}

/// `cancel` ends the agent's turn, `stop` the agent.
#[cfg(unix)]
fn end(
    client: &crate::daemon::DaemonClient,
    sub: &Subcommand,
    project_root: &Path,
    id: &str,
) -> Result<Outcome, String> {
    let (method, done) = if matches!(sub, Subcommand::Stop(_)) {
        ("agent/stop", "stopped; its worktree stays")
    } else {
        ("agent/cancel", "asked to stop its turn")
    };
    let params = serde_json::json!({ "repoPath": project_root, "id": id });
    client
        .call(method, &params)
        .map_err(|err| err.to_string())?;
    Ok(Outcome::info(format!("{id}: {done}")))
}

/// One `agent/prompt`: the agent, the text, and what Ruvi knows.
#[cfg(unix)]
struct Prompt<'a> {
    id: &'a str,
    text: &'a str,
    context: PromptContext,
}

/// Sends `agent/prompt`, answering the daemon's `agent/confirm` asks with
/// `confirm` when there is one; without it the daemon denies every tool.
#[cfg(unix)]
fn send_prompt(
    client: &crate::daemon::DaemonClient,
    project_root: &Path,
    prompt: Prompt<'_>,
    confirm: Option<&mut ConfirmAsk<'_>>,
) -> Result<serde_json::Value, String> {
    use serde_json::json;

    let mut params = json!({
        "repoPath": project_root,
        "id": prompt.id,
        "prompt": prompt.text,
        "confirm": confirm.is_some(),
    });
    prompt.context.attach(&mut params);
    match confirm {
        Some(ask_user) => client.call_answering("agent/prompt", &params, &mut |method, ask| {
            if method == AGENT_CONFIRM {
                Ok(json!({ "allow": ask_user(ask) }))
            } else {
                Err((METHOD_NOT_FOUND, format!("unknown ask `{method}`")))
            }
        }),
        None => client.call("agent/prompt", &params),
    }
    .map_err(|err| err.to_string())
}

fn branch_stays(id: &str, branch: &str, why: &str) -> String {
    format!("{id}: removed, but its branch `{branch}` stays: {why}")
}

/// Runs `sub` directly against the repository of `project_root`, with
/// worktrees under `data_dir`. Blocks on git.
#[must_use]
pub fn run(
    sub: &Subcommand,
    project_root: &Path,
    data_dir: &Path,
    config: &HarnessConfig,
) -> Outcome {
    WorktreeStore::open(project_root, data_dir)
        .and_then(|store| run_in(&store, sub, config))
        .unwrap_or_else(|e: WorktreeError| Outcome::warn(e.to_string()))
}

fn run_in(
    store: &WorktreeStore,
    sub: &Subcommand,
    config: &HarnessConfig,
) -> Result<Outcome, WorktreeError> {
    Ok(match sub {
        Subcommand::New(name) => {
            let w = store.create(name)?;
            Outcome::info(format!("{}: new worktree on branch {}", w.id, w.branch))
        }
        Subcommand::List => Outcome::info(list_text(&store.list()?)),
        Subcommand::Open(id) => {
            let w = store.get(id)?;
            if w.missing {
                return Err(WorktreeError::Gone(w.id));
            }
            Outcome {
                open_tab: Some((w.path.clone(), format!("{TAB_TITLE_PREFIX} {}", w.id))),
                ..Outcome::info(format!("{}: opened in a new tab", w.id))
            }
        }
        Subcommand::Checkpoint(id, message) => {
            let message = message.as_deref().unwrap_or(&config.checkpoint_message);
            match store.checkpoint(id, message, &config.identity())? {
                Some(commit) => {
                    Outcome::info(format!("{id}: committed {commit} on {BRANCH_PREFIX}{id}"))
                }
                None => Outcome::info(format!("{id}: nothing to commit")),
            }
        }
        Subcommand::Remove(id) | Subcommand::Discard(id) => {
            let removed = store.remove(id, matches!(sub, Subcommand::Discard(_)))?;
            match removed.branch_kept {
                None => Outcome::info(format!("{id}: removed")),
                Some(why) => {
                    let branch = &removed.worktree.branch;
                    Outcome::warn(branch_stays(id, branch, &why.to_string()))
                }
            }
        }
        Subcommand::Home
        | Subcommand::Plan
        | Subcommand::Map
        | Subcommand::CodeMap
        | Subcommand::Teams
        | Subcommand::SignIn(_)
        | Subcommand::Chat
        | Subcommand::Restart => Outcome::warn(TABS_NEED_RUVI.to_owned()),
        Subcommand::Start(_)
        | Subcommand::Prompt(..)
        | Subcommand::Cancel(_)
        | Subcommand::Stop(_)
        | Subcommand::Running
        | Subcommand::Usage => Outcome::warn(AGENTS_NEED_DAEMON.to_owned()),
    })
}

#[cfg(unix)]
#[path = "commands_outcome.rs"]
mod outcome;
#[cfg(unix)]
use outcome::prompt_outcome;

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
