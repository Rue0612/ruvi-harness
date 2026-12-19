//! Editor diagnostics: what the editor's running language server reports,
//! read through Ruvi's Plugin API `editor/diagnostics` and handed to one
//! agent (`docs/cartography-design.md` §3).
//!
//! The harness starts no language server of its own. The plugin asks the
//! editor for its diagnostics when it sends a prompt; this module turns that
//! answer into a bounded [`Snapshot`] of one agent's worktree and renders it
//! for the agent at 0 LLM tokens.
//!
//! The answer is treated as untrusted input: a language server reports
//! whatever the repository's code makes it say. Entries that do not parse,
//! name no file, or name a file outside the worktree are dropped and
//! counted; messages are capped; every rendered line is cleaned with
//! [`clean_line`]. The editor's other buffers (the user's checkout, files
//! elsewhere) never reach the agent, whose sandbox mounts only its worktree.

use std::cmp::Ordering;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::compact::clean_line;

/// Most diagnostics one [`Snapshot`] keeps; the rest are counted.
pub const MAX_DIAGNOSTICS: usize = 2000;
/// Most diagnostics one rendering shows, errors first; the rest are counted.
pub const MAX_SHOWN_DIAGNOSTICS: usize = 50;
/// Longest message, source or code kept, in characters.
pub const MAX_TEXT_CHARS: usize = 1000;

/// Offset between the editor's 0-based positions and the 1-based ones shown
/// to agents, the convention of compilers and `path:line:col` links.
const DISPLAY_BASE: usize = 1;

/// How serious a diagnostic is, as the Plugin API names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Severity {
    /// An error.
    Error,
    /// A warning.
    Warning,
    /// Information.
    Info,
    /// A hint.
    Hint,
}

impl Severity {
    /// The word shown before a rendered diagnostic.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
        }
    }
}

/// One diagnostic of a file in the worktree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Diagnostic {
    /// File, relative to the worktree, with only normal components.
    pub path: PathBuf,
    /// 0-based start line.
    pub line: usize,
    /// 0-based start column, in characters.
    pub col: usize,
    /// 0-based end line.
    pub end_line: usize,
    /// 0-based end column, in characters.
    pub end_col: usize,
    /// Severity.
    pub severity: Severity,
    /// Reporting tool, such as `rustc` or `clippy`.
    pub source: Option<String>,
    /// Diagnostic code, such as `E0308`.
    pub code: Option<String>,
    /// The message, at most [`MAX_TEXT_CHARS`] characters.
    pub message: String,
}

/// The editor's diagnostics for one worktree at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Kept diagnostics, errors first, then by path and position.
    pub diagnostics: Vec<Diagnostic>,
    /// Entries left out: unreadable, without a file, or past
    /// [`MAX_DIAGNOSTICS`]. Files outside the worktree are not counted.
    pub dropped: usize,
}

/// One entry of the `editor/diagnostics` answer, as the Plugin API sends it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDiagnostic {
    path: Option<PathBuf>,
    line: usize,
    col: usize,
    end_line: usize,
    end_col: usize,
    severity: Severity,
    source: Option<String>,
    code: Option<String>,
    message: String,
}

/// What became of one raw entry.
enum Kept {
    In(Diagnostic),
    Outside,
    Bad,
}

impl Snapshot {
    /// Builds the snapshot of `worktree` from the `diagnostics` array of an
    /// `editor/diagnostics` answer. Anything but an array gives an empty
    /// snapshot. `worktree` should be absolute; an entry counts as inside it
    /// when its absolute, `..`-free path starts with `worktree` or with one
    /// of `aliases` (such as the worktree's canonical path).
    #[must_use]
    pub fn from_editor(raw: &Value, worktree: &Path, aliases: &[PathBuf]) -> Self {
        let roots: Vec<&Path> = std::iter::once(worktree)
            .chain(aliases.iter().map(PathBuf::as_path))
            .collect();
        let mut snapshot = Self::default();
        for entry in raw.as_array().map(Vec::as_slice).unwrap_or_default() {
            match keep(entry, &roots) {
                Kept::In(d) if snapshot.diagnostics.len() < MAX_DIAGNOSTICS => {
                    snapshot.diagnostics.push(d);
                }
                Kept::In(_) | Kept::Bad => snapshot.dropped += 1,
                Kept::Outside => {}
            }
        }
        snapshot.diagnostics.sort_by(order);
        snapshot.diagnostics.dedup();
        snapshot
    }

