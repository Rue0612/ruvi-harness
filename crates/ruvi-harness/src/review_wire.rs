//! Wire types and review-assembly model split out of [`crate::review`] so both
//! files stay well under the 500-line limit (`AGENTS.md` rule 9).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ruvi_harnessd::chats::sent::SentCode;
use ruvi_harnessd::join::MarkedSymbol;
use ruvi_harnessd::review::text_sha256;
use ruvi_harnessd::worktrees::BRANCH_PREFIX;
use serde::Deserialize;
use serde_json::{Value, json};

use ruvi_plugin_sdk::protocol::Position;

/// Serialized bytes of file changes one `review/propose` carries at most.
/// Ruvi takes 8 MiB in one message; the rest is left for the envelope, the
/// title and the description.
pub(crate) const PROPOSE_BUDGET_BYTES: usize = 7 * 1024 * 1024;

/// Told on the map of a file that needs no change.
const SAME: &str = "your file has this text already";
/// Said of [`Review::solves`], before their paths.
const SOLVES: &str = "The pull request of this chat didn't fit your newest code. This review shows \
    all that it changes there now, and solves it in:";
const SAME_THERE: &str = "the pull request of this chat has this text already";

/// `review/prepare`'s answer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prepared {
    pub base: String,
    pub head: String,
    pub plan: Plan,
    /// `ui/flow/open` parameters whose review targets lack the review id;
    /// `None` when the daemon could not index the change.
    #[serde(default)]
    pub walkthrough: Option<Value>,
    /// Whether the agent explains its work on the map, for tokens.
    #[serde(default)]
    pub explain: bool,
    /// What the user asked the chat for first.
    #[serde(default)]
    pub title: Option<String>,
    /// Whether the agent does a task of a team.
    #[serde(default)]
    pub of_team: bool,
    /// The code in the chat's pull request that the user's files lack.
    #[serde(default)]
    pub pull_request: Option<SentCode>,
    /// The turn was for a pull request that nobody reads first.
    #[serde(default)]
    pub for_pull_request: bool,
}

/// `review/propose`'s answer.
#[derive(Debug, Deserialize)]
pub(crate) struct Opened {
    pub review: u64,
}

/// `review/join`'s answer.
#[derive(Debug, Deserialize)]
pub(crate) struct JoinResponse {
    pub results: Vec<JoinFileResult>,
}

/// One file's outcome from `review/join`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JoinFileResult {
    pub path: String,
    pub outcome: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub both_sides: Vec<MarkedSymbol>,
    #[serde(default)]
    pub detail: Option<String>,
}

/// What the agent changed, as the daemon read it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Plan {
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub left_out: Vec<LeftOut>,
    #[serde(default)]
    pub skipped: Skipped,
    /// The path of the test that judged the work of a team's agent.
    #[serde(default)]
    pub judging_test: Option<String>,
}

impl Plan {
    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.left_out.is_empty() && self.skipped.total() == 0
    }
}

/// One changed text file.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    pub path: String,
    /// SHA-256 of the text the agent started from; `None` for a new file.
    #[serde(default)]
    pub base_sha256: Option<String>,
    /// The text after the turn; `None` for a deletion.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub delete: bool,
}

/// A changed file the daemon left out, and why.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct LeftOut {
    pub path: String,
    pub reason: String,
}

/// Entries git's diff left out.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Skipped {
    #[serde(default)]
    pub symlinks: usize,
    #[serde(default)]
    pub submodules: usize,
    #[serde(default)]
    pub unsafe_paths: usize,
    #[serde(default)]
    pub other: usize,
}

impl Skipped {
    pub(crate) fn total(&self) -> usize {
        self.symlinks + self.submodules + self.unsafe_paths + self.other
    }
}

/// The user's copy of a changed file.
#[derive(Debug)]
pub(crate) enum Current {
    /// No file and no buffer.
    Missing,
    /// The text, from the open buffer (with its id and version) or the disk.
    Text {
        text: String,
        buffer: Option<(u64, u64)>,
    },
    /// A file that is not UTF-8 text, or could not be read.
    Unreadable,
}

impl Current {
    /// `text` in no buffer, or no file.
    pub(crate) fn of(text: Option<String>) -> Self {
        text.map_or(Self::Missing, |text| Self::Text { text, buffer: None })
    }
}

/// An open buffer that has a file.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct OpenBuffer {
    pub buffer: u64,
    pub path: PathBuf,
    /// Its text is not on disk.
    #[serde(default)]
    pub modified: bool,
}

/// The user's copy of a proposed file, which the review was made on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Before {
    pub path: String,
    /// Its buffer, when it was open.
    pub buffer: Option<u64>,
    /// `None` without a file.
    pub text: Option<String>,
}

