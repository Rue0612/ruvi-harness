//! Commits of an agent's work, made by the daemon.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::time::Duration;

use super::{AgentWorktree, DOT_GIT, Identity, WorktreeError, WorktreeStore, changes, closed};
use crate::file_lock::FileLock;
use crate::git::{Git, GitError};

/// File in a worktree's git directory while a merge is not finished.
pub(super) const MERGE_FILE: &str = "MERGE_HEAD";
const MERGING: &str =
    "a merge is not finished in the agent's worktree: finish it there or use `git merge --abort`";
const NO_MESSAGE: &str = "a checkpoint needs a message";
/// Longest a checkpoint waits for another one of the same agent.
const LONGEST_CHECKPOINT: Duration = Duration::from_secs(30);
/// Start of the mode of what is a file or a link, not a repository.
const FILE_MODES: &[&[u8]] = &[b"100", b"120"];
/// How many ids git is asked for at once. It answers while it reads, and more
/// than a pipe holds would make both wait.
const IDS_AT_ONCE: usize = 500;
/// How git's line about an object it does not have ends.
const MISSING: &str = " missing";
/// Paths come as they are, one after the other with a zero between them.
const PATHS_FROM_INPUT: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];
const LITERAL_PATHSPECS: &str = "--literal-pathspecs";

type Paths = BTreeSet<Vec<u8>>;

impl WorktreeStore {
    /// Commits everything in the worktree `id` (new, changed and deleted
    /// files) to its branch as `identity`. Answers the short id of the new
    /// commit, or `None` when there was nothing to commit.
    pub fn checkpoint(
        &self,
        id: &str,
        message: &str,
        identity: &Identity,
    ) -> Result<Option<String>, WorktreeError> {
        if message.trim().is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, NO_MESSAGE).into());
        }
        let worktree = self.get(id)?;
        let git = self.worktree_git(&worktree)?;
        // One at a time, in any process: another one can add a repository
        // inside the worktree, which this one would then look into.
        let record = self.git_dir_of(&worktree)?;
        let _only = FileLock::wait(File::open(&record)?, LONGEST_CHECKPOINT)
            .map_err(|err| io::Error::other(format!("another checkpoint of `{id}`: {err}")))?;
        // It has two parents, which only Git's own commit brings together.
        if record.join(MERGE_FILE).exists() {
            return Err(io::Error::other(MERGING).into());
        }
        let old = git.run(&["rev-parse", "HEAD"])?;
        // It can be one made by hand.
        self.keep(&worktree.branch, &old)?;
        if !changes::changes(&git, &worktree.path)?.dirty {
            return Ok(None);
        }
        let commit = || self.commit_all(&worktree, &git, &old, message, identity);
        let new = match commit() {
            Err(err @ WorktreeError::Git(GitError::Failed { .. })) => {
                if !mend_index(&git, &worktree.path, &old)? {
                    return Err(err);
                }
                commit()?
            }
            made => made?,
        };
        let Some(new) = new else {
            return Ok(None);
        };
        let reason = format!("commit: {message}");
        let update = ["update-ref", "-m", &reason, "HEAD", &new, &old];
        git.run_with_env(&update, &identity.env())?;
        Ok(Some(git.run(&["rev-parse", "--short", &new])?))
    }

    /// Commits all files of `worktree` on top of `old`, on no branch yet, and
    /// keeps the commit whole. Answers none when they are those of `old`.
    fn commit_all(
        &self,
        worktree: &AgentWorktree,
        git: &Git,
        old: &str,
        message: &str,
        identity: &Identity,
    ) -> Result<Option<String>, WorktreeError> {
        closed::reading_all(&worktree.path, || {
            // Read each time: once `add` took a repository inside the worktree,
            // the next one would look into it.
            let changes = changes::changes(git, &worktree.path)?;
            let mut add = vec!["add", "--all", "--", "."];
            add.extend(changes.excludes.iter().map(String::as_str));
            Ok(git.run_with_warnings(&add)?)
        })?;
        // Not `git commit`: with nothing to commit, it looks into repositories
        // inside the worktree.
        let tree = git.run(&["write-tree"])?;
        if tree == git.run(&["rev-parse", &format!("{old}^{{tree}}")])? {
            return Ok(None);
        }
        let commit = ["commit-tree", "-p", old, "-m", message, &tree];
        let new = git.run_with_env(&commit, &identity.env())?;
        self.keep(&worktree.branch, &new)?;
        Ok(Some(new))
    }
}