    /// How many diagnostics are of files under `prefix` (all when `None`).
    #[must_use]
    pub fn count(&self, prefix: Option<&Path>) -> usize {
        self.under(prefix).count()
    }

    /// Renders the diagnostics of files under `prefix` (all when `None`): a
    /// status line, then one `path:line:col` line per diagnostic, errors
    /// first, at most `limit` (callers pass [`MAX_SHOWN_DIAGNOSTICS`] for
    /// the compact answer, `usize::MAX` for the full one).
    #[must_use]
    pub fn render(&self, prefix: Option<&Path>, limit: usize) -> String {
        let shown: Vec<&Diagnostic> = self.under(prefix).collect();
        let count = |severity| shown.iter().filter(|d| d.severity == severity).count();
        let others = shown.len() - count(Severity::Error) - count(Severity::Warning);
        let mut lines = vec![format!(
            "editor diagnostics: {}, {}, {} other",
            plural(count(Severity::Error), "error", "errors"),
            plural(count(Severity::Warning), "warning", "warnings"),
            others,
        )];
        lines.extend(shown.iter().take(limit).map(|d| render_diagnostic(d)));
        let hidden = shown.len().saturating_sub(limit);
        if hidden > 0 {
            lines.push(format!(
                "{} not shown",
                plural(hidden, "more diagnostic", "more diagnostics")
            ));
        }
        if self.dropped > 0 {
            lines.push(format!(
                "{} from the editor left out",
                plural(self.dropped, "entry", "entries")
            ));
        }
        lines.join("\n")
    }

    fn under<'a>(&'a self, prefix: Option<&'a Path>) -> impl Iterator<Item = &'a Diagnostic> {
        self.diagnostics
            .iter()
            .filter(move |d| prefix.is_none_or(|p| d.path.starts_with(p)))
    }
}

/// Reads one raw entry and places it relative to the worktree.
fn keep(entry: &Value, roots: &[&Path]) -> Kept {
    let Ok(raw) = RawDiagnostic::deserialize(entry) else {
        return Kept::Bad;
    };
    let Some(path) = raw.path else {
        return Kept::Bad;
    };
    let Some(path) = inside(&path, roots) else {
        return Kept::Outside;
    };
    Kept::In(Diagnostic {
        path,
        line: raw.line,
        col: raw.col,
        end_line: raw.end_line,
        end_col: raw.end_col,
        severity: raw.severity,
        source: raw.source.map(|s| cap(&s)),
        code: raw.code.map(|c| cap(&c)),
        message: cap(&raw.message),
    })
}

/// `path` relative to the first root it is under, if it is absolute, has no
/// `.` or `..` component and names a file below a root.
fn inside(path: &Path, roots: &[&Path]) -> Option<PathBuf> {
    let plain = path.is_absolute()
        && path.components().all(|c| {
            matches!(
                c,
                Component::RootDir | Component::Prefix(_) | Component::Normal(_)
            )
        });
    if !plain {
        return None;
    }
    roots.iter().find_map(|root| {
        path.strip_prefix(root)
            .ok()
            .filter(|rel| rel.components().next().is_some())
            .map(Path::to_path_buf)
    })
}

/// Errors first, then by path and position; the remaining fields only make
/// equal entries neighbours, so `dedup` removes every repeat.
fn order(a: &Diagnostic, b: &Diagnostic) -> Ordering {
    key(a)
        .cmp(&key(b))
        .then_with(|| (&a.message, &a.code, &a.source).cmp(&(&b.message, &b.code, &b.source)))
}

fn key(d: &Diagnostic) -> (Severity, &Path, usize, usize, usize, usize) {
    (d.severity, &d.path, d.line, d.col, d.end_line, d.end_col)
}

fn cap(text: &str) -> String {
    text.chars().take(MAX_TEXT_CHARS).collect()
}

fn render_diagnostic(d: &Diagnostic) -> String {
    let code = d
        .code
        .as_ref()
        .map(|c| format!("[{c}]"))
        .unwrap_or_default();
    let source = d
        .source
        .as_ref()
        .map(|s| format!(" ({s})"))
        .unwrap_or_default();
    clean_line(&format!(
        "{}:{}:{}: {}{code}{source}: {}",
        d.path.display(),
        d.line + DISPLAY_BASE,
        d.col + DISPLAY_BASE,
        d.severity.as_str(),
        d.message,
    ))
}

/// `"1 error"`, `"2 errors"`.
fn plural(n: usize, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}

#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod tests;
