//! Read-only git access for the code cartography (`docs/cartography-design.md`
//! §2b, decided by Rue on 2026-12-17).
//!
//! Repository content is hostile, so git never sees the repository itself: it
//! runs against a harness-owned shim (`shim`) whose only link to the
//! repository is `objects/info/alternates`. Every git process runs confined
//! (`confine`): only the shim and the real objects directory are readable,
//! nothing is writable, no network, a clean environment, a wall-clock deadline
//! (`watchdog`), and `--no-replace-objects`. Only six commands run:
//!
//! - `git version`, once, against the version floor (`version`);
//! - one persistent `cat-file --batch-command` per repository (`batch`) for
//!   commit → tree, object sizes (the size cap is checked first) and blob
//!   bytes;
//! - `ls-tree -r -z` and `diff-tree -r -z --raw` (`listing`), whose output is
//!   size-capped and checked entry by entry;
//! - `rev-list`, for the last commits, whose ids go back to `diff-tree`;
//! - `log`, for the titles of commits and the files they changed.
//!
//! Only full [`ObjectId`]s reach git. Symlinks and submodules are skipped.

mod batch;
mod confine;
mod error;
mod listing;
mod object_id;
mod oneshot;
mod pool;
mod shim;
mod version;
mod watchdog;

use std::path::PathBuf;
use std::time::Duration;

use ruvi_harness_sandbox::{SandboxError, Sandboxes};

use self::batch::{BatchProcess, Query};
pub use self::confine::{GIT_PROGRAM_NAME, READER_CPU_SECS, ReaderSandbox, find_git};
pub use self::error::GitReadError;
pub use self::listing::{
    MAX_PATH_BYTES, MalformedOutput, Skipped, TitledCommit, TreeChange, TreeDiff, TreeFile,
    TreeListing,
};
pub use self::object_id::{InvalidObjectId, OBJECT_ID_HEX_LEN, ObjectId};
pub use self::shim::ShimError;
pub(crate) use self::shim::{ALTERNATES_FILE, alternates_line};
pub use self::version::{GitRelease, PATCHED_RELEASES, is_patched, parse_git_version};
// Shared with sibling confined runners (`crate::cartography` and `crate::join`),
// which confine and watch their helper processes the same way.
pub(crate) use self::confine::{ConfinedGitRequest, confined_git_request, is_executable_file};
#[cfg(test)]
pub(crate) use self::pool::ReaderPool;
pub(crate) use self::pool::{SharedGitReaders, SharedReader};
pub(crate) use self::watchdog::Watchdog;

/// Largest blob the reader returns; larger blobs are reported, not read. The
/// indexer refuses larger blobs anyway.
pub const MAX_BLOB_BYTES: u64 = collective::cartography::wire::MAX_BLOB_BYTES as u64;
/// Largest `ls-tree` or `diff-tree` output accepted.
pub const MAX_LISTING_BYTES: usize = 64 * 1024 * 1024;
/// Most commits [`GitReader::history`] reads.
pub const MAX_HISTORY_COMMITS: usize = 1000;
/// Switches of `diff-tree`: one record for each file, and no program of the
/// repository.
const DIFF_TREE_ARGS: [&str; 8] = [
    "diff-tree",
    "-r",
    "-z",
    "--raw",
    "--no-renames",
    "--no-abbrev",
    "--no-ext-diff",
    "--no-textconv",
];
/// Switches of `log`: the files of each commit, and no program of the
/// repository.
const LOG_ARGS: [&str; 8] = [
    "log",
    "-z",
    "--no-merges",
    "--name-only",
    "--no-renames",
    "--no-ext-diff",
    "--no-textconv",
    "--no-show-signature",
];
/// Largest `git version` output accepted.
const MAX_VERSION_BYTES: usize = 256;
/// Default wall-clock deadline of one git request.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Object type of file contents.
const KIND_BLOB: &str = "blob";
/// Object type of a directory listing.
const KIND_TREE: &str = "tree";

/// Everything a reader is built from.
#[derive(Clone, Debug)]
pub struct GitReaderSpec {
    /// Makes the sandbox that git runs in.
    pub sandboxes: Sandboxes,
    /// Absolute path of git.
    pub git: PathBuf,
    /// Harness-owned directory that holds one shim per repository.
    pub shim_root: PathBuf,
    /// The repository's real objects directory (`<common git dir>/objects`).
    pub objects_dir: PathBuf,
    /// The objects directories it borrows from, when the daemon made it.
    pub lenders: Vec<PathBuf>,
    /// Wall-clock deadline of each git request.
    pub timeout: Duration,
}

