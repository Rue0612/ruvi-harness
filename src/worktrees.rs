//! One git worktree per AI agent (Ruvi decisions 0005 and 0008).
//!
//! Every agent run gets its own worktree and branch, so several agents can
//! change the same project at once without touching each other or the user's
//! checkout. Worktrees live outside the project, under
//! `<plugin data dir>/worktrees/<project key>/<id>`, so the file tree, picker
//! and grep never see them. Branches are `ruvi/agent/<id>`, where `<id>` is
//! `<agent>-<n>`.
//!
//! Git itself is the source of truth: [`WorktreeStore::list`] reads
//! `git worktree list --porcelain` and keeps the entries on an agent branch.
//! Nothing else is stored on disk.
//!
//! The plugin, not the agent, makes the commits on an agent's branch
//! ([`WorktreeStore::checkpoint`]): agents see the repository read-only.
//!
//! Every call runs `git` and blocks, so callers run them off the async
//! runtime's threads.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::git::{Git, GitError};

/// Prefix of every agent branch: `ruvi/agent/<id>`.
pub const BRANCH_PREFIX: &str = "ruvi/agent/";
/// Directory under the plugin's data directory that holds every project's
/// agent worktrees.
pub const WORKTREES_DIR: &str = "worktrees";
/// Longest agent name, in bytes.
pub const MAX_AGENT_NAME_LEN: usize = 32;
/// Bytes of the project path's SHA-256 kept in the project key (as hex).
const PROJECT_KEY_HASH_BYTES: usize = 4;
/// Directory inside the git common directory with one entry per linked
/// worktree.
const GIT_WORKTREES_DIR: &str = "worktrees";
/// File in a worktree's git directory that names the worktree's `.git` file.
const GITDIR_FILE: &str = "gitdir";
/// Name of the `.git` file at the top of a linked worktree.
const DOT_GIT: &str = ".git";
/// Permissions of the directories the plugin creates for worktrees (owner
/// only).
#[cfg(unix)]
const DIR_MODE: u32 = 0o700;

/// Why a worktree operation failed.
#[derive(Debug, thiserror::Error)]
pub enum WorktreeError {
    /// The project is not inside a git repository.
    #[error("not a git repository: {0}")]
    NotARepo(PathBuf),
    /// The agent name is empty, too long or has characters other than
    /// `a-z`, `0-9` and `-`.
    #[error(
        "invalid agent name `{0}`: use 1 to {MAX_AGENT_NAME_LEN} of a-z, 0-9 and -, starting with a letter or digit"
    )]
    InvalidName(String),
    /// No agent worktree has this id.
    #[error("no agent worktree `{0}`")]
    NotFound(String),
    /// The worktree directory is gone; only its branch is left.
    #[error("the worktree of agent `{0}` is gone (only its branch is left)")]
    Gone(String),
    /// The worktree has uncommitted or untracked changes.
    #[error(
        "agent `{0}` has uncommitted changes (use `:Agent checkpoint {0}` to keep them or `:Agent discard {0}` to throw them away)"
    )]
    Dirty(String),
    /// The agent branch has commits that the current branch does not have.
    #[error(
        "agent `{0}` has commits that are not merged (use `:Agent discard {0}` to throw them away)"
    )]
    Unmerged(String),
    /// `git` failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// A filesystem operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// One agent worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentWorktree {
    /// `<agent>-<n>`; also the branch suffix and the directory name.
    pub id: String,
    /// Absolute path of the worktree.
    pub path: PathBuf,
    /// Full branch name (`ruvi/agent/<id>`).
    pub branch: String,
    /// `true` when the worktree directory is gone and only the branch (with
    /// any committed work) is left.
    pub missing: bool,
}

