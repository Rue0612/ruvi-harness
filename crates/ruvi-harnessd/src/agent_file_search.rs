//! The `list_files` and `search_text` tools (`docs/surgical-tools-design.md`
//! §7): the names of the worktree's files and the lines that hold a text, so
//! an agent without a terminal of its own finds what to read.
//!
//! Both run git with a fixed command line in the agent's Zone C. Git lists
//! the files it tracks and the new ones it does not ignore, as they are now,
//! and never follows a link. The agent chooses only the text and one path,
//! which git takes literally.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use collective::compact::clean_line;
use ruvi_harness_sandbox::{
    GIT_SHIM_SAFETY_ARGS, MAX_ZONE_C_OUTPUT_BYTES, PROTECTED_WORKTREE_FILES, is_mount_placeholder,
};
use serde_json::{Value, json};

use crate::agent_shell_git::ZoneCGit;
use crate::agent_surgical::{confined, string_arg};
use crate::agent_zone_c::{CommandConsole, ConsoleRun, ZoneCCommand};
use crate::hidden_chars::is_hidden;

/// Tool name: list the worktree's files.
pub const TOOL_LIST_FILES: &str = "list_files";
/// Tool name: find a text in the worktree's files.
pub const TOOL_SEARCH_TEXT: &str = "search_text";
/// Lists tracked, new and deleted files, each after its [`TAG_LEN`] tag. A
/// deleted file is listed twice: as tracked and as deleted.
const LIST_ARGS: &[&str] = &[
    "ls-files",
    "-z",
    "-t",
    "--cached",
    "--others",
    "--deleted",
    "--exclude-standard",
];
/// Tag of a file deleted from the worktree.
const DELETED_TAG: &str = "R ";
/// Tag of a file git does not track.
const NEW_TAG: &str = "? ";
/// Length of every tag: a letter and a space.
const TAG_LEN: usize = 2;
/// Finds lines in tracked files, skipping binary ones.
const SEARCH_ARGS: &[&str] = &[
    "grep",
    "-I",
    "-n",
    "-z",
    "--full-name",
    "--no-color",
    "--no-textconv",
];
/// Searches new files too, but then leaves out tracked files that match an
/// ignore rule, so [`SEARCH_ARGS`] runs with it and without it.
const NEW_FILES_ARG: &str = "--untracked";
/// The text is searched as it is.
const LITERAL_ARG: &str = "-F";
/// The text is an extended regular expression.
const REGEX_ARG: &str = "-E";
/// The next argument is the text, whatever it looks like.
const TEXT_ARG: &str = "-e";
/// End of a program's options.
const OPTIONS_END: &str = "--";
/// Makes git take a path as it is, not as a pattern.
const LITERAL_PATH: &str = ":(literal)";
/// Exit status of a run that found something.
const EXIT_OK: i32 = 0;
/// Exit status of a search that found nothing.
const EXIT_NOTHING: i32 = 1;

/// One agent's file list and text search.
#[derive(Debug)]
pub struct FileSearch {
    git: Box<dyn CommandConsole>,
    worktree: PathBuf,
}

impl FileSearch {
    /// Searches `worktree` by running `git` at its root.
    #[must_use]
    pub fn new(git: Box<dyn CommandConsole>, worktree: PathBuf) -> Self {
        Self { git, worktree }
    }

    /// Searches the worktree of `zone`, in that Zone C.
    #[must_use]
    pub fn in_zone(zone: &Arc<ZoneCCommand>) -> Self {
        let git = ZoneCGit {
            zone: Arc::clone(zone),
        };
        Self::new(Box::new(git), zone.worktree.clone())
    }

    /// `list_files`' answer to `arguments`: a count, then one path per line.
    ///
    /// # Errors
    /// A line for the agent.
    pub fn list_files(&self, arguments: &Value) -> Result<String, String> {
        let path = self.pathspec(arguments)?;
        let run = self.run(LIST_ARGS, &[OPTIONS_END, &path])?;
        if run.exit_code != Some(EXIT_OK) {
            return Err("git could not list the files".to_owned());
        }
        let mut files = BTreeSet::new();
        let mut deleted = BTreeSet::new();
        for entry in run.stdout.split('\0') {
            let Some((tag, path)) = entry.split_at_checked(TAG_LEN) else {
                continue;
            };
            if tag == DELETED_TAG {
                deleted.insert(path);
            } else if tag != NEW_TAG || !self.is_mount_point(path) {
                files.insert(path);
            }
        }
        let (shown, unshown): (Vec<&str>, Vec<&str>) = files
            .difference(&deleted)
            .partition(|path| can_be_shown(path));
        let mut lines = vec![format!("files: {}", shown.len())];
        lines.extend(shown.into_iter().map(str::to_owned));
        if !unshown.is_empty() {
            lines.push(format!(
                "left out, because their names cannot be shown: {}",
                unshown.len()
            ));
        }
        Ok(lines.join("\n"))
    }

