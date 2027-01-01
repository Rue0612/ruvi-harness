//! One git worktree per AI agent (Ruvi decisions 0005, 0008, and 0015).
//!
//! Every agent run gets its own worktree and branch, so several agents can
//! change the same project at once without touching each other or the user's
//! checkout. Worktrees live outside the project, under
//! `<data dir>/worktrees/<project key>/<id>`, so the file tree, picker and
//! grep never see them. Branches are `ruvi/agent/<id>`, where `<id>` is
//! `<agent>-<n>`.
//!
//! Git itself is the source of truth: [`WorktreeStore::list`] reads
//! `git worktree list --porcelain` and keeps the entries on an agent branch.
//! Beside it: the locks of running agents ([`locks`]), `.worktreeinclude`
//! copying ([`mod@include`]), and finished-worktree retention caps ([`retention`]).
//!
//! The harness, not the agent, makes the commits on an agent's branch
//! ([`WorktreeStore::checkpoint`]): agents see a read-only git directory
//! of their own ([`AgentGit`]).
//!
//! Every call runs `git` and blocks, so callers run them off the async
//! runtime's threads.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::chats::{CHATS_DIR, DELETING_PREFIX};
use crate::git::{Git, GitError};

mod accepted;
mod agent_git;
mod agent_git_hidden;
mod changes;
mod checkpoint;
pub(crate) mod closed;
mod error;
mod ids;
mod ignored;
pub mod include;
mod judging;
mod leftovers;
mod listing;
mod live;
pub mod locks;
pub mod own;
pub mod photo;
mod porcelain;
mod private;
mod records;
mod remake;
mod removal;
mod renew;
pub mod retention;
mod review_range;
mod saved;
pub mod scratch;
pub mod tree_draft;
pub mod tree_now;

pub use self::accepted::AcceptedCommit;
pub use self::agent_git::AgentGit;
pub use self::error::WorktreeError;
pub use self::ids::next_id;
pub use self::include::{IncludeReport, WORKTREE_INCLUDE_FILE};
pub use self::locks::{AGENT_LOCK_REASON, AgentLock};
pub use self::remake::is_agent_id;
pub use self::removal::Removed;
pub use self::retention::DEFAULT_MAX_FINISHED_WORKTREES;
pub use self::review_range::ReviewRange;
pub use self::saved::SavedText;

pub(crate) use self::listing::WorktreeSnapshot;
use self::listing::agent_branches_in;
use self::records::Checkout;

/// Prefix of every agent branch: `ruvi/agent/<id>`.
pub const BRANCH_PREFIX: &str = "ruvi/agent/";
/// Directory under the data directory that holds every project's agent
/// worktrees.
pub const WORKTREES_DIR: &str = "worktrees";
/// Longest agent name, in bytes.
pub const MAX_AGENT_NAME_LEN: usize = 32;
/// Bytes of the project path's SHA-256 kept in the project key (as hex).
const PROJECT_KEY_HASH_BYTES: usize = 4;
/// Longest a file name may be, in bytes (`NAME_MAX`).
pub(crate) const MAX_FILE_NAME_BYTES: usize = 255;
/// Most of a project's name kept in its key, so that with `-` and the hash,
/// two characters for each byte, it can still name a directory.
const MAX_PROJECT_KEY_NAME: usize = MAX_FILE_NAME_BYTES - 1 - 2 * PROJECT_KEY_HASH_BYTES;
/// Directory inside the git common directory with one entry per linked
/// worktree.
const GIT_WORKTREES_DIR: &str = "worktrees";
/// File in a worktree's git directory that names the worktree's `.git` file.
const GITDIR_FILE: &str = "gitdir";
/// Name of the `.git` file at the top of a linked worktree.
const DOT_GIT: &str = ".git";

/// One agent worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Lock reason reported by `git worktree list --porcelain` (`Some("")` when
    /// locked without a reason; `None` when unlocked).
    #[serde(default)]
    pub locked_reason: Option<String>,
}

/// Name and email of the commits the harness makes on agent branches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Author and committer name.
    pub name: String,
    /// Author and committer email.
    pub email: String,
}