/// Makes git read again the files at `root` whose text the index names and
/// nobody has. A checkpoint that was stopped leaves them when only the project
/// had the text, and the project deleted it since. No other file is looked at:
/// that could change how it is saved. Answers whether there was one.
fn mend_index(git: &Git, root: &Path, old: &str) -> Result<bool, WorktreeError> {
    let lost = lost_files(git)?;
    if lost.is_empty() {
        return Ok(false);
    }
    let listed = git.run_raw_bytes(&["ls-tree", "-r", "-z", "--name-only", old])?;
    let in_old: BTreeSet<_> = listed.split(|byte| *byte == 0).collect();
    let (known, new): (Paths, Paths) = lost
        .into_iter()
        .partition(|path| in_old.contains(path.as_slice()));
    // They go back to what they are in `old`, which is here whole. The next
    // `add` sees the change, and what they were tells how lines end.
    let [from, zeros] = PATHS_FROM_INPUT;
    if !known.is_empty() {
        let reset = [LITERAL_PATHSPECS, "reset", "--quiet", from, zeros, old];
        git.run_with_bytes(&reset, &joined(&known))?;
    }
    // The others stay in the index: one that is ignored would not get back in.
    let new: Paths = new.into_iter().filter(|path| is_file(root, path)).collect();
    if !new.is_empty() {
        let add = [LITERAL_PATHSPECS, "add", "--renormalize", from, zeros];
        let new = joined(&new);
        // The agent can have closed one of them.
        closed::reading_all(root, || {
            git.run_with_bytes(&add, &new)?;
            Ok((Vec::new(), String::new()))
        })?;
    }
    Ok(true)
}

/// The files in the index whose text is nowhere.
fn lost_files(git: &Git) -> Result<Paths, WorktreeError> {
    let listed = git.run_raw_bytes(&["ls-files", "--stage", "-z"])?;
    let mut paths: BTreeMap<String, Vec<&[u8]>> = BTreeMap::new();
    for line in listed.split(|byte| *byte == 0) {
        // `<mode> <id> <stage>`, a tab and the path.
        let Some(tab) = line.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let (about, path) = (&line[..tab], &line[tab + 1..]);
        let id = about.split(|byte| *byte == b' ').nth(1);
        if let Some(id) = id
            && FILE_MODES.iter().any(|mode| about.starts_with(mode))
        {
            let id = String::from_utf8_lossy(id).into_owned();
            paths.entry(id).or_default().push(path);
        }
    }
    let ids: Vec<_> = paths.keys().map(String::as_str).collect();
    let mut lost = Paths::new();
    for ids in ids.chunks(IDS_AT_ONCE) {
        let answer = git.run_with_input(&["cat-file", "--batch-check"], &ids.join("\n"))?;
        let missing = answer.lines().filter_map(|line| line.strip_suffix(MISSING));
        for id in missing {
            let named = paths.get(id).into_iter().flatten();
            lost.extend(named.map(|path| path.to_vec()));
        }
    }
    Ok(lost)
}

/// Whether `path` is a file or a link in the worktree at `root` itself: not
/// behind a link, and not in a repository inside it.
fn is_file(root: &Path, path: &[u8]) -> bool {
    let path = Path::new(OsStr::from_bytes(path));
    let inside = path.ancestors().skip(1).filter(|dir| *dir != Path::new(""));
    let mut dirs = inside.map(|dir| root.join(dir));
    dirs.all(|dir| {
        fs::symlink_metadata(&dir).is_ok_and(|found| found.is_dir())
            && fs::symlink_metadata(dir.join(DOT_GIT)).is_err()
    }) && fs::symlink_metadata(root.join(path)).is_ok_and(|found| !found.is_dir())
}

fn joined(paths: &Paths) -> Vec<u8> {
    let paths: Vec<_> = paths.iter().map(Vec::as_slice).collect();
    paths.join(&0)
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