    /// `search_text`'s answer to `arguments`: a count, then one
    /// `path:line:text` per line.
    ///
    /// # Errors
    /// A line for the agent.
    pub fn search_text(&self, arguments: &Value) -> Result<String, String> {
        let text = string_arg(arguments, "text")?;
        if text.is_empty() || text.contains(['\n', '\0']) {
            return Err("`text` must be part of one line".to_owned());
        }
        let regex = match arguments.get("regex") {
            None | Some(Value::Null) => false,
            Some(value) => value.as_bool().ok_or("`regex` must be true or false")?,
        };
        let path = self.pathspec(arguments)?;
        let kind = if regex { REGEX_ARG } else { LITERAL_ARG };
        let mut found = BTreeMap::new();
        for scope in [&[][..], &[NEW_FILES_ARG]] {
            let rest = [scope, &[kind, TEXT_ARG, text, OPTIONS_END, &path]].concat();
            let run = self.run(SEARCH_ARGS, &rest)?;
            if !matches!(run.exit_code, Some(EXIT_OK | EXIT_NOTHING)) {
                return Err(if regex {
                    "git could not search; check that `text` is an extended regular expression"
                } else {
                    "git could not search the files"
                }
                .to_owned());
            }
            found.extend(run.stdout.lines().filter_map(found_line));
        }
        let mut lines = vec![format!("matching lines: {}", found.len())];
        lines.extend(
            found
                .iter()
                .map(|((path, line), text)| format!("{path}:{line}:{text}")),
        );
        Ok(lines.join("\n"))
    }

    /// The pathspec of the optional `path`: that file or directory, or the
    /// whole worktree.
    fn pathspec(&self, arguments: &Value) -> Result<String, String> {
        let path = match arguments.get("path") {
            None | Some(Value::Null) => ".".to_owned(),
            Some(_) => confined(&self.worktree, string_arg(arguments, "path")?)?,
        };
        Ok(format!("{LITERAL_PATH}{path}"))
    }

    /// Runs git with `args` then `rest`. A run that was cut short is an
    /// error, so part of an answer never passes for all of it.
    fn run(&self, args: &[&str], rest: &[&str]) -> Result<ConsoleRun, String> {
        let args: Vec<String> = [GIT_SHIM_SAFETY_ARGS, args, rest]
            .concat()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let run = self.git.run(&args)?;
        if run.timed_out || run.stdout.len() >= MAX_ZONE_C_OUTPUT_BYTES {
            return Err("this is too much for one call; give a narrower `path`".to_owned());
        }
        Ok(run)
    }

    /// Whether `path` is an empty file the sandbox put over a missing
    /// protected one. It is gone after the command, unless the agent's own
    /// sandbox holds one too.
    fn is_mount_point(&self, path: &str) -> bool {
        let file = self.worktree.join(path);
        PROTECTED_WORKTREE_FILES.contains(&path)
            && (is_mount_placeholder(&file) || fs::symlink_metadata(&file).is_err())
    }
}

/// Whether `path` reads as itself on one line and names the file when it is
/// given back.
pub(crate) fn can_be_shown(path: &str) -> bool {
    !path
        .chars()
        .any(|c| is_hidden(c) || c == char::REPLACEMENT_CHARACTER)
}

/// One line of `git grep -n -z`: path, line number and text.
fn found_line(line: &str) -> Option<((String, u64), String)> {
    let (path, rest) = line.split_once('\0')?;
    // Older versions of git put a `:` after the number.
    let (number, text) = rest.split_once(['\0', ':'])?;
    Some(((clean_line(path), number.parse().ok()?), clean_line(text)))
}

/// The `tools/list` entry of `list_files`.
#[must_use]
pub fn list_definition() -> Value {
    json!({
        "name": TOOL_LIST_FILES,
        "description": "List the files of your worktree as they are now, one path per line, \
            without the ones git ignores. `path` keeps only one directory or file. A long \
            list ends with a handle for output_read.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" }
            }
        }
    })
}

/// The `tools/list` entry of `search_text`.
#[must_use]
pub fn search_definition() -> Value {
    json!({
        "name": TOOL_SEARCH_TEXT,
        "description": "Find the lines that hold `text` in the files of your worktree, as \
            path:line:text; case matters. Files that git ignores and binary files are not \
            searched. With `regex` true, `text` is an extended regular expression. `path` \
            keeps only one directory or file. A long answer ends with a handle for \
            output_read.",
        "inputSchema": {
            "type": "object",
            "required": ["text"],
            "additionalProperties": false,
            "properties": {
                "text": { "type": "string" },
                "regex": { "type": "boolean" },
                "path": { "type": "string" }
            }
        }
    })
}

#[cfg(test)]
#[path = "agent_file_search_tests.rs"]
mod tests;
