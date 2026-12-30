//! The steps of [`Verifier`]'s loop: what the worktree looks like now
//! ([`Snapshot`]) and how each step runs ([`LoopRunner`]).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use collective::cartography::wire::{MAX_BLOB_BYTES, SkipReason as HelperSkip, SourcePosition};
use collective::compact::cargo::compact_cargo_json;
use collective::compact::stopped::error_lines;
use collective::verify::fingerprint::{Content, Fingerprint, parse_sha256sum};
use collective::verify::status::{STATUS_ARGS, WorktreeStatus, parse_status};
use collective::verify::{ChangesOutcome, Step, StepResult, StepRunner, StepStatus};
use ruvi_harness_sandbox::{PROTECTED_WORKTREE_FILES, is_mount_placeholder};

use crate::agent_shell_cargo::{MISSING_CRATE, stopped_without_crate};
use crate::agent_shell_git::ShellGit;
use crate::agent_verify::Verifier;
use crate::agent_zone_c::{CommandConsole, ConsoleRun, plain_lines, status_line};
use crate::cartography::{BlobIndex, DEFAULT_BLOB_TIMEOUT, SkipCause, index_blobs};

/// Suffix of the files the syntax step parses.
const RUST_SUFFIX: &str = ".rs";
/// Arguments of the format step, after `cargo`.
pub const FORMAT_ARGS: &[&str] = &["fmt", "--all", "--check"];
/// Arguments of the check step, after `cargo`.
pub const CHECK_ARGS: &[&str] = &["check", "--workspace", "--all-targets"];
/// rustfmt's line naming a file it would change.
const FMT_DIFF_PREFIX: &str = "Diff in ";
/// Exit code of a command that found nothing wrong.
const EXIT_OK: i32 = 0;
/// Lines of a failed git run shown as details.
const MAX_GIT_ERROR_LINES: usize = 5;
/// Paths hashed by one [`crate::agent_verify::HASH_PROGRAM`] run, so a long
/// change list never exceeds the system's argument size.
pub const MAX_PATHS_PER_HASH_RUN: usize = 256;
/// Changed Rust files the syntax step reads in one batch; the rest are listed
/// as not checked.
pub const MAX_SYNTAX_FILES: usize = 256;
/// Ends the options of the hash program, so a path starting with `-` stays a
/// path.
const OPTIONS_END: &str = "--";
/// Option of the hash program ending each entry with NUL, so a path may
/// hold any character.
const HASH_NUL_OPTION: &str = "-z";

/// The worktree as the loop sees it: its changes and their fingerprint.
#[derive(Debug)]
pub struct Snapshot {
    /// The status, or the line saying why it could not be read.
    status: Result<WorktreeStatus, String>,
    /// The worktree's fingerprint, when it can be fully described.
    pub fingerprint: Option<Fingerprint>,
}

impl Snapshot {
    /// Lists the changes of `verifier`'s worktree and hashes them, both in
    /// its Zone C.
    pub fn take(verifier: &Verifier) -> Self {
        Self::of(&verifier.tools.git, verifier.tools.hasher.as_ref())
    }

    /// Lists the changes that `git` sees and hashes them with `hasher`.
    pub fn of(git: &ShellGit, hasher: &dyn CommandConsole) -> Self {
        let args: Vec<String> = STATUS_ARGS.iter().map(|&arg| arg.to_owned()).collect();
        let status = match git.run(&args) {
            Ok(run) if run.exit_code == Some(EXIT_OK) => {
                let mut listed = parse_status(&run.stdout);
                listed.changes.retain(|change| {
                    !is_sandboxs(&git.worktree().join(&change.path), &change.path)
                });
                Ok(listed)
            }
            Ok(run) => Err(git_failure(&run)),
            Err(line) => Err(line),
        };
        let fingerprint = status
            .as_ref()
            .ok()
            .and_then(|listed| fingerprint(hasher, listed));
        Self {
            status,
            fingerprint,
        }
    }
}