impl GitReaderSpec {
    /// A spec with git and what makes a sandbox looked up in the daemon's `$PATH` and the
    /// default deadline.
    pub fn new(
        own_program: PathBuf,
        shim_root: PathBuf,
        objects_dir: PathBuf,
    ) -> Result<Self, GitReadError> {
        let path_var = std::env::var_os("PATH");
        let git = find_git(path_var.as_deref()).ok_or(GitReadError::GitNotFound)?;
        let sandboxes = Sandboxes::new(own_program);
        if !sandboxes.available() {
            return Err(GitReadError::NoSandbox(SandboxError::NoService));
        }
        Ok(Self {
            sandboxes,
            git,
            shim_root,
            objects_dir,
            lenders: Vec::new(),
            timeout: DEFAULT_REQUEST_TIMEOUT,
        })
    }
}

/// A blob read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlobRead {
    /// The blob's bytes.
    Bytes(Vec<u8>),
    /// The blob is larger than [`MAX_BLOB_BYTES`]; it was not read.
    TooLarge {
        /// Its size in bytes.
        size: u64,
    },
}

/// Read-only, confined access to one repository's objects.
pub struct GitReader {
    sandbox: ReaderSandbox,
    timeout: Duration,
    batch: Option<BatchProcess>,
}

impl GitReader {
    /// Prepares the shim and checks git against the version floor. The batch
    /// process starts on the first read.
    pub fn open(spec: GitReaderSpec) -> Result<Self, GitReadError> {
        let (shim, objects) = shim::prepare(&spec.shim_root, &spec.objects_dir, &spec.lenders)?;
        let sandbox = ReaderSandbox {
            sandboxes: spec.sandboxes,
            git: spec.git,
            shim,
            objects,
        };
        let output = oneshot::run(
            sandbox.command(&["version"]),
            "version",
            MAX_VERSION_BYTES,
            spec.timeout,
        )?;
        let found = String::from_utf8_lossy(&output).trim().to_owned();
        if !parse_git_version(&found).is_some_and(is_patched) {
            return Err(GitReadError::GitTooOld { found });
        }
        Ok(Self {
            sandbox,
            timeout: spec.timeout,
            batch: None,
        })
    }

    /// The tree of `commit`.
    pub fn tree_of(&mut self, commit: ObjectId) -> Result<ObjectId, GitReadError> {
        self.with_batch(|batch| match batch.info(Query::TreeOf(commit))? {
            Some(header) if header.kind == KIND_TREE => Ok(header.id),
            _ => Err(GitReadError::NotFound {
                id: commit,
                expected: "commit",
            }),
        })
    }

