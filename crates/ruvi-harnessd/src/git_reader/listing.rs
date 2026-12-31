//! Parsers for the NUL-delimited output of `ls-tree -r -z` and
//! `diff-tree -r -z --raw`.
//!
//! Tree contents are written by whoever made the commits, so every entry is
//! checked: ids must be full hex, paths UTF-8 and relative without `.`, `..`,
//! `.git` or empty components. Only regular files are kept; symlinks,
//! submodules and anything unexpected are counted and skipped.

use super::object_id::ObjectId;

/// Mode of a regular file in a tree.
const MODE_FILE: &[u8] = b"100644";
/// Mode of an executable file in a tree.
const MODE_EXECUTABLE: &[u8] = b"100755";
/// Mode of a symbolic link (skipped: its target is not source).
const MODE_SYMLINK: &[u8] = b"120000";
/// Mode of a submodule commit (skipped: its objects live elsewhere).
const MODE_GITLINK: &[u8] = b"160000";
/// Mode of a side that does not exist in a raw diff.
const MODE_ABSENT: &[u8] = b"000000";
/// Object type of a file in `ls-tree` output.
const TYPE_BLOB: &[u8] = b"blob";
/// Longest accepted path, in bytes (Linux `PATH_MAX`).
pub const MAX_PATH_BYTES: usize = 4096;
/// Path component that names a git directory, refused in any case.
const GIT_DIR_NAME: &str = ".git";
/// Separates path components in a tree.
const PATH_SEPARATOR: char = '/';
/// Starts each raw diff record.
const RAW_DIFF_MARKER: u8 = b':';

/// One regular file of a tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeFile {
    /// Path from the root of the tree.
    pub path: String,
    /// Its blob.
    pub blob: ObjectId,
    /// Whether the file is executable.
    pub executable: bool,
}

/// Entries that were left out, by reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Symbolic links.
    pub symlinks: usize,
    /// Submodules.
    pub submodules: usize,
    /// Paths that are not UTF-8, too long, or contain `.`, `..`, `.git` or
    /// empty components.
    pub unsafe_paths: usize,
    /// Any other mode or type.
    pub other: usize,
}

/// The regular files of a tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeListing {
    /// Files, in git's order.
    pub files: Vec<TreeFile>,
    /// What was left out.
    pub skipped: Skipped,
}

/// One path that differs between two trees. A side is `None` when no regular
/// file is there (absent, a symlink or a submodule).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeChange {
    /// Path from the root of the trees.
    pub path: String,
    /// The blob in the old tree.
    pub old: Option<ObjectId>,
    /// The blob in the new tree.
    pub new: Option<ObjectId>,
    /// Whether the path has something else in the new tree, such as a
    /// symlink: the old file is gone, but not deleted.
    pub replaced: bool,
}

/// The changed regular files between two trees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeDiff {
    /// Changes, in git's order.
    pub changes: Vec<TreeChange>,
    /// What was left out.
    pub skipped: Skipped,
}

/// Git printed something that is not the expected format.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unexpected git output: {0}")]
pub struct MalformedOutput(pub &'static str);

/// What kind of entry a tree mode names.
enum EntryKind {
    File { executable: bool },
    Absent,
    Skip(fn(&mut Skipped)),
}

fn entry_kind(mode: &[u8]) -> EntryKind {
    match mode {
        MODE_FILE => EntryKind::File { executable: false },
        MODE_EXECUTABLE => EntryKind::File { executable: true },
        MODE_ABSENT => EntryKind::Absent,
        MODE_SYMLINK => EntryKind::Skip(|s| s.symlinks += 1),
        MODE_GITLINK => EntryKind::Skip(|s| s.submodules += 1),
        _ => EntryKind::Skip(|s| s.other += 1),
    }
}

/// Parses `ls-tree -r -z` output: `<mode> <type> <id>\t<path>\0` records.
pub fn parse_ls_tree(output: &[u8]) -> Result<TreeListing, MalformedOutput> {
    let mut listing = TreeListing::default();
    for record in records(output) {
        let (header, path) = split_once(record, b'\t').ok_or(MalformedOutput("ls-tree record"))?;
        let mut fields = header.split(|&b| b == b' ');
        let (Some(mode), Some(kind), Some(id), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(MalformedOutput("ls-tree header"));
        };
        let blob = ObjectId::from_bytes(id).map_err(|_| MalformedOutput("ls-tree id"))?;
        let EntryKind::File { executable } = entry_kind(mode) else {
            skip_entry(mode, &mut listing.skipped);
            continue;
        };
        if kind != TYPE_BLOB {
            listing.skipped.other += 1;
            continue;
        }
        match safe_path(path) {
            Some(path) => listing.files.push(TreeFile {
                path,
                blob,
                executable,
            }),
            None => listing.skipped.unsafe_paths += 1,
        }
    }
    Ok(listing)
}

/// Parses `diff-tree -r -z --raw --no-renames --no-abbrev` output:
/// `:<old mode> <new mode> <old id> <new id> <status>\0<path>\0` records.
pub fn parse_diff_tree(output: &[u8]) -> Result<TreeDiff, MalformedOutput> {
    let mut diff = TreeDiff::default();
    let mut records = records(output);
    while let Some(header) = records.next() {
        parse_change(header, &mut records, &mut diff)?;
    }
    Ok(diff)
}

/// Parses the same output with `--stdin`: a `<commit>\0` record before the
/// changes of each commit.
pub fn parse_history(output: &[u8]) -> Result<Vec<TreeDiff>, MalformedOutput> {
    let mut commits: Vec<TreeDiff> = Vec::new();
    let mut records = records(output);
    while let Some(record) = records.next() {
        if record.starts_with(&[RAW_DIFF_MARKER]) {
            let diff = commits.last_mut();
            let diff = diff.ok_or(MalformedOutput("diff-tree commit"))?;
            parse_change(record, &mut records, diff)?;
        } else {
            ObjectId::from_bytes(record).map_err(|_| MalformedOutput("diff-tree commit"))?;
            commits.push(TreeDiff::default());
        }
    }
    Ok(commits)
}

/// One commit: the first line of its message, and the files it changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitledCommit {
    /// The first line of the message, as its author wrote it.
    pub title: String,
    /// The files, in git's order. Those with an unsafe path are left out.
    pub paths: Vec<String>,
}