impl Before {
    pub(crate) fn new(path: &str, current: &Current) -> Self {
        let (text, buffer) = match current {
            Current::Text { text, buffer } => (Some(text.clone()), buffer.map(|(id, _)| id)),
            Current::Missing | Current::Unreadable => (None, None),
        };
        Self {
            path: path.to_owned(),
            buffer,
            text,
        }
    }
}

/// What one turn's review holds, built file by file.
#[derive(Clone, Debug, Default)]
pub(crate) struct Review {
    /// `review/propose` file changes.
    pub proposed: Vec<Value>,
    /// Their paths from the repository root.
    pub proposed_paths: BTreeSet<String>,
    /// Those that the review deletes.
    pub deletions: BTreeSet<String>,
    /// The user's copies they were made on. Some may not be proposed.
    pub befores: Vec<Before>,
    /// Dual-edited Rust symbols per proposed path.
    pub both_sides: BTreeMap<String, Vec<MarkedSymbol>>,
    /// Paths and why they stay on the agent's branch.
    pub held: Vec<(String, String)>,
    /// Paths with nothing left to propose or merge, and why.
    pub gone: Vec<(String, String)>,
    /// Nothing is proposed now, but an open review may change that when it
    /// ends.
    pub waits: bool,
    /// The files that start from the chat's pull request and not from the
    /// user's copy.
    pub from_pull: BTreeSet<String>,
    /// Those that start from the user's newest code again, because the chat's
    /// pull request didn't fit it.
    pub solves: Vec<String>,
    /// Why the daemon could not join the files that need it.
    pub join_failed: Option<String>,
    bytes: usize,
}

impl Review {
    /// Classifies a written file `change` against `current` with a single
    /// SHA-256 hash: adds clean changes directly to the review, holds
    /// unreadable/missing-text files, and returns diverged files for
    /// `review/join`.
    pub(crate) fn classify_change(
        &mut self,
        root: &Path,
        change: Change,
        current: Current,
    ) -> Option<(Change, Current)> {
        if change.text.is_none() {
            self.hold(change.path, "left out");
            return None;
        }
        if matches!(current, Current::Unreadable) {
            self.befores.push(Before::new(&change.path, &current));
            self.hold(change.path, "changed on both sides");
            return None;
        }
        let unchanged = match (change.base_sha256.as_deref(), &current) {
            (None, Current::Missing) => true,
            (Some(base), Current::Text { text, .. }) => text_sha256(text) == base,
            _ => false,
        };
        if !unchanged {
            return Some((change, current));
        }
        let new_text = change.text?;
        self.befores.push(Before::new(&change.path, &current));
        let (old, buffer) = match current {
            Current::Missing => (String::new(), None),
            Current::Text { text, buffer } => (text, buffer),
            Current::Unreadable => return None,
        };
        self.push_proposal(root, change.path, &old, buffer, &new_text, Vec::new());
        None
    }

    /// Whether the user's `current` copy of `path` is `text`, so there is
    /// nothing to propose. A file they don't have is not: it may be empty.
    pub fn has_already(&mut self, path: &str, current: &Current, text: &str) -> bool {
        let same = matches!(current, Current::Text { text: old, .. } if old == text);
        if same {
            let there = self.from_pull.contains(path);
            let why = if there { SAME_THERE } else { SAME };
            self.gone.push((path.to_owned(), why.to_owned()));
        }
        same
    }

    /// Adds the daemon's `review/join` result for one diverged file.
    pub fn add_joined(
        &mut self,
        root: &Path,
        path: String,
        current: Current,
        result: JoinFileResult,
    ) {
        match result.outcome.as_str() {
            "joined" => {
                let Some(text) = result.text else {
                    self.hold(path, "changed on both sides");
                    return;
                };
                if self.has_already(&path, &current, &text) {
                    return;
                }
                self.befores.push(Before::new(&path, &current));
                let (old, buffer) = match current {
                    Current::Text { text: old, buffer } => (old, buffer),
                    Current::Missing => (String::new(), None),
                    Current::Unreadable => {
                        self.hold(path, "changed on both sides");
                        return;
                    }
                };
                self.push_proposal(root, path, &old, buffer, &text, result.both_sides);
            }
            "held" => {
                let why = result.detail.as_deref().unwrap_or("changed on both sides");
                self.hold(path, why);
            }
            _ => self.hold(path, "changed on both sides"),
        }
    }

    fn push_proposal(
        &mut self,
        root: &Path,
        path: String,
        old: &str,
        buffer: Option<(u64, u64)>,
        new: &str,
        both_sides: Vec<MarkedSymbol>,
    ) {
        let proposal = if self.from_pull.contains(&path) {
            let created = self
                .befores
                .last()
                .is_some_and(|before| before.text.is_none());
            on_pull(root, &path, (!created).then_some(old), new)
        } else {
            proposal(root, &path, old, buffer, new)
        };
        if self.push(path.clone(), proposal) && !both_sides.is_empty() {
            self.both_sides.insert(path, both_sides);
        }
    }