/// What [`WorktreeStore::remove`] did.
#[derive(Debug)]
pub struct Removed {
    /// The worktree that was removed.
    pub worktree: AgentWorktree,
    /// Why the branch could not be deleted, when it was kept. The plugin's
    /// sandbox lets it create branches but not delete them (Ruvi's
    /// `git-write` grant keeps `.git/packed-refs` and `.git/config`
    /// read-only), so the user deletes it.
    pub branch_kept: Option<GitError>,
}

/// Name and email of the commits the plugin makes on agent branches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Author and committer name.
    pub name: String,
    /// Author and committer email.
    pub email: String,
}

/// The agent worktrees of one repository.
#[derive(Clone, Debug)]
pub struct WorktreeStore {
    /// The main worktree, where agent branches are merged.
    repo_root: PathBuf,
    /// The git directory shared by every worktree (`<repo_root>/.git`).
    common_dir: PathBuf,
    /// `<data_dir>/worktrees/<project key>`.
    base: PathBuf,
}

/// Checks an agent name: 1 to [`MAX_AGENT_NAME_LEN`] bytes of `a-z`, `0-9`
/// and `-`, starting with a letter or digit. Such names are safe in a branch
/// name and a directory name on every OS.
pub fn validate_agent_name(name: &str) -> Result<(), WorktreeError> {
    let valid = !name.is_empty()
        && name.len() <= MAX_AGENT_NAME_LEN
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(WorktreeError::InvalidName(name.to_owned()))
    }
}

/// Directory name for a project's worktrees: the project's directory name
/// (only safe characters kept) and a short hash of its full path, so two
/// projects with the same name never share a directory.
#[must_use]
pub fn project_key(repo_root: &Path) -> String {
    let name: String = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let digest = Sha256::digest(repo_root.as_os_str().as_encoded_bytes());
    let hash = digest[..PROJECT_KEY_HASH_BYTES]
        .iter()
        .fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        });
    if name.is_empty() {
        hash
    } else {
        format!("{name}-{hash}")
    }
}

/// Picks the id of a new worktree for `agent`: `<agent>-<n>` with the smallest
/// `n >= 1` not in `taken`.
#[must_use]
#[expect(
    clippy::maybe_infinite_iter,
    reason = "`taken` is finite, so a free id is found"
)]
pub fn next_id(agent: &str, taken: &[String]) -> String {
    (1..)
        .map(|n| format!("{agent}-{n}"))
        .find(|id| !taken.iter().any(|t| t == id))
        .unwrap_or_default()
}

/// One entry of `git worktree list --porcelain`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PorcelainEntry {
    path: PathBuf,
    /// Full ref, e.g. `refs/heads/main`; `None` when detached.
    branch: Option<String>,
    prunable: bool,
}

/// Parses `git worktree list --porcelain`: blocks separated by blank lines,
/// each starting with `worktree <path>`.
fn parse_porcelain(text: &str) -> Vec<PorcelainEntry> {
    let mut entries = Vec::new();
    let mut current: Option<PorcelainEntry> = None;
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            entries.extend(current.take());
            current = Some(PorcelainEntry {
                path: PathBuf::from(path),
                ..PorcelainEntry::default()
            });
        } else if let Some(entry) = current.as_mut() {
            if let Some(branch) = line.strip_prefix("branch ") {
                entry.branch = Some(branch.to_owned());
            } else if line == "prunable" || line.starts_with("prunable ") {
                entry.prunable = true;
            }
        }
    }
    entries.extend(current);
    entries
}

/// The agent worktrees among `entries`: those on a `ruvi/agent/` branch.
fn agent_worktrees(entries: Vec<PorcelainEntry>) -> Vec<AgentWorktree> {
    let prefix = format!("refs/heads/{BRANCH_PREFIX}");
    entries
        .into_iter()
        .filter_map(|e| {
            let id = e.branch.as_deref()?.strip_prefix(&prefix)?.to_owned();
            Some(AgentWorktree {
                branch: format!("{BRANCH_PREFIX}{id}"),
                id,
                path: e.path,
                missing: e.prunable,
            })
        })
        .collect()
}