impl Identity {
    /// The environment that makes git commit as this identity.
    fn env(&self) -> [(&str, &str); 4] {
        [
            ("GIT_AUTHOR_NAME", &self.name),
            ("GIT_AUTHOR_EMAIL", &self.email),
            ("GIT_COMMITTER_NAME", &self.name),
            ("GIT_COMMITTER_EMAIL", &self.email),
        ]
    }
}

/// The agent worktrees of one repository.
#[derive(Clone, Debug)]
pub struct WorktreeStore {
    /// The main worktree, where agent branches are merged.
    pub(super) repo_root: PathBuf,
    /// The project's git directory (`<repo_root>/.git`), which is only read.
    project_dir: PathBuf,
    /// The git directory with the agents' work, shared by their worktrees
    /// ([`own`]).
    common_dir: PathBuf,
    /// `<data_dir>/worktrees/<project key>`.
    base: PathBuf,
    /// The project's saved chats, whose ids stay theirs.
    chats: PathBuf,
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
/// (only safe characters kept, as many as fit) and a short hash of its full
/// path, so two projects with the same name never share a directory.
#[must_use]
pub fn project_key(repo_root: &Path) -> String {
    let name: String = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(MAX_PROJECT_KEY_NAME)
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

impl WorktreeStore {
    /// The store of the repository that contains `project`. Agent worktrees of
    /// the same repository share one store, even when `project` is itself an
    /// agent worktree.
    pub fn open(project: &Path, data_dir: &Path) -> Result<Self, WorktreeError> {
        // Of an agent's worktree, git would believe what the agent wrote there.
        let around = own::project_of(project, data_dir)?;
        let project = around.as_deref().unwrap_or(project);
        let common = Git::in_dir(project)
            .run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .map_err(|err| match err {
                GitError::Failed { .. } => WorktreeError::NotARepo(project.to_path_buf()),
                other => other.into(),
            })?;
        let project_dir = PathBuf::from(common);
        // The main worktree is the parent of the common `.git` directory; a
        // bare repository has none.
        let repo_root = match project_dir.file_name() {
            Some(name) if name == DOT_GIT => project_dir.parent().map(Path::to_path_buf),
            _ => None,
        }
        .ok_or_else(|| WorktreeError::NoProject(project.to_path_buf()))?;
        let key = project_key(&repo_root);
        let base = data_dir.join(WORKTREES_DIR).join(&key);
        let common_dir = own::own_dir(data_dir, &repo_root);
        own::prepare(&Git::in_dir(&repo_root), &project_dir, &common_dir)?;
        let store = Self {
            repo_root,
            project_dir,
            common_dir,
            base,
            chats: data_dir.join(CHATS_DIR).join(key),
        };
        store.mend_records()?;
        Ok(store)
    }

    /// Reconstructs a store from a `repo_cache`-verified `(repo_root,
    /// project_dir)` pair without spawning Git, provided the harness's own git
    /// directory still exists on disk.
    pub(crate) fn from_cached(
        repo_root: PathBuf,
        project_dir: PathBuf,
        data_dir: &Path,
    ) -> Option<Self> {
        let common_dir = own::own_dir(data_dir, &repo_root);
        if !common_dir.is_dir() {
            return None;
        }
        let key = project_key(&repo_root);
        Some(Self {
            repo_root,
            project_dir,
            common_dir,
            base: data_dir.join(WORKTREES_DIR).join(&key),
            chats: data_dir.join(CHATS_DIR).join(key),
        })
    }

    /// The store of the repository at `root`, which the daemon made. It holds
    /// its own worktrees, and has no agents.
    fn alone(root: PathBuf, dir: &Path) -> Self {
        let common_dir = root.join(DOT_GIT);
        Self {
            repo_root: root,
            project_dir: common_dir.clone(),
            common_dir,
            base: dir.join(WORKTREES_DIR),
            chats: dir.join(CHATS_DIR),
        }
    }

    /// The main worktree of the project.
    #[must_use]
    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    /// The project's git directory. Nothing is written there.
    #[must_use]
    pub fn project_dir(&self) -> &Path {
        &self.project_dir
    }

    /// The git directory every agent's worktree shares, which is not the
    /// project's.
    #[must_use]
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// Directory that holds this repository's agent worktrees.
    #[must_use]
    pub fn base(&self) -> &Path {
        &self.base
    }

    /// Git run in the repository with the agents' work.
    pub(super) fn repo(&self) -> Git {
        Git::in_dir(&self.common_dir)
    }

    /// Git run in the project, only to read.
    pub(super) fn project(&self) -> Git {
        Git::in_dir(&self.repo_root)
    }

    /// Creates a worktree for `agent` on a new branch `ruvi/agent/<id>` that
    /// starts at the current `HEAD` of the main worktree, copying any matching
    /// `.worktreeinclude` files safely.
    pub fn create(&self, agent: &str) -> Result<AgentWorktree, WorktreeError> {
        self.create_at(agent, &self.head()?)
    }

    /// Like [`Self::create`], starting at the commit `start`.
    pub fn create_at(&self, agent: &str, start: &str) -> Result<AgentWorktree, WorktreeError> {
        validate_agent_name(agent)?;
        let _claim = ids::claim();
        let mut taken = self.agent_branches()?;
        taken.extend(agent_branches_in(&self.project())?);
        // A leftover directory (a worktree removed by hand) or a saved chat blocks
        // a name too: never write into a directory the harness did not just create.
        for dir in [&self.base, &self.chats].map(std::fs::read_dir) {
            let entries = dir.into_iter().flatten().flatten();
            let names = entries.map(|e| e.file_name().to_string_lossy().into_owned());
            taken.extend(names.map(|name| id_of(&name)));
        }
        let id = next_id(agent, &taken);
        let path = self.base.join(&id);
        let branch = format!("{BRANCH_PREFIX}{id}");
        self.create_base()?;
        self.add_worktree(&path, Checkout::NewBranch(&branch, start), || {
            include::copy_worktree_includes(&self.repo_root, &path, &self.project()).map(drop)
        })?;
        Ok(AgentWorktree {
            id,
            path,
            branch,
            missing: false,
            locked_reason: None,
        })
    }

    /// The git directory of `worktree` (`<common>/worktrees/<name>`), found
    /// from the repository's own records: the one whose `gitdir` file names
    /// the worktree's `.git`. The `.git` file inside the worktree is never
    /// read, since the agent can change it.
    pub fn git_dir_of(&self, worktree: &AgentWorktree) -> Result<PathBuf, WorktreeError> {
        self.record_of(&worktree.path)
            .ok_or_else(|| WorktreeError::Gone(worktree.id.clone()))
    }

    /// The files agent `id` has new or changed.
    pub(crate) fn changed_paths(&self, id: &str) -> Result<Vec<String>, WorktreeError> {
        let worktree = self.get(id)?;
        let git = self.worktree_git(&worktree)?;
        changes::paths(&git, &worktree.path, &self.private()?)
    }

    /// Whether `worktree` has files that a checkpoint would commit.
    pub(crate) fn has_uncommitted(&self, worktree: &AgentWorktree) -> Result<bool, WorktreeError> {
        let git = self.worktree_git(worktree)?;
        changes::is_dirty(&git, &worktree.path, &self.private()?)
    }

    /// Git run against the files of `worktree`.
    pub(crate) fn worktree_git(&self, worktree: &AgentWorktree) -> Result<Git, WorktreeError> {
        if worktree.missing {
            return Err(WorktreeError::Gone(worktree.id.clone()));
        }
        self.git_of(&self.git_dir_of(worktree)?, &worktree.path)
    }
}

/// The id a directory entry holds. A chat being deleted is renamed to
/// `.deleting-<id>-<tag>-<n>` and still holds its id until it is gone.
fn id_of(name: &str) -> String {
    name.strip_prefix(DELETING_PREFIX)
        .and_then(|rest| rest.rsplitn(3, '-').nth(2))
        .unwrap_or(name)
        .to_owned()
}

#[cfg(test)]
mod config_tests;
#[cfg(test)]
mod hardening_tests;
#[cfg(test)]
mod nested_tests;
#[cfg(test)]
mod scratch_tests;
#[cfg(test)]
mod stopped_tests;
#[cfg(test)]
mod tests;
