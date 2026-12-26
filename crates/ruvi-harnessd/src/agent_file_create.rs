//! The `create_file` tool (`docs/surgical-tools-design.md` §7): one new text
//! file in the agent's worktree, never over one that exists.
//!
//! The file is written in the agent's own Zone C, never by the daemon, and
//! takes its name in one step that fails when the name is taken. A file the
//! review could not show is refused. Plan mode neither lists nor runs the
//! tool.

use std::fmt::Debug;
use std::sync::Arc;

use collective::surgical::text_hash;
use ruvi_harness_sandbox::{ExecutionMode, GIT_SHIM_SAFETY_ARGS};
use serde_json::{Value, json};

use crate::agent_file_search::can_be_shown;
use crate::agent_shell_cargo::TurnMode;
use crate::agent_shell_git::ZoneCGit;
use crate::agent_surgical::{MAX_READ_BYTES, SurgicalReads, string_arg};
use crate::agent_surgical_edit::ZoneCWriter;
use crate::agent_zone_c::{CommandConsole, ZoneCCommand};

/// Tool name: create one file.
pub const TOOL_CREATE_FILE: &str = "create_file";
/// First word of a created file's answer.
const CREATED_KEYWORD: &str = "CREATED";
/// Asks git, by its exit status, whether it ignores a path.
const CHECK_IGNORE_ARGS: &[&str] = &["check-ignore", "-q", "--"];
/// Start of a path given to git, so it never reads one as a pattern.
const HERE: &str = "./";
/// Exit status for a path git does not ignore.
const EXIT_NOT_IGNORED: i32 = 1;
/// Refusal in Plan mode.
const PLAN_REFUSAL: &str = "files are not created in Plan mode";

/// Creates one worktree file.
pub trait FileCreator: Send + Sync + Debug {
    /// Creates `path` (relative to the worktree) with `bytes`, and the
    /// directories it needs.
    ///
    /// # Errors
    /// A line for the agent when something has that name or the file cannot
    /// be written; no part of it is left then.
    fn create(&self, path: &str, bytes: &[u8]) -> Result<(), String>;
}

/// One agent's new files.
#[derive(Debug)]
pub struct FileCreates {
    reads: Arc<SurgicalReads>,
    creator: Box<dyn FileCreator>,
    git: Box<dyn CommandConsole>,
    mode: Arc<TurnMode>,
}

impl FileCreates {
    /// Creates files where `reads` reads them, through `creator`, asking
    /// `git` what it ignores, only while `mode` is Build.
    #[must_use]
    pub fn new(
        reads: Arc<SurgicalReads>,
        creator: Box<dyn FileCreator>,
        git: Box<dyn CommandConsole>,
        mode: Arc<TurnMode>,
    ) -> Self {
        Self {
            reads,
            creator,
            git,
            mode,
        }
    }

    /// Creates files in `zone`, where `reads` reads them.
    #[must_use]
    pub fn in_zone(
        zone: &Arc<ZoneCCommand>,
        reads: &Arc<SurgicalReads>,
        mode: &Arc<TurnMode>,
    ) -> Self {
        let creator = ZoneCWriter {
            zone: Arc::clone(zone),
        };
        let git = ZoneCGit {
            zone: Arc::clone(zone),
        };
        Self::new(
            Arc::clone(reads),
            Box::new(creator),
            Box::new(git),
            Arc::clone(mode),
        )
    }

    /// Whether the agent sees the tool now: only in a Build turn.
    #[must_use]
    pub fn is_offered(&self) -> bool {
        self.mode.get() == ExecutionMode::Build
    }

    /// `create_file`'s answer to `arguments`. The file is read back, so the
    /// answer's hash is of what it really holds.
    ///
    /// # Errors
    /// A line for the agent.
    pub fn create_file(&self, arguments: &Value) -> Result<String, String> {
        if !self.is_offered() {
            return Err(PLAN_REFUSAL.to_owned());
        }
        let text = string_arg(arguments, "text")?;
        if text.contains('\0') {
            return Err("`text` has a NUL, so the review could not show it".to_owned());
        }
        if u32::try_from(text.len()).map_or(true, |len| len > MAX_READ_BYTES) {
            return Err(format!("`text` is larger than {MAX_READ_BYTES} bytes"));
        }
        let path = self.reads.new_path(string_arg(arguments, "path")?)?;
        if !can_be_shown(&path) {
            return Err("`path` has characters the review could not show".to_owned());
        }
        self.refuse_ignored(&path)?;
        self.creator.create(&path, text.as_bytes())?;
        let (_, now) = self.reads.file(&json!({ "path": path }))?;
        if now != text {
            return Err(format!(
                "`{path}` changed while it was created; read it before you edit it"
            ));
        }
        Ok(match text.lines().count() {
            0 => format!("{CREATED_KEYWORD} {path}: it is empty"),
            lines => format!(
                "{CREATED_KEYWORD} {path} L1-{lines} {}",
                text_hash(text).as_str()
            ),
        })
    }

    /// Refuses a path git ignores, or one git cannot judge.
    fn refuse_ignored(&self, path: &str) -> Result<(), String> {
        let path = format!("{HERE}{path}");
        let args: Vec<String> = [GIT_SHIM_SAFETY_ARGS, CHECK_IGNORE_ARGS, &[&path]]
            .concat()
            .into_iter()
            .map(str::to_owned)
            .collect();
        if self.git.run(&args)?.exit_code == Some(EXIT_NOT_IGNORED) {
            Ok(())
        } else {
            Err("git ignores this path, so the review would not show the file".to_owned())
        }
    }
}

/// The tool's `tools/list` entry.
#[must_use]
pub fn definition() -> Value {
    json!({
        "name": TOOL_CREATE_FILE,
        "description": "Create a new text file in your worktree with exactly `text`, and the \
            directories it needs. Nothing is written when `path` already exists or git \
            ignores it. Answers the file's lines and their hash, so edit_slice needs no \
            read. The user sees the file in the review.",
        "inputSchema": {
            "type": "object",
            "required": ["path", "text"],
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "text": { "type": "string" }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_file_create_tests.rs"]
mod tests;
