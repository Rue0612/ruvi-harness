//! The `edit_symbol` and `edit_slice` tools (`docs/surgical-tools-design.md`
//! §5): one anchored edit per call, replacing whole lines of a worktree file
//! only when they still hash to what the agent last read.
//!
//! Two tools, not one `edit` with either target, so each schema takes only
//! its own fields and a call that mixes them is refused before it runs.
//!
//! The file is read again through the same confined path as the reads, the
//! edit is checked against its current text, and the new text is written in
//! the agent's own Zone C, never by the daemon: the kernel then keeps the
//! write inside the worktree whatever links the path goes through. It goes
//! to a temporary file that replaces the edited one in one rename, so a
//! write that stops partway leaves the file as it was. Plan mode never
//! edits.

use std::fmt::Debug;
use std::sync::Arc;

use collective::cartography::symbol::SymbolKind;
use collective::memory::anchor::TaggedHash;
use collective::surgical::edit::{EditTarget, Edited, apply_edit};
use collective::surgical::text_hash;
use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, ExecutionMode};
use serde_json::{Value, json};

use crate::agent_file_create::FileCreator;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_surgical::{SurgicalReads, kind_arg, line_arg, string_arg};
use crate::agent_zone_c::{CommandSetup, ZoneCCommand};
use crate::quotas::LeaseKind;

/// Tool name: replace one symbol of a Rust file.
pub const TOOL_EDIT_SYMBOL: &str = "edit_symbol";
/// Tool name: replace a line range of a file.
pub const TOOL_EDIT_SLICE: &str = "edit_slice";
/// Program that writes its standard input to the temporary file
/// (`tee -- <temporary>`), run in Zone C like every step of a write.
pub const WRITE_PROGRAM: &str = "tee";
/// Program that makes the temporary file (`mktemp -- <template>`).
const TEMP_PROGRAM: &str = "mktemp";
/// Name of the temporary file next to the edited one; `mktemp` replaces the
/// `X`s.
const TEMP_TEMPLATE: &str = ".ruvi-edit.XXXXXXXXXX";
/// The part of [`TEMP_TEMPLATE`] `mktemp` replaces.
const TEMP_RANDOM: char = 'X';
/// Program that gives the temporary file the edited file's mode
/// (`chmod --reference=<path> -- <temporary>`).
const MODE_PROGRAM: &str = "chmod";
const MODE_FROM_OPTION: &str = "--reference=";
/// Program that renames the temporary file over the edited one in one step
/// (`mv -f -T -- <temporary> <path>`).
const RENAME_PROGRAM: &str = "mv";
const RENAME_FORCE: &str = "-f";
/// Never moves the file into a directory of that name.
const RENAME_NO_DIR: &str = "-T";
/// Program that removes the temporary file after a failed step.
const REMOVE_PROGRAM: &str = "rm";
const REMOVE_FORCE: &str = "-f";
/// Mode of a new file: what the umask allows, never executable.
const MODE_NEW_FILE: &str = "=rw";
/// Program that gives the temporary file its name, unless it is taken
/// (`ln -T -- <temporary> <path>`).
const LINK_PROGRAM: &str = "ln";
/// Never links into a directory of that name.
const LINK_NO_DIR: &str = "-T";
/// Program that makes a new file's directories (`mkdir -p -- <dir>`).
const DIR_PROGRAM: &str = "mkdir";
const DIR_PARENTS: &str = "-p";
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

/// Writes a file in the agent's Zone C without ever leaving it cut short:
/// the text goes to a new temporary file next to it, which takes the
/// file's mode and then replaces it in one rename. A write that stops
/// partway (a timeout, a kill, a full disk) leaves the file as it was.
#[derive(Debug)]
pub struct ZoneCWriter {
    /// The agent's Zone C.
    pub zone: Arc<ZoneCCommand>,
}

