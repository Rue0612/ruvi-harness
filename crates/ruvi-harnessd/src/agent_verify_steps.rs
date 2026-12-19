//! The steps of [`Verifier`]'s loop: what the worktree looks like now
//! ([`Snapshot`]) and how each step runs ([`LoopRunner`]).

use std::fmt::Write as _;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use collective::cartography::wire::SkipReason as HelperSkip;
use collective::compact::cargo::compact_cargo_json;
use collective::verify::fingerprint::{Content, Fingerprint, MAX_FINGERPRINT_FILE_BYTES};
use collective::verify::status::{STATUS_ARGS, WorktreeStatus, parse_status};
use collective::verify::{ChangesOutcome, Step, StepResult, StepRunner, StepStatus};
use ruvi_harness_sandbox::confine_path;

use crate::agent_verify::Verifier;
use crate::agent_zone_c::{ConsoleRun, plain_lines, status_line};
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

/// The worktree as the loop sees it: its changes and their content.
#[derive(Debug)]
pub struct Snapshot {
    /// The status, or the line saying why it could not be read.
    status: Result<WorktreeStatus, String>,
    /// One entry per change: its bytes, or `None` when deleted or unread.
    contents: Vec<Option<Vec<u8>>>,
    /// The worktree's fingerprint, when it can be fully described.
    pub fingerprint: Option<Fingerprint>,
}

impl Snapshot {
    /// Lists the changes of `verifier`'s worktree and reads them.
    pub fn take(verifier: &Verifier) -> Self {
        let args: Vec<String> = STATUS_ARGS.iter().map(|&arg| arg.to_owned()).collect();
        let status = match verifier.git.run(&args) {
            Ok(run) if run.exit_code == Some(EXIT_OK) => Ok(parse_status(&run.stdout)),
            Ok(run) => Err(git_failure(&run)),
            Err(line) => Err(line),
        };
        let Ok(listed) = &status else {
            return Self {
                status,
                contents: Vec::new(),
                fingerprint: None,
            };
        };
        let contents: Vec<Option<Vec<u8>>> = listed
            .changes
            .iter()
            .map(|change| (!change.deleted).then(|| read_capped(&verifier.worktree, &change.path)))
            .map(Option::flatten)
            .collect();
        let described: Vec<Content<'_>> = listed
            .changes
            .iter()
            .zip(&contents)
            .map(|(change, bytes)| match (change.deleted, bytes) {
                (true, _) => Content::Deleted,
                (false, Some(bytes)) => Content::Bytes(bytes),
                (false, None) => Content::Unknown,
            })
            .collect();
        let fingerprint = Fingerprint::of(listed, &described);
        Self {
            status,
            contents,
            fingerprint,
        }
    }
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

    /// Runs one cargo step; `Err` holds the step's result when it could not
    /// run or did not finish.
    fn cargo(&mut self, step: Step, args: &[&str]) -> Result<ConsoleRun, StepResult> {
        let run = self
            .verifier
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
        let Some(indexer) = &self.verifier.indexer else {
            let line = "the parser helper is not installed next to ruvi-harnessd";
            return StepResult::new(Step::Syntax, StepStatus::Unavailable, line);
        };
        let Ok(status) = &self.snapshot.status else {
            return StepResult::new(Step::Syntax, StepStatus::Unavailable, "");
        };
        let files: Vec<(&str, Option<&[u8]>)> = rust_files(status)
            .map(|index| {
                let path = status.changes[index].path.as_str();
                (path, self.snapshot.contents[index].as_deref())
            })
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
        let rendered = compact_cargo_json(&run.stdout).render();
        let mut lines = rendered.lines().map(str::to_owned);
        let summary = lines.next().unwrap_or_default();
        let status = if run.exit_code == Some(EXIT_OK) {
            StepStatus::Passed
        } else {
            StepStatus::Failed
        };
        StepResult::new(Step::Check, status, summary).with_details(lines.collect())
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
    Unchecked(&'static str),
}

fn verdict(answer: &BlobIndex) -> Verdict {
    match answer {
        BlobIndex::Symbols { .. }
        | BlobIndex::Skipped(SkipCause::Helper(
            HelperSkip::InvalidSymbols | HelperSkip::OutputTooLarge,
        )) => Verdict::Parses,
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

/// The bytes of `path` inside `root`, or `None` when it escapes the root,
/// is not a readable file, or exceeds [`MAX_FINGERPRINT_FILE_BYTES`].
fn read_capped(root: &Path, path: &str) -> Option<Vec<u8>> {
    let resolved = confine_path(root, Path::new(path)).ok()?;
    let file = File::open(resolved).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let cap = u64::try_from(MAX_FINGERPRINT_FILE_BYTES).ok()? + 1;
    let mut bytes = Vec::new();
    file.take(cap).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_FINGERPRINT_FILE_BYTES).then_some(bytes)
}

#[cfg(test)]
#[path = "agent_verify_steps_tests.rs"]
mod tests;
