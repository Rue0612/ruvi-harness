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
    DEFAULT_CONSOLE_TIMEOUT, GIT_SHIM_SAFETY_ARGS, MAX_ZONE_C_OUTPUT_BYTES,
    PROTECTED_WORKTREE_FILES, is_mount_placeholder,
};
use serde_json::{Value, json};

use crate::agent_shell_git::{GIT_ENV, ZoneCGit};
use crate::agent_surgical::{confined, string_arg};
use crate::agent_zone_c::{CommandConsole, CommandSetup, ConsoleRun, ZoneCCommand};
use crate::hidden_chars::is_hidden;
use crate::quotas::LeaseKind;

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
/// Searches untracked non-ignored files too; skips tracked files that match an
/// ignore rule, which are searched separately only when present.
const NEW_FILES_ARG: &str = "--untracked";
/// Lists tracked files that match an ignore rule, NUL-delimited.
const TRACKED_IGNORED_ARGS: &[&str] = &["ls-files", "-z", "-i", "--cached", "--exclude-standard"];
/// Treats pathspecs literally so special characters in tracked ignored paths
/// are not parsed as globs or magic.
const LITERAL_PATHSPECS_ARG: &str = "--literal-pathspecs";
/// Maximum tracked ignored paths per `git grep` call in the non-zone fallback.
const TRACKED_IGNORED_CHUNK: usize = 256;
/// Shell program that runs the single-sandbox search inside Zone C.
const SEARCH_SHELL_PROGRAM: &str = "sh";
/// POSIX `sh` script that searches untracked and tracked files in one Zone C
/// invocation, falling back to `git --literal-pathspecs grep` over tracked
/// ignored paths only when `git ls-files` finds any.
const SEARCH_SCRIPT: &str = r#"
kind=$1
text=$2
path=$3
shift 3
git "$@" grep -I -n -z --full-name --no-color --no-textconv --untracked "$kind" -e "$text" -- "$path"
st=$?
if [ "$st" -ne 0 ] && [ "$st" -ne 1 ]; then
  exit "$st"
fi
ignored="$TMPDIR/ignored.z"
if ! git "$@" ls-files -z -i --cached --exclude-standard -- "$path" > "$ignored"; then
  exit 2
fi
if [ -s "$ignored" ]; then
  if ! xargs -0 sh -c 'git "$@"; st=$?; [ "$st" -eq 0 ] || [ "$st" -eq 1 ] || exit 255' search-ignored "$@" --literal-pathspecs grep -I -n -z --full-name --no-color --no-textconv "$kind" -e "$text" -- < "$ignored"; then
    exit 2
  fi
fi
exit 0
"#;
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

/// Runs [`SEARCH_SCRIPT`] for `search_text` in one Zone C invocation.
#[derive(Debug)]
struct ZoneCSearch {
    zone: Arc<ZoneCCommand>,
}

impl CommandConsole for ZoneCSearch {
    fn run(&self, args: &[String]) -> Result<ConsoleRun, String> {
        let setup = CommandSetup {
            program: SEARCH_SHELL_PROGRAM,
            target_dir: None,
            home: None,
            fixed: &[],
            env: GIT_ENV,
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            place: LeaseKind::Small,
        };
        self.zone.run(&setup, args)
    }
}

/// Builds the `sh -c` argv for [`SEARCH_SCRIPT`], passing `kind`, `text`,
/// `path`, and [`GIT_SHIM_SAFETY_ARGS`] as positional arguments so user input
/// never interpolates into shell code.
pub(crate) fn search_shell_args(kind: &str, text: &str, path: &str) -> Vec<String> {
    let mut args = Vec::with_capacity(GIT_SHIM_SAFETY_ARGS.len() + 6);
    args.push("-c".to_owned());
    args.push(SEARCH_SCRIPT.to_owned());
    args.push(TOOL_SEARCH_TEXT.to_owned());
    args.push(kind.to_owned());
    args.push(text.to_owned());
    args.push(path.to_owned());
    args.extend(GIT_SHIM_SAFETY_ARGS.iter().map(|&arg| arg.to_owned()));
    args
}

/// One agent's file list and text search.
#[derive(Debug)]
pub struct FileSearch {
    git: Box<dyn CommandConsole>,
    search: Option<Box<dyn CommandConsole>>,
    worktree: PathBuf,
}

