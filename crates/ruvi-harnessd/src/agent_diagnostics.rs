//! The `lsp_diagnostics` tool: what the editor reported for the agent's
//! worktree (`docs/cartography-design.md` §3).
//!
//! The harness runs no language server. The plugin reads Ruvi's diagnostics
//! (`editor/diagnostics`) when it sends `agent/prompt` and attaches them as
//! `diagnostics`; the supervisor keeps the part inside the agent's worktree
//! here, for that turn. A prompt without them clears the snapshot, so the
//! agent never reads diagnostics from an earlier turn as current ones.
//!
//! The store belongs to one agent and is reached only through that agent's
//! own MCP socket. The tool only reads, so Plan mode keeps it.
//!
//! No language server runs in a worktree, so the description and every answer
//! start from [`NO_LANGUAGE_SERVER`]: an empty list is not a clean check.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use collective::diagnostics::{MAX_SHOWN_DIAGNOSTICS, Snapshot};
use serde_json::{Value, json};

/// Tool name: the editor's diagnostics for files in the worktree.
pub const TOOL_LSP_DIAGNOSTICS: &str = "lsp_diagnostics";
/// Said in the description and ahead of every answer.
pub const NO_LANGUAGE_SERVER: &str = "No language server runs in your worktree, so an empty \
     list proves nothing: check the code with the project's build or tests through the \
     `shell` tool (offered in Build turns).";
/// Answer when the last prompt carried no diagnostics.
pub const NO_SNAPSHOT: &str = "editor diagnostics: not available for this turn \
     (the editor sent none; it may lack the editor-read grant)";

/// One agent's latest editor diagnostics.
#[derive(Debug)]
pub struct EditorDiagnostics {
    worktree: PathBuf,
    /// Other spellings of the worktree path the editor may use, such as its
    /// canonical path behind a symlink.
    aliases: Vec<PathBuf>,
    snapshot: Mutex<Option<Snapshot>>,
}

impl EditorDiagnostics {
    /// An empty store for the agent working in `worktree`.
    #[must_use]
    pub fn new(worktree: PathBuf) -> Self {
        let aliases = std::fs::canonicalize(&worktree)
            .ok()
            .filter(|canonical| *canonical != worktree)
            .into_iter()
            .collect();
        Self {
            worktree,
            aliases,
            snapshot: Mutex::default(),
        }
    }

    /// Replaces the snapshot with the worktree's part of `raw` (the
    /// `diagnostics` array a prompt carried), or clears it when the prompt
    /// had none.
    pub fn replace(&self, raw: Option<&Value>) {
        let next = raw.map(|raw| Snapshot::from_editor(raw, &self.worktree, &self.aliases));
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = next;
    }

    /// Answers the tool for `arguments` (`{ "path"? }`): the compact text,
    /// and the full list when the compact one leaves diagnostics out.
    ///
    /// # Errors
    /// Why the arguments are refused.
    pub fn answer(&self, arguments: &Value) -> Result<DiagnosticsAnswer, String> {
        let prefix = path_argument(arguments)?;
        let snapshot = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(snapshot) = snapshot.as_ref() else {
            return Ok(DiagnosticsAnswer {
                compact: warned(NO_SNAPSHOT),
                full: None,
            });
        };
        let prefix = prefix.as_deref();
        let cut = snapshot.count(prefix) > MAX_SHOWN_DIAGNOSTICS;
        Ok(DiagnosticsAnswer {
            compact: warned(&snapshot.render(prefix, MAX_SHOWN_DIAGNOSTICS)),
            full: cut.then(|| snapshot.render(prefix, usize::MAX)),
        })
    }
}

/// What `lsp_diagnostics` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsAnswer {
    /// At most [`MAX_SHOWN_DIAGNOSTICS`] diagnostics.
    pub compact: String,
    /// Every diagnostic, kept behind an `output_read` handle; `None` when
    /// the compact text already shows them all.
    pub full: Option<String>,
}

/// `answer` behind the warning, so it is read before any error count.
fn warned(answer: &str) -> String {
    format!("{NO_LANGUAGE_SERVER}\n{answer}")
}

/// The optional `path` filter: relative to the worktree, without `..`.
fn path_argument(arguments: &Value) -> Result<Option<PathBuf>, String> {
    match arguments.get("path") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(path)) => {
            let path = Path::new(path);
            let relative = path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
            if relative {
                let normal = path.components().filter(|c| *c != Component::CurDir);
                Ok(Some(normal.collect()))
            } else {
                Err(format!(
                    "{TOOL_LSP_DIAGNOSTICS}: `path` must be relative to the worktree, without `..`"
                ))
            }
        }
        Some(_) => Err(format!("{TOOL_LSP_DIAGNOSTICS}: `path` must be a string")),
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_LSP_DIAGNOSTICS,
        "description": format!(
            "Errors and warnings the editor showed for files in your worktree when this \
             turn's prompt was sent (files open in the editor only). {NO_LANGUAGE_SERVER} \
             Errors first, 1-based path:line:col; a long list ends with a handle for \
             output_read. Optional `path` keeps one file or directory."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": { "type": "string" }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_diagnostics_tests.rs"]
mod tests;