    /// The bytes of `blob`, unless it is larger than [`MAX_BLOB_BYTES`].
    pub fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        self.with_batch(|batch| {
            let header = batch.info(Query::Object(blob))?;
            let Some(header) = header.filter(|h| h.kind == KIND_BLOB && h.id == blob) else {
                return Err(GitReadError::NotFound {
                    id: blob,
                    expected: KIND_BLOB,
                });
            };
            if header.size > MAX_BLOB_BYTES {
                return Ok(BlobRead::TooLarge { size: header.size });
            }
            batch
                .contents(blob, KIND_BLOB, header.size)
                .map(BlobRead::Bytes)
        })
    }

    /// The regular files of `tree`, recursively.
    pub fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        let output = self.run(
            "ls-tree",
            &["ls-tree", "-r", "-z", "--full-tree", tree.as_str()],
        )?;
        Ok(listing::parse_ls_tree(&output)?)
    }

    /// The regular files that differ between the trees `old` and `new`.
    pub fn changed_files(
        &mut self,
        old: ObjectId,
        new: ObjectId,
    ) -> Result<TreeDiff, GitReadError> {
        let args = [&DIFF_TREE_ARGS[..], &[old.as_str(), new.as_str()]].concat();
        let output = self.run("diff-tree", &args)?;
        Ok(listing::parse_diff_tree(&output)?)
    }

    /// What each of the last [`MAX_HISTORY_COMMITS`] commits up to `commit`
    /// changed, newest first. Merges and the first commit are left out: they
    /// change everything at once.
    pub fn history(&mut self, commit: ObjectId) -> Result<Vec<TreeDiff>, GitReadError> {
        self.changes_of(&[commit.as_str()])
    }

    /// What each commit after `start`, up to `tip`, changed, newest first.
    /// Behind a merge only the first parent counts.
    pub fn history_since(
        &mut self,
        start: ObjectId,
        tip: ObjectId,
    ) -> Result<Vec<TreeDiff>, GitReadError> {
        let not_start = format!("^{start}");
        self.changes_of(&["--first-parent", tip.as_str(), &not_start])
    }

    /// What each commit that `rev-list` answers for `which` changed. Merges
    /// are left out.
    fn changes_of(&mut self, which: &[&str]) -> Result<Vec<TreeDiff>, GitReadError> {
        let count = format!("--max-count={MAX_HISTORY_COMMITS}");
        let args = [&["rev-list", "--no-merges", &count], which].concat();
        let commits = self.run("rev-list", &args)?;
        if commits.is_empty() {
            return Ok(Vec::new());
        }
        // Only ids of git's own go back to it.
        for id in commits
            .split(|&byte| byte == b'\n')
            .filter(|id| !id.is_empty())
        {
            ObjectId::from_bytes(id).map_err(|_| MalformedOutput("rev-list id"))?;
        }
        let args = [&DIFF_TREE_ARGS[..], &["--stdin"]].concat();
        let output = oneshot::run_with_input(
            self.sandbox.command(&args),
            "diff-tree",
            commits,
            MAX_LISTING_BYTES,
            self.timeout,
        )?;
        Ok(listing::parse_history(&output)?)
    }

    /// The commits after `old` up to `new`, newest first, at most
    /// [`MAX_HISTORY_COMMITS`]. Merges are left out: they repeat what others
    /// did.
    pub fn titles(
        &mut self,
        old: ObjectId,
        new: ObjectId,
    ) -> Result<Vec<TitledCommit>, GitReadError> {
        let count = format!("--max-count={MAX_HISTORY_COMMITS}");
        let format = format!("--format=%x{:02x}%s", listing::TITLE_MARKER);
        let range = format!("{old}..{new}");
        let args = [&LOG_ARGS[..], &[&count, &format, &range]].concat();
        Ok(listing::parse_titles(&self.run("log", &args)?)?)
    }

    fn run(&self, name: &'static str, args: &[&str]) -> Result<Vec<u8>, GitReadError> {
        oneshot::run(
            self.sandbox.command(args),
            name,
            MAX_LISTING_BYTES,
            self.timeout,
        )
    }

    /// Runs `read` on the batch process, starting it when needed.
    ///
    /// The process keeps the directories it started with. When the project
    /// was cloned again in the same place, it finds nothing there, so an
    /// object that an older process lacks is looked up once more in a new one.
    fn with_batch<T>(
        &mut self,
        read: impl Fn(&mut BatchProcess) -> Result<T, GitReadError>,
    ) -> Result<T, GitReadError> {
        let is_older = self.batch.is_some();
        let result = self.try_batch(&read);
        if is_older && matches!(result, Err(GitReadError::NotFound { .. })) {
            self.batch = None;
            return self.try_batch(&read);
        }
        result
    }

    /// Runs `read` once; drops the process after any error but a missing
    /// object, so the next read starts a fresh one.
    fn try_batch<T>(
        &mut self,
        read: impl Fn(&mut BatchProcess) -> Result<T, GitReadError>,
    ) -> Result<T, GitReadError> {
        let mut batch = match self.batch.take() {
            Some(batch) => batch,
            None => BatchProcess::spawn(&self.sandbox, self.timeout)?,
        };
        let result = read(&mut batch);
        let keep = match &result {
            Ok(_) | Err(GitReadError::NotFound { .. }) => true,
            Err(_) => false,
        };
        if keep {
            self.batch = Some(batch);
        }
        result
    }
}

/// Read-only access to a repository's git objects, implemented by both an
/// unpooled [`GitReader`] and a pooled [`SharedReader`].
pub(crate) trait ObjectReader {
    fn tree_of(&mut self, commit: ObjectId) -> Result<ObjectId, GitReadError>;
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError>;
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError>;
    fn changed_files(&mut self, old: ObjectId, new: ObjectId) -> Result<TreeDiff, GitReadError>;
    fn history(&mut self, commit: ObjectId) -> Result<Vec<TreeDiff>, GitReadError>;
    fn history_since(
        &mut self,
        start: ObjectId,
        tip: ObjectId,
    ) -> Result<Vec<TreeDiff>, GitReadError>;
    fn titles(&mut self, old: ObjectId, new: ObjectId) -> Result<Vec<TitledCommit>, GitReadError>;
}

impl ObjectReader for GitReader {
    fn tree_of(&mut self, commit: ObjectId) -> Result<ObjectId, GitReadError> {
        Self::tree_of(self, commit)
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        Self::read_blob(self, blob)
    }

    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        Self::list_tree(self, tree)
    }

    fn changed_files(&mut self, old: ObjectId, new: ObjectId) -> Result<TreeDiff, GitReadError> {
        Self::changed_files(self, old, new)
    }

    fn history(&mut self, commit: ObjectId) -> Result<Vec<TreeDiff>, GitReadError> {
        Self::history(self, commit)
    }

    fn history_since(
        &mut self,
        start: ObjectId,
        tip: ObjectId,
    ) -> Result<Vec<TreeDiff>, GitReadError> {
        Self::history_since(self, start, tip)
    }

    fn titles(&mut self, old: ObjectId, new: ObjectId) -> Result<Vec<TitledCommit>, GitReadError> {
        Self::titles(self, old, new)
    }
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod batch_tests;