/// Whether the file at `place`, `path` in the worktree, is only there for the
/// sandbox, which covers what the agent may not write.
fn is_sandboxs(place: &Path, path: &str) -> bool {
    PROTECTED_WORKTREE_FILES.contains(&path) && is_mount_placeholder(place)
}

/// Hashes every present change in Zone C and combines the digests.
fn fingerprint(hasher: &dyn CommandConsole, status: &WorktreeStatus) -> Option<Fingerprint> {
    let present: Vec<&str> = status
        .changes
        .iter()
        .filter(|change| !change.deleted)
        .map(|change| change.path.as_str())
        .collect();
    let mut outputs = Vec::new();
    for paths in present.chunks(MAX_PATHS_PER_HASH_RUN) {
        let mut args = vec![HASH_NUL_OPTION.to_owned(), OPTIONS_END.to_owned()];
        args.extend(paths.iter().map(|&path| path.to_owned()));
        // A path that cannot be hashed (a directory, an unreadable file)
        // makes the run fail but still prints the others.
        outputs.push(hasher.run(&args).ok()?.stdout);
    }
    let digests: BTreeMap<&str, &str> = outputs
        .iter()
        .flat_map(|stdout| parse_sha256sum(stdout))
        .collect();
    let contents: Vec<Content<'_>> = status
        .changes
        .iter()
        .map(|change| match digests.get(change.path.as_str()) {
            _ if change.deleted => Content::Deleted,
            Some(digest) => Content::Digest(digest),
            None => Content::Unknown,
        })
        .collect();
    Fingerprint::of(status, &contents)
}

/// Runs each step for one [`Verifier`] over one [`Snapshot`], collecting the
/// full text of the commands it ran.
pub struct LoopRunner<'a> {
    verifier: &'a Verifier,
    snapshot: Snapshot,
    full: String,
}

impl<'a> LoopRunner<'a> {
    /// A runner over `snapshot`.
    pub fn new(verifier: &'a Verifier, snapshot: Snapshot) -> Self {
        Self {
            verifier,
            snapshot,
            full: String::new(),
        }
    }

    /// Everything the cargo steps wrote, for `output_read`.
    pub fn into_full_text(self) -> String {
        self.full
    }

    /// Reads up to [`MAX_SYNTAX_FILES`] paths in one batched Zone C call,
    /// returning `None` for unreadable, oversized, or uncapped paths.
    fn read_capped(&self, paths: &[&str]) -> Vec<Option<Vec<u8>>> {
        let count = paths.len().min(MAX_SYNTAX_FILES);
        let Some(limit) = MAX_BLOB_BYTES.checked_add(1) else {
            return vec![None; paths.len()];
        };
        let mut contents: Vec<Option<Vec<u8>>> = if count == 0 {
            Vec::new()
        } else {
            self.verifier
                .tools
                .reader
                .read_batch(&paths[..count], limit)
                .into_iter()
                .map(|result| {
                    result.ok().filter(|bytes| {
                        u32::try_from(bytes.len()).is_ok_and(|len| len <= MAX_BLOB_BYTES)
                    })
                })
                .collect()
        };
        contents.resize(paths.len(), None);
        contents
    }

    /// Runs one cargo step; `Err` holds the step's result when it could not
    /// run or did not finish.
    fn cargo(&mut self, step: Step, args: &[&str]) -> Result<ConsoleRun, StepResult> {
        let run = self
            .verifier
            .tools
            .cargo
            .run(args)
            .map(|(run, _output)| run)
            .map_err(|line| StepResult::new(step, StepStatus::Unavailable, line))?;
        self.full.push_str(&run.stdout);
        self.full.push_str(&run.stderr);
        if run.timed_out || run.exit_code.is_none() {
            let line = status_line("cargo", &run);
            return Err(StepResult::new(step, StepStatus::Unavailable, line));
        }
        Ok(run)
    }
}

