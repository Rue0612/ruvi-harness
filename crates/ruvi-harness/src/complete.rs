//! Argument completion for `:harness` (Ruvi's `command/complete`).
//!
//! The subcommand names are static in the manifest. This module answers for
//! the second word: agent and worktree ids, and backend names, which only the
//! daemon knows. Ruvi gives up after one second, so each answer costs one
//! daemon call and nothing is kept between calls.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

/// One value Ruvi may offer for an argument.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Item {
    pub name: String,
    pub desc: String,
}

/// Where the values of an argument come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Ids of the agent worktrees of the project.
    Worktrees,
    /// Ids of the agents running now.
    Running,
    /// Ids of the configured agents.
    Backends,
}

/// The index of the argument being typed, after the subcommand: the one the
/// values are for. Other positions (a prompt's text, a commit message) are
/// free text.
const ID_ARGUMENT: usize = 1;

/// The values a `:harness` argument can take, given what is typed after the
/// name, up to the cursor. `new` takes a free name, so it has none.
#[must_use]
pub fn source(args: &str) -> Option<Source> {
    let words: Vec<&str> = args.split_whitespace().collect();
    let typing = if args.ends_with(char::is_whitespace) {
        words.len()
    } else {
        words.len().saturating_sub(1)
    };
    if typing != ID_ARGUMENT {
        return None;
    }
    match words.first()?.to_ascii_lowercase().as_str() {
        "open" | "checkpoint" | "remove" | "discard" => Some(Source::Worktrees),
        "prompt" | "cancel" | "stop" => Some(Source::Running),
        "start" | "sign-in" => Some(Source::Backends),
        _ => None,
    }
}

fn names(value: &Value, key: &str) -> Vec<Value> {
    value[key].as_array().cloned().unwrap_or_default()
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

/// Items for `worktree/list`.
#[must_use]
pub fn worktree_items(res: &Value) -> Vec<Item> {
    names(res, "worktrees")
        .iter()
        .map(|w| Item {
            name: text(w, "id"),
            desc: if w["missing"].as_bool() == Some(true) {
                "worktree gone, branch kept".to_owned()
            } else {
                text(w, "branch")
            },
        })
        .collect()
}

/// Items for `agent/list`, keeping the agents of `root` (canonical).
#[must_use]
pub fn running_items(res: &Value, root: &Path) -> Vec<Item> {
    names(res, "agents")
        .iter()
        .filter(|a| a["repoRoot"].as_str().is_none_or(|r| Path::new(r) == root))
        .map(|a| Item {
            name: text(a, "id"),
            desc: format!("running on {}", text(a, "backend")),
        })
        .collect()
}

/// Items for `backend/list`.
#[must_use]
pub fn backend_items(res: &Value) -> Vec<Item> {
    names(res, "backends")
        .iter()
        .map(|b| Item {
            name: text(b, "id"),
            desc: format!("{} agent", text(b, "kind")),
        })
        .collect()
}

/// Asks the daemon for the values of `source`.
#[cfg(unix)]
pub fn fetch(
    client: &ruvi_harnessd::client::DaemonClient,
    source: Source,
    project_root: &Path,
) -> Result<Vec<Item>, String> {
    use serde_json::json;

    let call =
        |method: &str, params: &Value| client.call(method, params).map_err(|err| err.to_string());
    Ok(match source {
        Source::Worktrees => worktree_items(&call(
            "worktree/list",
            &json!({ "repoPath": project_root }),
        )?),
        Source::Running => {
            // The daemon names agents by canonical repository root.
            let root = project_root
                .canonicalize()
                .unwrap_or_else(|_| project_root.to_path_buf());
            running_items(&call("agent/list", &Value::Null)?, &root)
        }
        Source::Backends => backend_items(&call("backend/list", &Value::Null)?),
    })
}

/// The values of `source` from the daemon of `data_dir`; none when it does not
/// answer.
#[cfg(unix)]
pub(crate) fn items(source: Source, root: &Path, data_dir: &Path) -> Vec<Item> {
    let socket_path = data_dir.join(ruvi_harnessd::socket::DEFAULT_SOCKET_NAME);
    fetch(
        &ruvi_harnessd::client::DaemonClient::new(socket_path),
        source,
        root,
    )
    .unwrap_or_default()
}

#[cfg(not(unix))]
pub(crate) fn items(_source: Source, _root: &Path, _data_dir: &Path) -> Vec<Item> {
    Vec::new()
}

#[cfg(test)]
#[path = "complete_tests.rs"]
mod tests;