impl ZoneCWriter {
    /// Runs `program` with `args` (and `input`) in Zone C; `Err` names the
    /// step that failed.
    fn step(&self, program: &str, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let setup = CommandSetup {
            program,
            target_dir: None,
            home: None,
            fixed: &[],
            env: &[],
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            place: LeaseKind::Small,
        };
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        let run = self.zone.run_with_input(&setup, &args, input)?;
        if run.exit_code == Some(EXIT_OK) {
            Ok(run.stdout)
        } else {
            Err(program.to_owned())
        }
    }

    /// A new, empty temporary file next to `path`, made by `mktemp` so it
    /// never reuses an existing name.
    fn temporary(&self, path: &str) -> Result<String, String> {
        let template = match path.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{TEMP_TEMPLATE}"),
            None => TEMP_TEMPLATE.to_owned(),
        };
        let out = self.step(TEMP_PROGRAM, &[OPTIONS_END, &template], None)?;
        let made = String::from_utf8(out).map_err(|_| TEMP_PROGRAM.to_owned())?;
        let made = made.strip_suffix('\n').unwrap_or(&made);
        let prefix = template.trim_end_matches(TEMP_RANDOM);
        let valid = made.len() == template.len()
            && made.starts_with(prefix)
            && !made.contains(['\n', '\0']);
        if valid {
            Ok(made.to_owned())
        } else {
            Err(TEMP_PROGRAM.to_owned())
        }
    }

    /// Gives `temporary` its mode and its text.
    fn fill(&self, temporary: &str, mode: &str, bytes: &[u8]) -> Result<(), String> {
        self.step(MODE_PROGRAM, &[mode, OPTIONS_END, temporary], None)?;
        self.step(WRITE_PROGRAM, &[OPTIONS_END, temporary], Some(bytes))?;
        Ok(())
    }

    /// Runs `program` with `options` to give `temporary` the name `path`.
    fn place(
        &self,
        program: &str,
        options: &[&str],
        temporary: &str,
        path: &str,
    ) -> Result<(), String> {
        let args = [options, &[OPTIONS_END, temporary, path]].concat();
        self.step(program, &args, None).map(drop)
    }

    /// Removes `temporary`, as far as it can.
    fn discard(&self, temporary: &str) {
        let _ = self.step(
            REMOVE_PROGRAM,
            &[REMOVE_FORCE, OPTIONS_END, temporary],
            None,
        );
    }
}

impl FileWriter for ZoneCWriter {
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let mode = format!("{MODE_FROM_OPTION}{path}");
        let rename = [RENAME_FORCE, RENAME_NO_DIR];
        self.temporary(path)
            .and_then(|temporary| {
                self.fill(&temporary, &mode, bytes)
                    .and_then(|()| self.place(RENAME_PROGRAM, &rename, &temporary, path))
                    .inspect_err(|_| self.discard(&temporary))
            })
            .map_err(|step| format!("cannot write `{path}` ({step} failed); it is unchanged"))
    }
}

/// Creates a file the same way, but gives it its name with a hard link,
/// which fails when anything already has that name, even a link that leads
/// nowhere.
impl FileCreator for ZoneCWriter {
    fn create(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let directories = path.rsplit_once('/').map_or(Ok(()), |(dir, _)| {
            self.step(DIR_PROGRAM, &[DIR_PARENTS, OPTIONS_END, dir], None)
                .map(drop)
        });
        directories
            .and_then(|()| self.temporary(path))
            .and_then(|temporary| {
                let created = self
                    .fill(&temporary, MODE_NEW_FILE, bytes)
                    .and_then(|()| self.place(LINK_PROGRAM, &[LINK_NO_DIR], &temporary, path));
                self.discard(&temporary);
                created
            })
            .map_err(|step| format!("cannot create `{path}` ({step} failed)"))
    }
}

impl ZoneCWriter {
    /// Removes the file at `path`.
    ///
    /// # Errors
    /// A line that says why it is still there.
    pub(crate) fn remove(&self, path: &str) -> Result<(), String> {
        self.step(REMOVE_PROGRAM, &[OPTIONS_END, path], None)
            .map(drop)
            .map_err(|step| format!("cannot remove `{path}` ({step} failed)"))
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