impl StepRunner for LoopRunner<'_> {
    fn changes(&mut self) -> ChangesOutcome {
        let status = match &self.snapshot.status {
            Ok(status) => status,
            Err(line) => {
                return ChangesOutcome {
                    result: StepResult::new(Step::Changes, StepStatus::Failed, line.clone()),
                    has_rust: false,
                };
            }
        };
        let rust = rust_files(status).count();
        let mut summary = format!("{} changed paths, {rust} Rust files", status.changes.len());
        if status.refused > 0 {
            let _ = write!(summary, ", {} unsafe entries ignored", status.refused);
        }
        if status.truncated {
            summary.push_str(", list cut short");
        }
        ChangesOutcome {
            result: StepResult::new(Step::Changes, StepStatus::Passed, summary),
            has_rust: rust > 0,
        }
    }

    fn syntax(&mut self) -> StepResult {
        let Some(indexer) = &self.verifier.tools.indexer else {
            let line = "the parser helper is not installed next to ruvi-harnessd";
            return StepResult::new(Step::Syntax, StepStatus::Unavailable, line);
        };
        let Ok(status) = &self.snapshot.status else {
            return StepResult::new(Step::Syntax, StepStatus::Unavailable, "");
        };
        let paths: Vec<&str> = rust_files(status)
            .map(|index| status.changes[index].path.as_str())
            .collect();
        let contents = self.read_capped(&paths);
        let files: Vec<(&str, Option<&[u8]>)> = paths
            .iter()
            .zip(&contents)
            .map(|(&path, bytes)| (path, bytes.as_deref()))
            .collect();
        let blobs: Vec<&[u8]> = files.iter().filter_map(|(_, bytes)| *bytes).collect();
        match index_blobs(&|| indexer.command(), &blobs, DEFAULT_BLOB_TIMEOUT) {
            Ok(answers) => syntax_result(&files, &answers),
            Err(err) => StepResult::new(Step::Syntax, StepStatus::Unavailable, err.to_string()),
        }
    }

    fn format(&mut self) -> StepResult {
        let run = match self.cargo(Step::Format, FORMAT_ARGS) {
            Ok(run) => run,
            Err(result) => return result,
        };
        if run.exit_code == Some(EXIT_OK) {
            return StepResult::new(Step::Format, StepStatus::Passed, "");
        }
        let root = self.verifier.worktree.to_string_lossy().into_owned();
        let mut files: Vec<String> = format!("{}\n{}", run.stdout, run.stderr)
            .lines()
            .filter_map(|line| line.strip_prefix(FMT_DIFF_PREFIX))
            .map(|place| unformatted_file(place, &root))
            .collect();
        files.dedup();
        let summary = format!("{} files need cargo fmt", files.len());
        StepResult::new(Step::Format, StepStatus::Failed, summary).with_details(files)
    }

    fn check(&mut self) -> StepResult {
        let run = match self.cargo(Step::Check, CHECK_ARGS) {
            Ok(run) => run,
            Err(result) => return result,
        };
        if stopped_without_crate(&run) {
            return StepResult::new(Step::Check, StepStatus::Unavailable, MISSING_CRATE)
                .with_details(error_lines(&run.stderr));
        }
        let report = compact_cargo_json(&run.stdout);
        let rendered = report.render();
        let mut lines: Vec<String> = rendered.lines().map(str::to_owned).collect();
        let summary = lines.remove(0);
        if report.success.is_none() && run.exit_code != Some(EXIT_OK) {
            lines.extend(error_lines(&run.stderr));
        }
        let status = if run.exit_code == Some(EXIT_OK) {
            StepStatus::Passed
        } else {
            StepStatus::Failed
        };
        StepResult::new(Step::Check, status, summary).with_details(lines)
    }
}