/// Creates `dir` and its parents, owner-only on Unix.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(DIR_MODE);
    }
    builder.create(dir)
}

/// `path` with links resolved when it exists, as given otherwise.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

impl WorktreeStore {
    /// The store of the repository that contains `project`. Agent worktrees of
    /// the same repository share one store, even when `project` is itself an
    /// agent worktree.
    pub fn open(project: &Path, data_dir: &Path) -> Result<Self, WorktreeError> {
        let common = Git::in_dir(project)
            .run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .map_err(|_| WorktreeError::NotARepo(project.to_path_buf()))?;
        let common_dir = PathBuf::from(common);
        // The main worktree is the parent of the common `.git` directory; a
        // bare repository has none.
        let repo_root = match common_dir.file_name() {
            Some(name) if name == DOT_GIT => common_dir.parent().map(Path::to_path_buf),
            _ => None,
        }
        .ok_or_else(|| WorktreeError::NotARepo(project.to_path_buf()))?;
        let base = data_dir.join(WORKTREES_DIR).join(project_key(&repo_root));
        Ok(Self {
            repo_root,
            common_dir,
            base,
        })
    }

    /// The main worktree of the repository.
    #[must_use]
    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    /// The git directory every worktree of the repository shares.
    #[must_use]
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// Directory that holds this repository's agent worktrees.
    #[must_use]
    pub fn base(&self) -> &Path {
        &self.base
    }

    fn repo(&self) -> Git {
        Git::in_dir(&self.repo_root)
    }

    /// Every agent of the repository: its worktrees, then agent branches whose
    /// worktree directory is gone (`missing`), so leftover work stays visible
    /// until it is removed. Git's records of deleted worktrees are pruned.
    pub fn list(&self) -> Result<Vec<AgentWorktree>, WorktreeError> {
        self.repo().run(&["worktree", "prune"])?;
        let text = self.repo().run(&["worktree", "list", "--porcelain"])?;
        let mut list = agent_worktrees(parse_porcelain(&text));
        for id in self.agent_branches()? {
            if !list.iter().any(|w| w.id == id) {
                list.push(AgentWorktree {
                    path: self.base.join(&id),
                    branch: format!("{BRANCH_PREFIX}{id}"),
                    id,
                    missing: true,
                });
            }
        }
        Ok(list)
    }

    /// The agent worktree `id`.
    pub fn get(&self, id: &str) -> Result<AgentWorktree, WorktreeError> {
        self.list()?
            .into_iter()
            .find(|w| w.id == id)
            .ok_or_else(|| WorktreeError::NotFound(id.to_owned()))
    }

    /// Ids of every `ruvi/agent/*` branch.
    fn agent_branches(&self) -> Result<Vec<String>, WorktreeError> {
        let refs = self.repo().run(&[
            "for-each-ref",
            "--format=%(refname:short)",
            &format!("refs/heads/{BRANCH_PREFIX}"),
        ])?;
        Ok(refs
            .lines()
            .filter_map(|r| r.strip_prefix(BRANCH_PREFIX))
            .map(str::to_owned)
            .collect())
    }

