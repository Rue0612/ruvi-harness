//! What the home asks the daemon: the agents, the one started last, how many
//! run and how many worktrees and saved chats the project has.

use std::path::{Path, PathBuf};

use ruvi_harnessd::client::ClientError;
use ruvi_harnessd::notices::Saved;
use ruvi_harnessd::spend_format::format_usd;
use ruvi_harnessd::supervisor::METHOD_NOT_FOUND;
use serde_json::{Value, json};

use crate::daemon::{Daemon, DaemonClient};
use crate::home::{About, project_ai};
use crate::limits_rows::{Limits, Used};
use crate::models_rows::{Choice, Choices};
use crate::notices_view::count_on;
use crate::other_ruvis::OtherRuvis;

/// The kind of agent that never starts (harness decision `0017`).
const ACP: &str = "acp";
/// Why the home has no agents while the daemon is off.
const DAEMON_OFF: &str = "The harness's service is not running.";

/// Where the home's agents work and where the daemon listens.
#[derive(Clone, Debug)]
pub struct Place {
    /// The project, when one is open.
    pub root: Option<PathBuf>,
    /// The plugin's data directory.
    pub data_dir: PathBuf,
    /// `daemon.sock`.
    pub socket: Daemon,
    /// What the other open Ruvis say.
    pub others: OtherRuvis,
}

/// What the daemon says about the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// Agents that can start, by id.
    pub(crate) agents: Vec<String>,
    /// The one started last.
    pub(crate) last: Option<String>,
    pub(crate) worktrees: Option<usize>,
    /// Commands that the user allows its agents.
    pub(crate) commands: Option<usize>,
    /// Notes that the project keeps for its agents.
    pub(crate) notes: Option<usize>,
    /// Saved chats.
    pub(crate) chats: Option<usize>,
    /// Running agents, in every project.
    pub(crate) running: Option<usize>,
    /// The AI chosen for all, and the one chosen for chats.
    /// What all agents spent, of their limit.
    pub(crate) spent: Option<String>,
    /// How much of it the user is told of; `None` without teams.
    pub(crate) notices: Option<String>,
    pub(crate) default_ai: Option<Choice>,
    pub(crate) chats_ai: Option<Choice>,
    /// Which AI answers in the project's chat, when the home is about it.
    pub(crate) project_ai: Option<Choice>,
}

/// `err` in few words: the home has three rows for it.
pub(crate) fn told(err: &ClientError) -> String {
    match err {
        ClientError::NotRunning(_) => DAEMON_OFF.to_owned(),
        err => err.to_string(),
    }
}

/// Asks the daemon what the home shows. Blocks.
pub(crate) fn facts(place: &Place, about: About) -> Result<Facts, String> {
    let client = DaemonClient::new(&place.socket);
    let params = json!({
        "repoPath": place.root,
        "includeProjectAi": about == About::Project,
    });
    match client.call("home/facts", &params) {
        Ok(summary) => Ok(from_summary(place, about, &summary)),
        Err(ClientError::DaemonError { code, .. }) if code == METHOD_NOT_FOUND => {
            legacy_facts(&client, place, about)
        }
        Err(err) => Err(told(&err)),
    }
}

fn from_summary(place: &Place, about: About, summary: &Value) -> Facts {
    let agents = summary["backends"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["kind"] != ACP)
        .filter_map(|a| Some(a["id"].as_str()?.to_owned()))
        .collect();
    let choices: Choices = serde_json::from_value(summary["models"].clone()).unwrap_or_default();
    let spent = serde_json::from_value::<Used>(summary["limits"]["all"]["cost"].clone())
        .ok()
        .map(format_spent);
    let notices: Option<Saved> = serde_json::from_value(summary["notices"].clone()).ok();
    let project_ai = (about == About::Project)
        .then(|| serde_json::from_value::<Choice>(summary["projectAi"].clone()).ok())
        .flatten();
    let count_of = |key: &str| summary[key].as_u64().and_then(|n| usize::try_from(n).ok());
    Facts {
        notices: notices.map(count_on),
        spent,
        chats_ai: choices.chats.or_else(|| choices.default.clone()),
        default_ai: choices.default,
        project_ai,
        agents,
        last: summary["last"].as_str().map(str::to_owned),
        worktrees: count_of("worktrees"),
        commands: count_of("commands"),
        notes: count_of("notes"),
        chats: count_of("chats"),
        running: running_count(place, summary["agents"].as_array().map(Vec::as_slice)),
    }
}

/// Legacy multi-RPC fallback used only when talking to an older daemon that
/// returns `METHOD_NOT_FOUND` for `home/facts`.
fn legacy_facts(client: &DaemonClient, place: &Place, about: About) -> Result<Facts, String> {
    let backends = client
        .call("backend/list", &Value::Null)
        .map_err(|err| told(&err))?;
    let agents = backends["backends"].as_array().into_iter().flatten();
    let count = |method: &str, of: &str| {
        let list = client.call(method, &json!({ "repoPath": place.root.as_ref()? }));
        Some(list.ok()?[of].as_array()?.len())
    };
    let running = client.call("agent/list", &Value::Null).ok();
    let running = running_count(
        place,
        running
            .as_ref()
            .and_then(|list| list["agents"].as_array().map(Vec::as_slice)),
    );
    // A daemon from before the choice has no such method.
    let choices = client.call("model/list", &Value::Null).ok();
    let choices: Choices = choices
        .and_then(|list| serde_json::from_value(list).ok())
        .unwrap_or_default();
    let limits = client.call("limit/list", &json!({})).ok();
    let limits: Option<Limits> = limits.and_then(|list| serde_json::from_value(list).ok());
    let spent = limits.map(|limits| format_spent(limits.all.cost));
    // Without teams, or in an older daemon, there is nothing to choose.
    let notices = client.call("notice/list", &Value::Null).ok();
    let notices: Option<Saved> = notices.and_then(|list| serde_json::from_value(list).ok());
    Ok(Facts {
        notices: notices.map(count_on),
        spent,
        chats_ai: choices.chats.or_else(|| choices.default.clone()),
        default_ai: choices.default,
        project_ai: (about == About::Project)
            .then(|| project_ai(place))
            .flatten(),
        agents: agents
            .filter(|a| a["kind"] != ACP)
            .filter_map(|a| Some(a["id"].as_str()?.to_owned()))
            .collect(),
        last: backends["last"].as_str().map(str::to_owned),
        worktrees: count("worktree/list", "worktrees"),
        commands: count("access/list", "commands"),
        notes: count("memory/notes", "notes"),
        chats: count("chat/list", "chats"),
        running,
    })
}

fn running_count(place: &Place, agents: Option<&[Value]>) -> Option<usize> {
    let own = place.root.as_ref();
    let own = own.map(|root| root.canonicalize().unwrap_or_else(|_| root.clone()));
    let others = place.others.projects(own.as_deref());
    let there: usize = others.values().map(|there| there.agents.len()).sum();
    // Only a project's own Ruvi speaks for it.
    let theirs = |agent: &Value| {
        let project = agent["repoRoot"].as_str();
        project.is_some_and(|project| others.contains_key(Path::new(project)))
    };
    let here = agents?.iter().filter(|agent| !theirs(agent)).count();
    Some(here + there)
}

fn format_spent(cost: Used) -> String {
    let cap = cost.cap.map(format_usd).unwrap_or_default();
    format!("{} of {cap}", format_usd(cost.used))
}

#[cfg(test)]
#[path = "home_facts_bench_tests.rs"]
mod bench_tests;
