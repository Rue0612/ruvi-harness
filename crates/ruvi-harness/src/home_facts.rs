//! What the home asks the daemon: the agents, the one started last, how many
//! run and how many worktrees and saved chats the project has.

use std::path::{Path, PathBuf};

use ruvi_harnessd::client::{ClientError, DaemonClient};
use serde_json::{Value, json};

use crate::models_rows::{Choice, Choices};

/// The kind of agent that never starts (harness decision `0017`).
const ACP: &str = "acp";
/// Why the home has no agents while the daemon is off.
const DAEMON_OFF: &str = "ruvi-harnessd is not running. Start it in a terminal.";

/// Where the home's agents work and where the daemon listens.
#[derive(Clone, Debug)]
pub struct Place {
    /// The project, when one is open.
    pub root: Option<PathBuf>,
    /// The plugin's data directory.
    pub data_dir: PathBuf,
    /// `daemon.sock`.
    pub socket: PathBuf,
}

/// What the daemon says about the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// Agents that can start, by id.
    pub(crate) agents: Vec<String>,
    /// The one started last.
    pub(crate) last: Option<String>,
    pub(crate) worktrees: Option<usize>,
    /// Saved chats.
    pub(crate) chats: Option<usize>,
    /// Running agents, in every project.
    pub(crate) running: Option<usize>,
    /// The AI chosen for all, and the one chosen for chats.
    pub(crate) default_ai: Option<Choice>,
    pub(crate) chats_ai: Option<Choice>,
}

/// `err` in few words: the home has three rows for it.
pub(crate) fn told(err: &ClientError) -> String {
    match err {
        ClientError::NotRunning(_) => DAEMON_OFF.to_owned(),
        err => err.to_string(),
    }
}

/// The target project's name when it differs from the current window's project.
pub(crate) fn other_project_name(target: Option<&Path>, window: Option<&Path>) -> Option<String> {
    let target = target?;
    if window.is_some_and(|w| same_path(target, w)) {
        return None;
    }
    let name = target.file_name().map_or_else(
        || target.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    (!name.is_empty()).then_some(name)
}

fn same_path(left: &Path, right: &Path) -> bool {
    left == right || matches!((left.canonicalize(), right.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Asks the daemon what the home shows. Blocks.
pub(crate) fn facts(place: &Place) -> Result<Facts, String> {
    let client = DaemonClient::new(&place.socket);
    let backends = client
        .call("backend/list", &Value::Null)
        .map_err(|err| told(&err))?;
    let agents = backends["backends"].as_array().into_iter().flatten();
    let count = |method: &str, of: &str| {
        let list = client.call(method, &json!({ "repoPath": place.root.as_ref()? }));
        Some(list.ok()?[of].as_array()?.len())
    };
    let running = client.call("agent/list", &Value::Null);
    // A daemon from before the choice has no such method.
    let choices = client.call("model/list", &Value::Null).ok();
    let choices: Choices = choices
        .and_then(|list| serde_json::from_value(list).ok())
        .unwrap_or_default();
    Ok(Facts {
        chats_ai: choices.chats.or_else(|| choices.default.clone()),
        default_ai: choices.default,
        agents: agents
            .filter(|a| a["kind"] != ACP)
            .filter_map(|a| Some(a["id"].as_str()?.to_owned()))
            .collect(),
        last: backends["last"].as_str().map(str::to_owned),
        worktrees: count("worktree/list", "worktrees"),
        chats: count("chat/list", "chats"),
        running: running
            .ok()
            .and_then(|r| Some(r["agents"].as_array()?.len())),
    })
}