    /// Proposes `proposal` for `path`, or holds it when the review is full.
    /// Returns whether it is proposed.
    pub(crate) fn push(&mut self, path: String, proposal: Value) -> bool {
        let size = json_byte_len(&proposal);
        if self.bytes + size > PROPOSE_BUDGET_BYTES {
            self.hold(path, "the review is full");
            return false;
        }
        self.bytes += size;
        self.proposed.push(proposal);
        self.proposed_paths.insert(path);
        true
    }

    /// Adds the files the daemon left out.
    pub fn left_out(&mut self, left_out: Vec<LeftOut>) {
        for LeftOut { path, reason } in left_out {
            let why = match reason.as_str() {
                "binary" => "binary",
                "too_large" => "too large to review",
                "review_full" => "the review is full",
                "replaced" => "now a link or a submodule",
                "permissions" => "only its permissions changed",
                _ => "left out",
            };
            self.hold(path, why);
        }
    }

    pub(crate) fn hold(&mut self, path: String, why: &str) {
        self.held.push((path, why.to_owned()));
    }

    /// The held files for `branch` and any dual-edited symbols, or `None` when
    /// every change is cleanly proposed.
    pub fn summary(&self, branch: &str, skipped: &Skipped) -> Option<String> {
        let mut sections = Vec::new();
        if !self.solves.is_empty() {
            let files = self.solves.join(", ");
            sections.push(format!("{SOLVES} {files}"));
        }
        if !self.held.is_empty() || skipped.total() > 0 {
            let mut text = format!(
                "Not in the review. Copy them by hand from {}:",
                worktree(branch)
            );
            for (path, why) in &self.held {
                let _ = write!(text, "\n- {path}: {why}");
            }
            if skipped.total() > 0 {
                let _ = write!(
                    text,
                    "\n- {} entries git does not review here (symlinks, submodules, unsafe paths)",
                    skipped.total()
                );
            }
            sections.push(text);
        }
        if !self.both_sides.is_empty() {
            let mut text = "Edited on both sides (review carefully):".to_owned();
            for (path, symbols) in &self.both_sides {
                for sym in symbols {
                    let _ = write!(text, "\n- {path}: {} {}", sym.kind, sym.qualname);
                }
            }
            sections.push(text);
        }
        if sections.is_empty() {
            None
        } else {
            Some(sections.join("\n\n"))
        }
    }
}

/// One `review/propose` change: the whole of `old` becomes `new`.
fn proposal(root: &Path, path: &str, old: &str, buffer: Option<(u64, u64)>, new: &str) -> Value {
    let end = end_of(old);
    let edits = json!([{
        "start": Position { line: 0, col: 0 },
        "end": end,
        "text": new,
    }]);
    match buffer {
        Some((buffer, version)) => json!({ "buffer": buffer, "version": version, "edits": edits }),
        None => json!({ "path": root.join(path), "edits": edits }),
    }
}

/// The same for a file that starts from `old`, as the chat's pull request has
/// it, or from no file, whatever the user has there.
fn on_pull(root: &Path, path: &str, old: Option<&str>, new: &str) -> Value {
    let mut change = proposal(root, path, old.unwrap_or_default(), None, new);
    change["base"] = base(old);
    change
}

/// `base` of a file in `review/propose`.
pub(crate) fn base(text: Option<&str>) -> Value {
    text.map_or_else(|| json!({}), |text| json!({ "text": text }))
}

/// How a text for the user names the worktree of `branch`: what stays there
/// is in the harness's own Git repository, so no `git merge` reaches it.
pub(crate) fn worktree(branch: &str) -> String {
    let id = branch.strip_prefix(BRANCH_PREFIX).unwrap_or(branch);
    format!("the worktree (`:harness open {id}`)")
}

/// Counts serialized bytes written by `serde_json::to_writer` without
/// allocating an intermediate JSON `String`.
#[derive(Default)]
struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Exact compact JSON byte length of `value` without allocating a `String`.
pub(crate) fn json_byte_len(value: &Value) -> usize {
    let mut counter = ByteCounter::default();
    if serde_json::to_writer(&mut counter, value).is_err() {
        return usize::MAX;
    }
    counter.0
}

/// The position just past the last character of `text`; `col` counts chars.
pub(crate) fn end_of(text: &str) -> Position {
    let line = text.matches('\n').count();
    let last = text.rfind('\n').map_or(text, |at| &text[at + 1..]);
    Position {
        line,
        col: last.chars().count(),
    }
}
