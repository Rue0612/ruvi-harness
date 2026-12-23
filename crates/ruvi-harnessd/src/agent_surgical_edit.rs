//! The `edit_symbol` and `edit_slice` tools (`docs/surgical-tools-design.md`
//! §5): one anchored edit per call, replacing whole lines of a worktree file
//! only when they still hash to what the agent last read.
//!
//! Two tools, not one `edit` with either target, so each schema takes only
//! its own fields and a call that mixes them is refused before it runs.
//!
//! The file is read again through the same confined path as the reads, the
//! edit is checked against its current text, and the new text is written by
//! [`WRITE_PROGRAM`] in the agent's own Zone C, never by the daemon: the
//! kernel then keeps the write inside the worktree whatever links the path
//! goes through. Plan mode never edits.

use std::fmt::Debug;
use std::sync::Arc;

use collective::cartography::symbol::SymbolKind;
use collective::memory::anchor::TaggedHash;
use collective::surgical::edit::{EditTarget, Edited, apply_edit};
use collective::surgical::text_hash;
use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ExecutionMode};
use serde_json::{Value, json};

use crate::agent_shell_cargo::TurnMode;
use crate::agent_surgical::{SurgicalReads, kind_arg, line_arg, string_arg};
use crate::agent_zone_c::{CommandSetup, ZoneCCommand};

/// Tool name: replace one symbol of a Rust file.
pub const TOOL_EDIT_SYMBOL: &str = "edit_symbol";
/// Tool name: replace a line range of a file.
pub const TOOL_EDIT_SLICE: &str = "edit_slice";
/// Program that writes its standard input to the file it is given
/// (`tee -- <path>`), run in Zone C.
pub const WRITE_PROGRAM: &str = "tee";
/// End of a program's options, so a path is never read as one.
const OPTIONS_END: &str = "--";
/// The exit code of a run that succeeded.
const EXIT_OK: i32 = 0;
/// First word of an applied edit's answer.
const EDITED_KEYWORD: &str = "EDITED";
/// Refusal in Plan mode.
const PLAN_REFUSAL: &str = "edits are not allowed in Plan mode";

/// Writes one worktree file.
pub trait FileWriter: Send + Sync + Debug {
    /// Replaces the content of `path` (relative to the worktree) with
    /// `bytes`.
    ///
    /// # Errors
    /// A line for the agent when the file cannot be written.
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String>;
}

/// [`WRITE_PROGRAM`] in the agent's Zone C.
#[derive(Debug)]
pub struct ZoneCWriter {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
}

impl FileWriter for ZoneCWriter {
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let setup = CommandSetup {
            program: WRITE_PROGRAM,
            target_dir: None,
            home: None,
            env: &[],
            timeout: DEFAULT_CONSOLE_TIMEOUT,
        };
        let args = [OPTIONS_END.to_owned(), path.to_owned()];
        let run = self.zone.run_with_input(&setup, &args, Some(bytes))?;
        if run.exit_code == Some(EXIT_OK) {
            Ok(())
        } else {
            Err(format!("cannot write `{path}`"))
        }
    }
}

/// One agent's surgical edits.
#[derive(Debug)]
pub struct SurgicalEdits {
    reads: Arc<SurgicalReads>,
    writer: Box<dyn FileWriter>,
    mode: Arc<TurnMode>,
}

impl SurgicalEdits {
    /// Edits the files `reads` reads, writing them through `writer`, only
    /// while `mode` is not Plan.
    #[must_use]
    pub fn new(
        reads: Arc<SurgicalReads>,
        writer: Box<dyn FileWriter>,
        mode: Arc<TurnMode>,
    ) -> Self {
        Self {
            reads,
            writer,
            mode,
        }
    }

    /// `edit_symbol`'s answer to `arguments`.
    ///
    /// # Errors
    /// A line for the agent; the file is then unchanged.
    pub fn edit_symbol(&self, arguments: &Value) -> Result<String, String> {
        self.refuse_in_plan()?;
        let qualname = string_arg(arguments, "qualname")?;
        let kind = kind_arg(arguments)?;
        let expected = expected_arg(arguments)?;
        let replacement = string_arg(arguments, "replacement")?;
        let (path, text) = self.reads.file(arguments)?;
        let symbols = self.reads.symbols_of(&path, &text)?;
        let target = EditTarget::Symbol {
            symbols: &symbols,
            qualname,
            kind,
            expected: &expected,
        };
        let edited = apply_edit(&path, &text, target, replacement).map_err(|e| e.to_string())?;
        self.commit(&path, &edited)
    }

