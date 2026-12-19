//! Reads `git status --porcelain=v2 --branch -z --untracked-files=all`.
//!
//! The text comes from a git run in the agent's worktree, so it is
//! untrusted: a path that is absolute, empty or climbs with `..` is refused
//! rather than read, and the number of changes is capped.

/// The arguments of the status run, after `git`.
pub const STATUS_ARGS: &[&str] = &[
    "status",
    "--porcelain=v2",
    "--branch",
    "-z",
    "--untracked-files=all",
];

/// Most changed paths one report considers; past it, the worktree is
/// [`WorktreeStatus::truncated`].
pub const MAX_CHANGED_PATHS: usize = 4096;

/// Header entry naming the commit `HEAD` points to.
const BRANCH_OID_PREFIX: &str = "# branch.oid ";
/// Entry of an ordinary change: `1 XY sub mH mI mW hH hI path`.
const ORDINARY_PREFIX: &str = "1 ";
/// Entry of a rename or copy: `2 XY sub mH mI mW hH hI Xscore path`, then
/// the original path as its own NUL-terminated entry.
const RENAMED_PREFIX: &str = "2 ";
/// Entry of an unmerged path: `u XY sub m1 m2 m3 mW h1 h2 h3 path`.
const UNMERGED_PREFIX: &str = "u ";
/// Entry of an untracked path: `? path`.
const UNTRACKED_PREFIX: &str = "? ";
/// Space-separated fields of each entry kind, the path being the last.
const ORDINARY_FIELDS: usize = 9;
const RENAMED_FIELDS: usize = 10;
const UNMERGED_FIELDS: usize = 11;
/// Index of the worktree mode field in ordinary and renamed entries.
const WORKTREE_MODE_FIELD: usize = 5;
/// Index of the worktree mode field in unmerged entries.
const UNMERGED_WORKTREE_MODE_FIELD: usize = 6;
/// Separates path segments in git's output.
const PATH_SEPARATOR: char = '/';
/// Segments a safe path never has.
const CURRENT_DIR: &str = ".";
const PARENT_DIR: &str = "..";
/// Worktree mode of a path deleted in the worktree.
const DELETED_MODE: &str = "000000";

/// One changed path of the worktree, relative to its root.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Change {
    /// Path as git wrote it, `/`-separated.
    pub path: String,
    /// The path no longer exists in the worktree.
    pub deleted: bool,
}

/// What the status run said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeStatus {
    /// The commit `HEAD` points to; `None` before the first commit.
    pub head: Option<String>,
    /// Changed and untracked paths, sorted, at most [`MAX_CHANGED_PATHS`].
    pub changes: Vec<Change>,
    /// Entries git wrote that were refused: unsafe paths or unknown kinds.
    pub refused: usize,
    /// More than [`MAX_CHANGED_PATHS`] paths changed; the rest are left out.
    pub truncated: bool,
}

/// Reads the NUL-separated output of a [`STATUS_ARGS`] run.
#[must_use]
pub fn parse_status(stdout: &str) -> WorktreeStatus {
    let mut status = WorktreeStatus::default();
    let mut entries = stdout.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        if let Some(oid) = entry.strip_prefix(BRANCH_OID_PREFIX) {
            status.head = is_object_id(oid).then(|| oid.to_owned());
            continue;
        }
        if entry.starts_with('#') {
            continue;
        }
        if entry.starts_with(RENAMED_PREFIX) {
            // The original path follows as its own entry; it is not in the
            // worktree any more, but it changed, so it counts as deleted.
            let original = entries.next();
            push(
                &mut status,
                change(entry, RENAMED_FIELDS, WORKTREE_MODE_FIELD),
            );
            push(&mut status, original.map(|path| deleted(path)));
            continue;
        }
        let parsed = if entry.starts_with(ORDINARY_PREFIX) {
            change(entry, ORDINARY_FIELDS, WORKTREE_MODE_FIELD)
        } else if entry.starts_with(UNMERGED_PREFIX) {
            change(entry, UNMERGED_FIELDS, UNMERGED_WORKTREE_MODE_FIELD)
        } else {
            entry.strip_prefix(UNTRACKED_PREFIX).map(|path| Change {
                path: path.to_owned(),
                deleted: false,
            })
        };
        push(&mut status, parsed);
    }
    status.changes.sort();
    status.changes.dedup_by(|a, b| a.path == b.path);
    status
}

/// Whether `path` is a plain relative path inside the worktree: not empty,
/// not absolute, no empty, `.` or `..` segment.
#[must_use]
pub fn is_safe_relative(path: &str) -> bool {
    !path.is_empty()
        && path
            .split(PATH_SEPARATOR)
            .all(|segment| !matches!(segment, "" | CURRENT_DIR | PARENT_DIR))
}

fn push(status: &mut WorktreeStatus, change: Option<Change>) {
    match change {
        Some(change) if is_safe_relative(&change.path) => {
            if status.changes.len() < MAX_CHANGED_PATHS {
                status.changes.push(change);
            } else {
                status.truncated = true;
            }
        }
        _ => status.refused += 1,
    }
}

/// The path and worktree mode of an entry with `fields` space-separated
/// fields, the path last (it may itself contain spaces).
fn change(entry: &str, fields: usize, mode_field: usize) -> Option<Change> {
    let parts: Vec<&str> = entry.splitn(fields, ' ').collect();
    if parts.len() != fields {
        return None;
    }
    Some(Change {
        path: parts[fields - 1].to_owned(),
        deleted: parts[mode_field] == DELETED_MODE,
    })
}

fn deleted(path: &str) -> Change {
    Change {
        path: path.to_owned(),
        deleted: true,
    }
}

/// A full hexadecimal SHA-1 or SHA-256 object id.
fn is_object_id(text: &str) -> bool {
    const SHA1_HEX_LEN: usize = 40;
    const SHA256_HEX_LEN: usize = 64;
    matches!(text.len(), SHA1_HEX_LEN | SHA256_HEX_LEN)
        && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}