impl FileSearch {
    /// Searches `worktree` by running `git` at its root.
    #[must_use]
    pub fn new(git: Box<dyn CommandConsole>, worktree: PathBuf) -> Self {
        Self {
            git,
            search: None,
            worktree,
        }
    }

    /// Searches the worktree of `zone`, in that Zone C.
    #[must_use]
    pub fn in_zone(zone: &Arc<ZoneCCommand>) -> Self {
        let git = ZoneCGit {
            zone: Arc::clone(zone),
        };
        let search = ZoneCSearch {
            zone: Arc::clone(zone),
        };
        Self {
            git: Box::new(git),
            search: Some(Box::new(search)),
            worktree: zone.worktree.clone(),
        }
    }

    /// Attaches a `sh` search runner for tests exercising [`SEARCH_SCRIPT`].
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_search_runner(mut self, runner: Box<dyn CommandConsole>) -> Self {
        self.search = Some(runner);
        self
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
        let found = if let Some(runner) = &self.search {
            let args = search_shell_args(kind, text, &path);
            let run = check_cut(runner.run(&args)?)?;
            if !matches!(run.exit_code, Some(EXIT_OK | EXIT_NOTHING)) {
                return Err(search_error(regex));
            }
            run.stdout.lines().filter_map(found_line).collect()
        } else {
            self.search_text_console(kind, text, &path, regex)?
        };
        let mut lines = vec![format!("matching lines: {}", found.len())];
        lines.extend(
            found
                .iter()
                .map(|((path, line), text)| format!("{path}:{line}:{text}")),
        );
        Ok(lines.join("\n"))
    }

    /// Fallback `search_text` over a plain `git` [`CommandConsole`]: mirrors
    /// [`SEARCH_SCRIPT`] by running `git grep --untracked` and only grepping
    /// tracked ignored paths when `git ls-files` finds any.
    fn search_text_console(
        &self,
        kind: &str,
        text: &str,
        path: &str,
        regex: bool,
    ) -> Result<BTreeMap<(String, u64), String>, String> {
        let mut found = BTreeMap::new();
        let primary = self.run(
            SEARCH_ARGS,
            &[NEW_FILES_ARG, kind, TEXT_ARG, text, OPTIONS_END, path],
        )?;
        if !matches!(primary.exit_code, Some(EXIT_OK | EXIT_NOTHING)) {
            return Err(search_error(regex));
        }
        found.extend(primary.stdout.lines().filter_map(found_line));

        let ignored_run = self.run(TRACKED_IGNORED_ARGS, &[OPTIONS_END, path])?;
        if ignored_run.exit_code != Some(EXIT_OK) {
            return Err(search_error(regex));
        }
        let ignored: Vec<&str> = ignored_run
            .stdout
            .split('\0')
            .filter(|entry| !entry.is_empty())
            .collect();
        for chunk in ignored.chunks(TRACKED_IGNORED_CHUNK) {
            let mut rest = Vec::with_capacity(SEARCH_ARGS.len() + chunk.len() + 4);
            rest.extend_from_slice(SEARCH_ARGS);
            rest.extend_from_slice(&[kind, TEXT_ARG, text, OPTIONS_END]);
            rest.extend_from_slice(chunk);
            let run = self.run(&[LITERAL_PATHSPECS_ARG], &rest)?;
            if !matches!(run.exit_code, Some(EXIT_OK | EXIT_NOTHING)) {
                return Err(search_error(regex));
            }
            found.extend(run.stdout.lines().filter_map(found_line));
        }
        Ok(found)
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
        check_cut(self.git.run(&args)?)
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

/// Rejects a run that hit its time limit or stdout cap so a truncated answer
/// never passes for a complete one.
fn check_cut(run: ConsoleRun) -> Result<ConsoleRun, String> {
    if run.timed_out || run.stdout.len() >= MAX_ZONE_C_OUTPUT_BYTES {
        return Err("this is too much for one call; give a narrower `path`".to_owned());
    }
    Ok(run)
}

/// Error line when `git grep` or `git ls-files` fails during `search_text`.
fn search_error(regex: bool) -> String {
    if regex {
        "git could not search; check that `text` is an extended regular expression"
    } else {
        "git could not search the files"
    }
    .to_owned()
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