    /// Creates a worktree for `agent` on a new branch `ruvi/agent/<id>` that
    /// starts at the current `HEAD` of the main worktree.
    pub fn create(&self, agent: &str) -> Result<AgentWorktree, WorktreeError> {
        validate_agent_name(agent)?;
        let mut taken = self.agent_branches()?;
        // A leftover directory (e.g. a worktree removed by hand) also blocks a
        // name: never write into a directory the plugin did not just create.
        if let Ok(dir) = std::fs::read_dir(&self.base) {
            taken.extend(
                dir.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned()),
            );
        }
        let id = next_id(agent, &taken);
        let path = self.base.join(&id);
        let branch = format!("{BRANCH_PREFIX}{id}");
        create_private_dir(&self.base)?;
        let path_text = path.to_string_lossy();
        self.repo().run(&[
            "worktree", "add", "--quiet", "-b", &branch, "--", &path_text, "HEAD",
        ])?;
        Ok(AgentWorktree {
            id,
            path,
            branch,
            missing: false,
        })
    }

    /// The git directory of `worktree` (`<common>/worktrees/<name>`), found
    /// from the repository's own records: the one whose `gitdir` file names
    /// the worktree's `.git`. The `.git` file inside the worktree is never
    /// read, since the agent can change it.
    pub fn git_dir_of(&self, worktree: &AgentWorktree) -> Result<PathBuf, WorktreeError> {
        let wanted = canonical(&worktree.path.join(DOT_GIT));
        let entries = std::fs::read_dir(self.common_dir.join(GIT_WORKTREES_DIR))?;
        for entry in entries.flatten() {
            let Ok(text) = std::fs::read_to_string(entry.path().join(GITDIR_FILE)) else {
                continue;
            };
            if canonical(Path::new(text.trim_end())) == wanted {
                return Ok(entry.path());
            }
        }
        Err(WorktreeError::Gone(worktree.id.clone()))
    }

    /// Git run against the files of `worktree`.
    fn worktree_git(&self, worktree: &AgentWorktree) -> Result<Git, WorktreeError> {
        if worktree.missing {
            return Err(WorktreeError::Gone(worktree.id.clone()));
        }
        Ok(Git::in_worktree(
            &self.git_dir_of(worktree)?,
            &worktree.path,
        ))
    }

    /// Commits everything in the worktree `id` (new, changed and deleted
    /// files) to its branch as `identity`. Answers the short id of the new
    /// commit, or `None` when there was nothing to commit.
    pub fn checkpoint(
        &self,
        id: &str,
        message: &str,
        identity: &Identity,
    ) -> Result<Option<String>, WorktreeError> {
        let git = self.worktree_git(&self.get(id)?)?;
        if git.run(&["status", "--porcelain"])?.is_empty() {
            return Ok(None);
        }
        git.run(&["add", "--all"])?;
        let env = [
            ("GIT_AUTHOR_NAME", identity.name.as_str()),
            ("GIT_AUTHOR_EMAIL", identity.email.as_str()),
            ("GIT_COMMITTER_NAME", identity.name.as_str()),
            ("GIT_COMMITTER_EMAIL", identity.email.as_str()),
        ];
        git.run_with_env(&["commit", "--quiet", "--no-verify", "-m", message], &env)?;
        Ok(Some(git.run(&["rev-parse", "--short", "HEAD"])?))
    }

    /// Removes the worktree `id`, then tries to delete its branch. Unless
    /// `discard` is set, it refuses when the worktree has uncommitted changes
    /// or the branch has commits the main worktree's `HEAD` does not have, so
    /// no work is lost.
    pub fn remove(&self, id: &str, discard: bool) -> Result<Removed, WorktreeError> {
        let entry = self.get(id)?;
        if !discard {
            if !entry.missing
                && !self
                    .worktree_git(&entry)?
                    .run(&["status", "--porcelain"])?
                    .is_empty()
            {
                return Err(WorktreeError::Dirty(id.to_owned()));
            }
            let merged = self
                .repo()
                .run(&["merge-base", "--is-ancestor", &entry.branch, "HEAD"])
                .is_ok();
            if !merged {
                return Err(WorktreeError::Unmerged(id.to_owned()));
            }
        }
        let path_text = entry.path.to_string_lossy();
        if !entry.missing {
            self.repo()
                .run(&["worktree", "remove", "--force", "--", &path_text])?;
        }
        let branch_kept = self
            .repo()
            .run(&["branch", "-D", "--", &entry.branch])
            .err();
        Ok(Removed {
            worktree: entry,
            branch_kept,
        })
    }
}

#[cfg(test)]
#[path = "worktrees_tests.rs"]
mod tests;