    /// `edit_slice`'s answer to `arguments`.
    ///
    /// # Errors
    /// A line for the agent; the file is then unchanged.
    pub fn edit_slice(&self, arguments: &Value) -> Result<String, String> {
        self.refuse_in_plan()?;
        let start = line_arg(arguments, "start")?;
        let end = line_arg(arguments, "end")?;
        let expected = expected_arg(arguments)?;
        let replacement = string_arg(arguments, "replacement")?;
        let (path, text) = self.reads.file(arguments)?;
        let target = EditTarget::Slice {
            start,
            end,
            expected: &expected,
        };
        let edited = apply_edit(&path, &text, target, replacement).map_err(|e| e.to_string())?;
        self.commit(&path, &edited)
    }

    fn refuse_in_plan(&self) -> Result<(), String> {
        if self.mode.get() == ExecutionMode::Plan {
            Err(PLAN_REFUSAL.to_owned())
        } else {
            Ok(())
        }
    }

    /// Writes the edited text, then reads it back: the answer names the
    /// replacement's lines and hash only when the file now holds exactly
    /// that text.
    fn commit(&self, path: &str, edited: &Edited) -> Result<String, String> {
        self.writer.write(path, edited.text.as_bytes())?;
        let (_, now) = self.reads.file(&json!({ "path": path }))?;
        if text_hash(&now) != text_hash(&edited.text) {
            return Err(format!(
                "`{path}` changed while it was written; read it again before the next edit"
            ));
        }
        Ok(match &edited.region {
            Some(region) => format!(
                "{EDITED_KEYWORD} {path} L{}-{} {}",
                region.lines.start,
                region.lines.end,
                region.hash.as_str()
            ),
            None => format!("{EDITED_KEYWORD} {path}: the lines were deleted"),
        })
    }
}

/// The required `expected` hash.
fn expected_arg(arguments: &Value) -> Result<TaggedHash, String> {
    let text = string_arg(arguments, "expected")?;
    TaggedHash::try_from(text.to_owned())
        .map_err(|_| "`expected` must be a hash from a TEXT line".to_owned())
}

/// The `tools/list` entry of `edit_symbol`.
#[must_use]
pub fn symbol_definition() -> Value {
    let kinds: Vec<&str> = SymbolKind::ALL.iter().map(|kind| kind.as_str()).collect();
    json!({
        "name": TOOL_EDIT_SYMBOL,
        "description": "Replace one symbol of a Rust file in your worktree with `replacement`. \
            `expected` is the hash from the TEXT line you read it with; if the symbol \
            changed since, nothing is written. The replacement ends with a line break \
            like the lines it replaces; an empty one deletes the symbol. Answers the \
            new lines and their hash, so the next edit needs no new read.",
        "inputSchema": {
            "type": "object",
            "required": ["path", "qualname", "expected", "replacement"],
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "qualname": { "type": "string" },
                "kind": { "type": "string", "enum": kinds },
                "expected": { "type": "string" },
                "replacement": { "type": "string" }
            }
        }
    })
}

/// The `tools/list` entry of `edit_slice`.
#[must_use]
pub fn slice_definition() -> Value {
    json!({
        "name": TOOL_EDIT_SLICE,
        "description": "Replace lines start..=end (from 1) of a file in your worktree with \
            `replacement`. `expected` is the hash from the TEXT line you read those lines \
            with; if they changed since, nothing is written. The replacement ends with a \
            line break like the lines it replaces; an empty one deletes them. Answers the \
            new lines and their hash, so the next edit needs no new read.",
        "inputSchema": {
            "type": "object",
            "required": ["path", "start", "end", "expected", "replacement"],
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "start": { "type": "integer", "minimum": 1 },
                "end": { "type": "integer", "minimum": 1 },
                "expected": { "type": "string" },
                "replacement": { "type": "string" }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_surgical_edit_tests.rs"]
mod tests;
