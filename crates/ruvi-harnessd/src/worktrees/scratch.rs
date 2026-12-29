//! Scratch worktrees for test proofs (`docs/test-proofs-design.md` §4): a
//! detached checkout under the daemon's data directory, never an agent's
//! worktree, reused between reviews so cargo can build incrementally.
//!
//! Every file is written by git itself (`checkout`, `rm`), never by the
//! daemon, so a symlink in a tree cannot make the daemon write elsewhere.

use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use super::changes::has_nested_files;
use super::closed::errors;
use super::records::Checkout;
use super::{AgentGit, WorktreeError, WorktreeStore};
use crate::git::Git;

/// Git's global option that turns off pathspec magic and globs, so a path
/// from a tree is only ever that path.
const LITERAL_PATHSPECS: &str = "--literal-pathspecs";
/// Git's index mode of a file that is not executable.
const REGULAR_FILE_MODE: &str = "100644";
/// Added to a scratch worktree's path to name its [`AgentGit`].
const SCRATCH_GIT_SUFFIX: &str = "-git";
/// The branch a sandboxed scratch worktree sees.
const SCRATCH_BRANCH: &str = "scratch";

/// Paths a scratch checkout takes from another commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overlay<'a> {
    /// The commit the paths come from.
    pub from: &'a str,
    /// Paths that exist in `from`: checked out from it.
    pub take: &'a [String],
    /// Paths absent from `from`: removed.
    pub remove: &'a [String],
}

/// The git directory a sandbox sees for the scratch worktree at `dir`.
#[must_use]
pub fn scratch_git(dir: &Path) -> AgentGit {
    let mut root = dir.as_os_str().to_owned();
    root.push(SCRATCH_GIT_SUFFIX);
    AgentGit::new(PathBuf::from(root))
}

impl WorktreeStore {
    /// Makes `dir` a detached checkout of `commit` with exactly its files
    /// (untracked and ignored files removed), then applies `overlay`,
    /// and brings its [`scratch_git`] to `commit`.
    /// Creates the worktree the first time; later calls reuse it.
    ///
    /// # Errors
    /// When git fails.
    pub fn prepare_scratch(
        &self,
        dir: &Path,
        commit: &str,
        overlay: Option<&Overlay<'_>>,
    ) -> Result<(), WorktreeError> {
        // One that can't be brought back, such as after a test closed a
        // directory in it, is made again.
        let git = match self.reset_scratch(dir, commit) {
            Some(git) => git,
            None => self.make_scratch(dir, commit)?,
        };
        if let Some(overlay) = overlay {
            if !overlay.take.is_empty() {
                let mut args = vec![LITERAL_PATHSPECS, "checkout", "--quiet", overlay.from, "--"];
                args.extend(overlay.take.iter().map(String::as_str));
                git.run(&args)?;
            }
            if !overlay.remove.is_empty() {
                let mut args = vec![
                    LITERAL_PATHSPECS,
                    "rm",
                    "-q",
                    "-f",
                    "--ignore-unmatch",
                    "--",
                ];
                args.extend(overlay.remove.iter().map(String::as_str));
                git.run(&args)?;
            }
        }
        self.sync_agent_git(dir, SCRATCH_BRANCH, &scratch_git(dir))
    }

    /// The Git of the scratch worktree at `dir`, brought back to the files of
    /// `commit`.
    fn reset_scratch(&self, dir: &Path, commit: &str) -> Option<Git> {
        let git = self.git_of(&self.whole_record_of(dir)?, dir).ok()?;
        let checkout: &[&str] = &["checkout", "--quiet", "--force", "--detach", commit];
        for args in [checkout, &["clean", "-ffdxq"]] {
            let (_, said) = git.run_with_warnings(args).ok()?;
            if errors(&said).next().is_some() {
                return None;
            }
        }
        // Git leaves these alone.
        let nested = has_nested_files(&git, dir).ok()?;
        (!nested).then_some(git)
    }

    fn make_scratch(&self, dir: &Path, commit: &str) -> Result<Git, WorktreeError> {
        self.delete_scratch(dir)?;
        if let Some(parent) = dir.parent() {
            ensure_private_dir(parent)?;
        }
        self.add_worktree(dir, Checkout::Detached(commit), || Ok(()))?;
        self.git_at(dir)
    }

    /// Puts a file at `path` of the scratch worktree at `dir`, or replaces it, with
    /// `text`. Git writes it, from a copy the daemon puts at `staging`, so
    /// a link left in the worktree is replaced and never followed.
    ///
    /// # Errors
    /// When git or writing `staging` fails.
    pub fn write_scratch(
        &self,
        dir: &Path,
        path: &str,
        text: &str,
        staging: &Path,
    ) -> Result<(), WorktreeError> {
        let git = self.git_at(dir)?;
        std::fs::write(staging, text)?;
        let source = staging.to_string_lossy();
        let blob = git.run(&["hash-object", "-w", "--no-filters", "--", &source])?;
        let entry = format!("{REGULAR_FILE_MODE},{blob},{path}");
        git.run(&["update-index", "--add", "--replace", "--cacheinfo", &entry])?;
        git.run(&["checkout-index", "--force", "--", path])?;
        Ok(())
    }

    /// Removes the scratch worktree at `dir` and git's record of it, also when
    /// only one of them is left.
    ///
    /// # Errors
    /// When the file system fails.
    pub fn remove_scratch(&self, dir: &Path) -> Result<(), WorktreeError> {
        scratch_git(dir).remove()?;
        self.delete_scratch(dir)
    }
}
