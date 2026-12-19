//! The `lsp_diagnostics` tool: what the editor's language server reported
//! for the agent's worktree (`docs/cartography-design.md` §3).
//!
//! The harness runs no language server. The plugin reads Ruvi's diagnostics
//! (`editor/diagnostics`) when it sends `agent/prompt` and attaches them as
//! `diagnostics`; the supervisor keeps the part inside the agent's worktree
//! here, for that turn. A prompt without them clears the snapshot, so the
//! agent never reads diagnostics from an earlier turn as current ones.
//!
//! The store belongs to one agent and is reached only through that agent's
//! own MCP socket. The tool only reads, so Plan mode keeps it.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use collective::diagnostics::Snapshot;
use serde_json::{Value, json};

use crate::agent_output_read::{tool_error, tool_text};

/// Tool name: the editor's diagnostics for files in the worktree.
pub const TOOL_LSP_DIAGNOSTICS: &str = "lsp_diagnostics";
/// Answer when the last prompt carried no diagnostics.
pub const NO_SNAPSHOT: &str = "editor diagnostics: not available for this turn \
     (the editor sent none; it may lack the editor-read grant or have no language server)";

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

    /// Runs the tool on `arguments` (`{ "path"? }`); the answer is an MCP
    /// tool result.
    #[must_use]
    pub fn call(&self, arguments: &Value) -> Value {
        let prefix = match path_argument(arguments) {
            Ok(prefix) => prefix,
            Err(text) => return tool_error(&text),
        };
        let snapshot = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        match snapshot.as_ref() {
            Some(snapshot) => tool_text(&snapshot.render(prefix.as_deref())),
            None => tool_text(NO_SNAPSHOT),
        }
    }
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
        "description": "Errors and warnings the editor's language server reported for files \
                        in your worktree, as the editor showed them when this turn's prompt \
                        was sent (files open in the editor only). Errors first, 1-based \
                        path:line:col. Optional `path` keeps one file or directory.",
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