/// Starts a record with the title of a commit. No path that is kept has it.
pub(super) const TITLE_MARKER: u8 = 0x01;

/// Parses `log -z --name-only` output with [`TITLE_MARKER`] before each
/// title: the title, then a record for each path.
pub fn parse_titles(output: &[u8]) -> Result<Vec<TitledCommit>, MalformedOutput> {
    let mut commits: Vec<TitledCommit> = Vec::new();
    for record in records(output) {
        // The first path of a commit starts on a line of its own.
        let record = record.strip_prefix(b"\n").unwrap_or(record);
        if let Some(title) = record.strip_prefix(&[TITLE_MARKER]) {
            commits.push(TitledCommit {
                title: String::from_utf8_lossy(title).into_owned(),
                paths: Vec::new(),
            });
        } else if let Some(path) = safe_path(record) {
            let commit = commits.last_mut().ok_or(MalformedOutput("log title"))?;
            commit.paths.push(path);
        }
    }
    Ok(commits)
}

/// Adds to `diff` the change that `header` starts, whose path is next in
/// `records`.
fn parse_change<'a>(
    header: &[u8],
    records: &mut impl Iterator<Item = &'a [u8]>,
    diff: &mut TreeDiff,
) -> Result<(), MalformedOutput> {
    let header = header
        .strip_prefix(&[RAW_DIFF_MARKER])
        .ok_or(MalformedOutput("diff-tree header"))?;
    let fields: Vec<&[u8]> = header.split(|&b| b == b' ').collect();
    let [old_mode, new_mode, old_id, new_id, _status] = fields[..] else {
        return Err(MalformedOutput("diff-tree fields"));
    };
    let path = records.next().ok_or(MalformedOutput("diff-tree path"))?;
    let old = diff_side(old_mode, old_id, &mut diff.skipped)?;
    let new = diff_side(new_mode, new_id, &mut diff.skipped)?;
    if old.is_none() && new.is_none() {
        return Ok(());
    }
    match safe_path(path) {
        Some(path) => diff.changes.push(TreeChange {
            path,
            old,
            new,
            replaced: new.is_none() && new_mode != MODE_ABSENT,
        }),
        None => diff.skipped.unsafe_paths += 1,
    }
    Ok(())
}

fn diff_side(
    mode: &[u8],
    id: &[u8],
    skipped: &mut Skipped,
) -> Result<Option<ObjectId>, MalformedOutput> {
    let id = ObjectId::from_bytes(id).map_err(|_| MalformedOutput("diff-tree id"))?;
    match entry_kind(mode) {
        EntryKind::File { .. } => Ok(Some(id)),
        EntryKind::Absent => Ok(None),
        EntryKind::Skip(count) => {
            count(skipped);
            Ok(None)
        }
    }
}

fn skip_entry(mode: &[u8], skipped: &mut Skipped) {
    if let EntryKind::Skip(count) = entry_kind(mode) {
        count(skipped);
    } else {
        skipped.other += 1;
    }
}

/// NUL-terminated records; a missing final terminator still ends a record.
fn records(output: &[u8]) -> impl Iterator<Item = &[u8]> {
    let output = output.strip_suffix(&[0]).unwrap_or(output);
    output
        .split(|&b| b == 0)
        .filter(|record| !output.is_empty() || !record.is_empty())
}

fn split_once(bytes: &[u8], separator: u8) -> Option<(&[u8], &[u8])> {
    let at = bytes.iter().position(|&b| b == separator)?;
    Some((&bytes[..at], &bytes[at + 1..]))
}

/// The path as text, when it is UTF-8, not too long, and every component is
/// an ordinary name.
fn safe_path(path: &[u8]) -> Option<String> {
    if path.len() > MAX_PATH_BYTES {
        return None;
    }
    let path = std::str::from_utf8(path).ok()?;
    let ordinary = |part: &str| {
        !part.is_empty() && part != "." && part != ".." && !part.eq_ignore_ascii_case(GIT_DIR_NAME)
    };
    path.split(PATH_SEPARATOR)
        .all(ordinary)
        .then(|| path.to_owned())
}

#[cfg(test)]
#[path = "listing_tests.rs"]
mod tests;
