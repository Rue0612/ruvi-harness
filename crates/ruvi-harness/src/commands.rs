//! `:Agent`: one git worktree and branch per AI agent.
//!
//! `:Agent new {name}` creates a worktree on a new `ruvi/agent/{name}-{n}`
//! branch, outside the project; `:Agent list`, `:Agent open {id}`,
//! `:Agent checkpoint {id} [message]`, `:Agent remove {id}` and
//! `:Agent discard {id}` work with them. The git work lives in
//! [`ruvi_harnessd::worktrees`]; this module parses the command and runs it.

use std::path::{Path, PathBuf};

use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::worktrees::{AgentWorktree, BRANCH_PREFIX, WorktreeError, WorktreeStore};

use crate::protocol::Level;

/// Name of the command this plugin adds.
pub const COMMAND_NAME: &str = "Agent";
/// The subcommands, in the order the usage message lists them.
const SUBCOMMANDS: &str = "new, list, open, checkpoint, remove, discard";

/// One `:Agent` subcommand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subcommand {
    /// Create a worktree for this agent name.
    New(String),
    /// Show every agent worktree.
    List,
    /// Open a tab on the worktree.
    Open(String),
    /// Commit everything in the worktree to its branch, with an optional
    /// message.
    Checkpoint(String, Option<String>),
    /// Remove a worktree and its branch, only if no work would be lost.
    Remove(String),
    /// Remove a worktree and its branch, throwing away its changes.
    Discard(String),
}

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

/// Parses the text after `:Agent`. No subcommand means `list`.
pub fn parse(args: &str) -> Result<Subcommand, String> {
    let args = args.trim();
    let (sub, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    let sub = if sub.is_empty() { "list" } else { sub };
    let rest = rest.trim();
    let one = |what: &str| match rest {
        "" => Err(format!("{sub} needs {what}")),
        arg if arg.contains(char::is_whitespace) => Err(format!("too many arguments: {args}")),
        arg => Ok(arg.to_owned()),
    };
    match sub {
        "new" => one("an agent name").map(Subcommand::New),
        "list" if rest.is_empty() => Ok(Subcommand::List),
        "open" => one("an agent id").map(Subcommand::Open),
        "checkpoint" => {
            let (id, message) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if id.is_empty() {
                return Err("checkpoint needs an agent id".to_owned());
            }
            let message = message.trim();
            Ok(Subcommand::Checkpoint(
                id.to_owned(),
                (!message.is_empty()).then(|| message.to_owned()),
            ))
        }
        "remove" => one("an agent id").map(Subcommand::Remove),
        "discard" => one("an agent id").map(Subcommand::Discard),
        _ => Err(format!("unknown subcommand `{args}` ({SUBCOMMANDS})")),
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

/// Runs `sub` against the repository of `project_root`, with worktrees under
/// `data_dir`. Blocks on git.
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
                open_tab: Some((w.path.clone(), format!("{COMMAND_NAME} {}", w.id))),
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
                // The plugin sandbox cannot delete branches (git rewrites
                // `.git/packed-refs` for that); git's own message says why.
                Some(_) => Outcome::warn(format!(
                    "{id}: removed; delete its branch with `git branch -D {}`",
                    removed.worktree.branch
                )),
            }
        }
    })
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
