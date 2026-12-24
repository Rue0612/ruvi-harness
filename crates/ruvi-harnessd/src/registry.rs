//! Many-to-many `Task <-> Repository` registry and canonical `RepoCollective`
//! identity tracking (Ruvi ADR 0015 & ADR 0017).
//!
//! A single task can attach multiple explicitly approved repositories (creating
//! an isolated worktree per `(task, repo)` pair), while separate tasks touching
//! the same repository share one canonical [`RepoCollectiveEntry`] without mixing
//! chats or [`collective::capsule::TaskCapsule`]s. Agents never access paths
//! outside repositories explicitly attached to their task.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use collective::capsule::{AttachedRepo, CapsuleError, validate_task_id};
use ruvi_harness_sandbox::{PathEscapeError, confine_path};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::git::{Git, GitError};
use crate::git_config::ProgramSetting;

/// Number of leading SHA-256 digest bytes encoded in canonical `repo_id`s.
const REPO_ID_HASH_BYTES: usize = 8;
/// Required directory name of a non-bare repository's shared git directory.
const DOT_GIT: &str = ".git";

/// Canonical identity of one non-bare Git repository.
///
/// Main checkouts and linked worktrees of the same repository share the same
/// canonical `common_dir` and therefore resolve to the exact same `repo_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoIdentity {
    /// Stable canonical identifier (`<name>-<16 hex chars>` or hex hash).
    pub repo_id: String,
    /// Canonical path to the repository's main checkout directory.
    pub repo_root: PathBuf,
    /// Canonical path to the repository's shared `.git` directory.
    pub common_dir: PathBuf,
}

impl RepoIdentity {
    /// Resolves the canonical repository identity containing `path` (whether
    /// `path` is the main checkout, a subdirectory, or an agent worktree).
    pub fn resolve(path: &Path) -> Result<Self, RegistryError> {
        let common = Git::in_dir(path)
            .run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .map_err(|err| match err {
                GitError::Failed { .. } => RegistryError::NotAGitRepo(path.to_path_buf()),
                GitError::Refused(setting) => RegistryError::Refused(setting),
            })?;
        let common_path = PathBuf::from(common);
        let common_dir = fs::canonicalize(&common_path).unwrap_or(common_path);
        let raw_root = match common_dir.file_name() {
            Some(name) if name == OsStr::new(DOT_GIT) => common_dir.parent().map(Path::to_path_buf),
            _ => None,
        }
        .ok_or_else(|| RegistryError::NotAGitRepo(path.to_path_buf()))?;
        let repo_root = fs::canonicalize(&raw_root).unwrap_or(raw_root);
        let repo_id = canonical_repo_id(&repo_root, &common_dir);
        Ok(Self {
            repo_id,
            repo_root,
            common_dir,
        })
    }
}

fn canonical_repo_id(repo_root: &Path, common_dir: &Path) -> String {
    let name: String = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let digest = Sha256::digest(common_dir.as_os_str().as_encoded_bytes());
    let hash = digest[..REPO_ID_HASH_BYTES]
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

/// Shared repository coordinator entry keyed by canonical `repo_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoCollectiveEntry {
    /// Canonical identity of the repository.
    pub identity: RepoIdentity,
    /// Task ids currently attached to this repository.
    pub attached_tasks: BTreeSet<String>,
}

impl RepoCollectiveEntry {
    /// Returns `true` when two or more tasks share this repository concurrently.
    #[must_use]
    pub fn is_shared(&self) -> bool {
        self.attached_tasks.len() > 1
    }
}

/// One `(task, repository)` association edge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAttachment {
    /// Task identifier.
    pub task_id: String,
    /// Canonical repository identifier (`RepoCollective` key).
    pub repo_id: String,
    /// Canonical path to the main checkout of the repository.
    pub repo_root: PathBuf,
    /// Assigned agent worktree id for this `(task, repo)` pair, if any.
    #[serde(default)]
    pub worktree_id: Option<String>,
    /// Canonical path to the assigned worktree, if any.
    #[serde(default)]
    pub worktree_path: Option<PathBuf>,
}

impl TaskAttachment {
    /// Effective filesystem confinement root for this attachment (worktree when
    /// assigned, otherwise the repository root).
    #[must_use]
    pub fn effective_root(&self) -> &Path {
        self.worktree_path.as_deref().unwrap_or(&self.repo_root)
    }