/// Indexes of the changes that are present Rust files.
fn rust_files(status: &WorktreeStatus) -> impl Iterator<Item = usize> + '_ {
    status
        .changes
        .iter()
        .enumerate()
        .filter(|(_, change)| !change.deleted && change.path.ends_with(RUST_SUFFIX))
        .map(|(index, _)| index)
}

/// The syntax step's result from the helper's `answers`, one per file that
/// was read, in order.
fn syntax_result(files: &[(&str, Option<&[u8]>)], answers: &[BlobIndex]) -> StepResult {
    let mut answers = answers.iter();
    let mut failed = Vec::new();
    let mut unchecked = Vec::new();
    for &(path, bytes) in files {
        let answer = bytes.and_then(|_| answers.next());
        match answer.map(verdict) {
            Some(Verdict::Parses) => {}
            Some(Verdict::Broken(why)) => failed.push(format!("{path}: {why}")),
            Some(Verdict::BrokenAt(at)) => {
                failed.push(format!("{path}:{}:{}: does not parse", at.line, at.column));
            }
            Some(Verdict::Unchecked(why)) => unchecked.push(format!("{path}: not checked, {why}")),
            None => unchecked.push(format!("{path}: not checked, unreadable or too large")),
        }
    }
    let parsed = files.len() - failed.len() - unchecked.len();
    let mut summary = format!("{parsed} of {} Rust files parse", files.len());
    if !unchecked.is_empty() {
        let _ = write!(summary, ", {} not checked", unchecked.len());
    }
    let status = if failed.is_empty() {
        StepStatus::Passed
    } else {
        StepStatus::Failed
    };
    failed.extend(unchecked);
    StepResult::new(Step::Syntax, status, summary).with_details(failed)
}

/// What one helper answer says about the syntax of a file.
enum Verdict {
    Parses,
    Broken(&'static str),
    BrokenAt(SourcePosition),
    Unchecked(&'static str),
}

fn verdict(answer: &BlobIndex) -> Verdict {
    match answer {
        BlobIndex::Symbols { .. }
        | BlobIndex::Skipped(SkipCause::Helper(
            HelperSkip::InvalidSymbols | HelperSkip::OutputTooLarge,
        )) => Verdict::Parses,
        BlobIndex::Skipped(SkipCause::ParseError(at)) => Verdict::BrokenAt(*at),
        BlobIndex::Skipped(SkipCause::Helper(HelperSkip::ParseError)) => {
            Verdict::Broken("does not parse")
        }
        BlobIndex::Skipped(SkipCause::Helper(HelperSkip::TooDeep)) => {
            Verdict::Broken("brackets nest too deep")
        }
        BlobIndex::Skipped(SkipCause::Helper(HelperSkip::NotUtf8)) => {
            Verdict::Broken("is not UTF-8")
        }
        BlobIndex::Skipped(SkipCause::Helper(HelperSkip::TooLarge) | SkipCause::TooLarge) => {
            Verdict::Unchecked("too large")
        }
        BlobIndex::Skipped(_) => Verdict::Unchecked("the parser did not answer"),
    }
}

/// The file of a rustfmt `Diff in <path>:<line>:` line, relative to `root`.
fn unformatted_file(place: &str, root: &str) -> String {
    let place = place.trim_end().trim_end_matches(':');
    let file = place.rsplit_once(':').map_or(place, |(file, _line)| file);
    file.strip_prefix(root)
        .map_or(file, |rest| rest.trim_start_matches('/'))
        .to_owned()
}

/// The first lines of a failed git run.
fn git_failure(run: &ConsoleRun) -> String {
    let text = plain_lines(&run.stderr, MAX_GIT_ERROR_LINES);
    let status = status_line("git", run);
    if text.is_empty() {
        status
    } else {
        format!("{status}: {text}")
    }
}

#[cfg(test)]
#[path = "agent_verify_steps_tests.rs"]
mod tests;