    /// Converts this attachment into its portable [`AttachedRepo`] capsule
    /// representation.
    #[must_use]
    pub fn to_capsule_repo(&self) -> AttachedRepo {
        AttachedRepo {
            repo_id: self.repo_id.clone(),
            root: self.repo_root.clone(),
            base_tree: None,
            current_tree: None,
        }
    }
}

/// Registry metadata for one user task/topic chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecord {
    /// Validated task identifier.
    pub task_id: String,
    /// Human-provided goal of the task.
    pub goal: String,
    /// Repositories attached to this task, keyed by canonical `repo_id`.
    pub attached_repos: BTreeMap<String, TaskAttachment>,
}

/// Error returned by [`TaskRepoRegistry`] operations.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    /// Task identifier failed [`validate_task_id`] validation.
    #[error(transparent)]
    Capsule(#[from] CapsuleError),
    /// Task id is already registered.
    #[error("task `{0}` already exists")]
    TaskAlreadyExists(String),
    /// Requested task id is not registered.
    #[error("unknown task `{0}`")]
    TaskNotFound(String),
    /// Repository id is not attached to the task.
    #[error("repository `{0}` is not attached")]
    RepoNotFound(String),
    /// Path does not belong to a non-bare Git repository.
    #[error("not a non-bare git repository: {0}")]
    NotAGitRepo(PathBuf),
    /// The repository's config names a program, so no git command runs there.
    #[error(transparent)]
    Refused(ProgramSetting),
    /// Path is outside every repository explicitly attached to `task_id`.
    #[error("task `{task_id}` is not attached to `{candidate}`")]
    UnattachedRepo {
        /// Task identifier.
        task_id: String,
        /// Denied path candidate.
        candidate: PathBuf,
    },
    /// Symlink or `..` traversal attempted to escape an attached root.
    #[error(transparent)]
    PathEscape(#[from] PathEscapeError),
}

/// In-memory M:N `Task <-> Repository` & `RepoCollective` coordinator.
#[derive(Clone, Debug, Default)]
pub struct TaskRepoRegistry {
    tasks: BTreeMap<String, TaskRecord>,
    repos: BTreeMap<String, RepoCollectiveEntry>,
}

impl TaskRepoRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tasks: BTreeMap::new(),
            repos: BTreeMap::new(),
        }
    }

    /// Registers a new task after validating `task_id`.
    pub fn create_task(
        &mut self,
        task_id: impl Into<String>,
        goal: impl Into<String>,
    ) -> Result<&TaskRecord, RegistryError> {
        let task_id = task_id.into();
        validate_task_id(&task_id)?;
        if self.tasks.contains_key(&task_id) {
            return Err(RegistryError::TaskAlreadyExists(task_id));
        }
        let goal = goal.into();
        self.tasks.insert(
            task_id.clone(),
            TaskRecord {
                task_id: task_id.clone(),
                goal,
                attached_repos: BTreeMap::new(),
            },
        );
        Ok(&self.tasks[&task_id])
    }

    /// Returns the registered task for `task_id`, if present.
    #[must_use]
    pub fn get_task(&self, task_id: &str) -> Option<&TaskRecord> {
        self.tasks.get(task_id)
    }

    /// Returns all tasks sorted by id.
    #[must_use]
    pub fn list_tasks(&self) -> Vec<&TaskRecord> {
        self.tasks.values().collect()
    }

    /// Attaches the repository containing `repo_path` to `task_id`, returning
    /// the recorded [`TaskAttachment`] and whether this repository is now shared
    /// across multiple tasks.
    pub fn attach_repo(
        &mut self,
        task_id: &str,
        repo_path: &Path,
        worktree: Option<(String, PathBuf)>,
    ) -> Result<(TaskAttachment, bool), RegistryError> {
        if !self.tasks.contains_key(task_id) {
            return Err(RegistryError::TaskNotFound(task_id.to_owned()));
        }
        let identity = RepoIdentity::resolve(repo_path)?;
        let (worktree_id, worktree_path) = match worktree {
            Some((id, path)) => {
                let canon = fs::canonicalize(&path).unwrap_or(path);
                (Some(id), Some(canon))
            }
            None => (None, None),
        };
        let attachment = TaskAttachment {
            task_id: task_id.to_owned(),
            repo_id: identity.repo_id.clone(),
            repo_root: identity.repo_root.clone(),
            worktree_id,
            worktree_path,
        };

        if let Some(task) = self.tasks.get_mut(task_id) {
            task.attached_repos
                .insert(identity.repo_id.clone(), attachment.clone());
        }
        let collective = self
            .repos
            .entry(identity.repo_id.clone())
            .or_insert_with(|| RepoCollectiveEntry {
                identity,
                attached_tasks: BTreeSet::new(),
            });
        collective.attached_tasks.insert(task_id.to_owned());
        Ok((attachment, collective.is_shared()))
    }

    /// Detaches `repo_id` from `task_id` and cleans up its collective entry
    /// once no tasks remain attached.
    pub fn detach_repo(
        &mut self,
        task_id: &str,
        repo_id: &str,
    ) -> Result<TaskAttachment, RegistryError> {
        let task = self
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| RegistryError::TaskNotFound(task_id.to_owned()))?;
        let removed = task
            .attached_repos
            .remove(repo_id)
            .ok_or_else(|| RegistryError::RepoNotFound(repo_id.to_owned()))?;

        let remove_entry = if let Some(entry) = self.repos.get_mut(repo_id) {
            entry.attached_tasks.remove(task_id);
            entry.attached_tasks.is_empty()
        } else {
            false
        };
        if remove_entry {
            self.repos.remove(repo_id);
        }
        Ok(removed)
    }

    /// Returns the `RepoCollective` entry for `repo_id`, if any task attaches it.
    #[must_use]
    pub fn repo_collective(&self, repo_id: &str) -> Option<&RepoCollectiveEntry> {
        self.repos.get(repo_id)
    }

    /// Returns all active repositories in the registry.
    #[must_use]
    pub fn list_repos(&self) -> Vec<&RepoCollectiveEntry> {
        self.repos.values().collect()
    }

    /// Returns repositories currently shared across two or more tasks.
    #[must_use]
    pub fn shared_repos(&self) -> Vec<&RepoCollectiveEntry> {
        self.repos.values().filter(|r| r.is_shared()).collect()
    }

    /// Returns all tasks attached to `repo_id`.
    #[must_use]
    pub fn tasks_for_repo(&self, repo_id: &str) -> Vec<&TaskRecord> {
        let Some(entry) = self.repos.get(repo_id) else {
            return Vec::new();
        };
        entry
            .attached_tasks
            .iter()
            .filter_map(|id| self.tasks.get(id))
            .collect()
    }

    /// Verifies that `candidate` stays confined inside an explicitly attached
    /// repository or worktree of `task_id`. Never discovers or allows access to
    /// unattached repositories or symlink escapes.
    pub fn authorize_path(
        &self,
        task_id: &str,
        candidate: &Path,
    ) -> Result<&TaskAttachment, RegistryError> {
        let task = self
            .tasks
            .get(task_id)
            .ok_or_else(|| RegistryError::TaskNotFound(task_id.to_owned()))?;
        let mut rooted_escape = None;

        for attachment in task.attached_repos.values() {
            let root = attachment.effective_root();
            match confine_path(root, candidate) {
                Ok(_) => return Ok(attachment),
                Err(err @ (PathEscapeError::NullByte | PathEscapeError::SymlinkLoop(_))) => {
                    return Err(RegistryError::PathEscape(err));
                }
                Err(err) => {
                    if targets_root(candidate, root) {
                        rooted_escape = Some(err);
                    }
                }
            }
        }

        if let Some(err) = rooted_escape {
            return Err(RegistryError::PathEscape(err));
        }
        Err(RegistryError::UnattachedRepo {
            task_id: task_id.to_owned(),
            candidate: candidate.to_path_buf(),
        })
    }
}

fn targets_root(candidate: &Path, root: &Path) -> bool {
    if candidate.is_relative() || candidate.starts_with(root) {
        return true;
    }
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if candidate.starts_with(&canon_root) {
        return true;
    }
    candidate.ancestors().skip(1).any(|ancestor| {
        !fs::symlink_metadata(ancestor).is_ok_and(|meta| meta.file_type().is_symlink())
            && fs::canonicalize(ancestor).is_ok_and(|resolved| resolved.starts_with(&canon_root))
    })
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
