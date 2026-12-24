//! Where `repo_map` takes its symbols: the agent's worktree as it is now.
//!
//! The commit the worktree sits on is indexed symbols-only from git's objects
//! by the shared confined per-repository reader and parser helper, through the
//! shared per-blob cache and a bounded per-repository LRU cache of committed
//! tree symbol maps. Subsequent paginated or prefix-filtered calls reuse the
//! cached committed tree and slice only the matching range with
//! [`BTreeMap::range`]. The files `git status` shows changed are read through
//! surgical reads (Zone C) and indexed only when they are Rust files matching
//! `path_prefix` and `after`; deleted files leave the map and clear any
//! committed skipped entry so `unindexed` stays exact.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use collective::cartography::symbol::FileSymbols;
use collective::verify::status::{MAX_CHANGED_PATHS, STATUS_ARGS, WorktreeStatus, parse_status};

use crate::agent_shell_git::ShellGit;
use crate::agent_surgical::SurgicalReads;
use crate::agent_surgical_map::{MapFiles, MapQuery, MapSource};
use crate::cartography::{
    BlobIndex, DEFAULT_BLOB_TIMEOUT, Indexer, RUST_SOURCE_SUFFIX, TreeIndexError, TreeSymbols,
    index_blobs, index_tree_symbols,
};
use crate::git_reader::{GitReadError, ObjectId, should_reopen};
use crate::supervisor::Supervisor;
use crate::worktrees::WorktreeStore;

/// The exit code of a run that succeeded.
const EXIT_OK: i32 = 0;
/// Objects directory inside a repository's common git directory.
const OBJECTS_DIR: &str = "objects";

/// Internal backend seam so [`WorktreeMap`]'s caching, range-slicing, and
/// query-scoped dirty-file filtering are regression-tested and benchmarked
/// without requiring `bwrap`.
pub(crate) trait MapBackend {
    fn status(&self) -> Result<WorktreeStatus, String>;
    fn committed(&self, head: &str) -> Result<Arc<TreeSymbols>, String>;
    fn read_dirty(&self, paths: &[&str]) -> Vec<Result<(String, String), String>>;
    fn index_dirty(&self, blobs: &[&[u8]]) -> Result<Vec<BlobIndex>, String>;
}

/// The map of one agent's worktree.
#[derive(Debug)]
pub struct WorktreeMap {
    supervisor: Supervisor,
    worktree: PathBuf,
    git: Arc<ShellGit>,
    reads: Arc<SurgicalReads>,
    objects_dir: OnceLock<PathBuf>,
}

impl WorktreeMap {
    /// Maps `worktree`, whose status `git` reads and whose changed files
    /// `reads` reads.
    #[must_use]
    pub fn new(
        supervisor: Supervisor,
        worktree: PathBuf,
        git: Arc<ShellGit>,
        reads: Arc<SurgicalReads>,
    ) -> Self {
        Self {
            supervisor,
            worktree,
            git,
            reads,
            objects_dir: OnceLock::new(),
        }
    }

    fn objects_dir(&self) -> Result<&Path, String> {
        if let Some(dir) = self.objects_dir.get() {
            return Ok(dir.as_path());
        }
        let store = WorktreeStore::open(&self.worktree, self.supervisor.collective.data_dir())
            .map_err(|err| err.to_string())?;
        let dir = store.common_dir().join(OBJECTS_DIR);
        Ok(self.objects_dir.get_or_init(|| dir).as_path())
    }
}

enum CommittedError {
    Git(GitReadError),
    Other(String),
}

impl CommittedError {
    fn should_drop_reader(&self) -> bool {
        matches!(self, Self::Git(err) if should_reopen(err))
    }

    fn into_message(self) -> String {
        match self {
            Self::Git(err) => err.to_string(),
            Self::Other(msg) => msg,
        }
    }
}

impl MapBackend for WorktreeMap {
    fn status(&self) -> Result<WorktreeStatus, String> {
        let args: Vec<String> = STATUS_ARGS.iter().map(|&arg| arg.to_owned()).collect();
        let run = self.git.run(&args)?;
        if run.exit_code == Some(EXIT_OK) {
            Ok(parse_status(&run.stdout))
        } else {
            Err("git status failed in the worktree".to_owned())
        }
    }

    fn committed(&self, head: &str) -> Result<Arc<TreeSymbols>, String> {
        let objects_dir = self.objects_dir()?;
        let commit = ObjectId::parse(head).map_err(|err| err.to_string())?;
        let tree_cache = self.supervisor.cartography.trees.for_repo(objects_dir);
        if let Some(cached) = tree_cache.get_by_commit(&commit) {
            return Ok(cached);
        }
        self.supervisor
            .with_object_reader(
                objects_dir,
                CommittedError::should_drop_reader,
                CommittedError::Other,
                |reader| {
                    let tree = reader.tree_of(commit).map_err(CommittedError::Git)?;
                    if let Some(cached) = tree_cache.get(&tree) {
                        tree_cache.record_commit_tree(commit, tree);
                        return Ok(cached);
                    }
                    let sandbox = self
                        .supervisor
                        .indexer_sandbox()
                        .map_err(CommittedError::Other)?;
                    let launch = || sandbox.command();
                    let mut indexer = Indexer {
                        reader,
                        cache: &self.supervisor.cartography.blobs,
                        launch: &launch,
                        timeout: DEFAULT_BLOB_TIMEOUT,
                    };
                    let symbols =
                        index_tree_symbols(&mut indexer, tree).map_err(|err| match err {
                            TreeIndexError::Git(git) => CommittedError::Git(git),
                            TreeIndexError::Indexer(idx) => CommittedError::Other(idx.to_string()),
                        })?;
                    Ok(tree_cache.insert(Some(commit), symbols))
                },
            )
            .map_err(CommittedError::into_message)
    }

    fn read_dirty(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        self.reads.files(paths)
    }

    fn index_dirty(&self, blobs: &[&[u8]]) -> Result<Vec<BlobIndex>, String> {
        let sandbox = self.supervisor.indexer_sandbox()?;
        index_blobs(&|| sandbox.command(), blobs, DEFAULT_BLOB_TIMEOUT)
            .map_err(|err| err.to_string())
    }
}

impl MapSource for WorktreeMap {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        resolve_worktree_map(self, query)
    }
}

/// Core `WorktreeMap::files` algorithm: checks live `git status`, slices
/// committed symbols and skipped paths via `BTreeMap::range` / `BTreeSet::range`,
/// and overlays only matching dirty `.rs` files.
pub(crate) fn resolve_worktree_map<B: MapBackend>(
    backend: &B,
    query: MapQuery<'_>,
) -> Result<MapFiles, String> {
    let status = backend.status()?;
    if status.truncated {
        // Some changed files are not listed, so the map could show their
        // old symbols as current: refuse instead.
        return Err(format!(
            "more than {MAX_CHANGED_PATHS} files changed; the map cannot tell which \
             symbols are current"
        ));
    }
    let (mut files, mut skipped) = match &status.head {
        Some(head) => {
            let committed = backend.committed(head)?;
            slice_committed(&committed, query)
        }
        None => (BTreeMap::new(), BTreeSet::new()),
    };
    let mut present = Vec::new();
    for change in status
        .changes
        .iter()
        .filter(|c| c.path.ends_with(RUST_SOURCE_SUFFIX) && query.matches(&c.path))
    {
        // A changed file's committed symbols (or committed skip) no longer describe it.
        files.remove(&change.path);
        skipped.remove(&change.path);
        if !change.deleted {
            present.push(change.path.as_str());
        }
    }
    let mut texts = Vec::new();
    if !present.is_empty() {
        for (path, read) in present.iter().zip(backend.read_dirty(&present)) {
            match read {
                Ok(read) => texts.push(read),
                Err(_) => {
                    skipped.insert((*path).to_owned());
                }
            }
        }
    }
    if !texts.is_empty() {
        let blobs: Vec<&[u8]> = texts.iter().map(|(_, text)| text.as_bytes()).collect();
        let answers = backend.index_dirty(&blobs)?;
        for ((path, _), answer) in texts.into_iter().zip(answers) {
            let symbols = match answer {
                BlobIndex::Symbols { symbols, .. } => FileSymbols::new(path.clone(), symbols).ok(),
                BlobIndex::Skipped(_) => None,
            };
            match symbols {
                Some(symbols) => {
                    files.insert(path, symbols);
                }
                None => {
                    skipped.insert(path);
                }
            }
        }
    }
    Ok(MapFiles {
        files: files.into_values().collect(),
        unindexed: skipped.len(),
    })
}

/// Slices committed files and skipped paths to the range matching `query`.
#[must_use]
pub fn slice_committed(
    committed: &TreeSymbols,
    query: MapQuery<'_>,
) -> (BTreeMap<String, FileSymbols>, BTreeSet<String>) {
    let Some((start, end)) = query_bounds(query) else {
        return (BTreeMap::new(), BTreeSet::new());
    };
    let end_ref = match &end {
        Bound::Included(s) => Bound::Included(s.as_str()),
        Bound::Excluded(s) => Bound::Excluded(s.as_str()),
        Bound::Unbounded => Bound::Unbounded,
    };
    let files = committed
        .files
        .range::<str, _>((start, end_ref))
        .map(|(path, symbols)| (path.clone(), symbols.clone()))
        .collect();
    let skipped = committed
        .skipped
        .range::<str, _>((start, end_ref))
        .cloned()
        .collect();
    (files, skipped)
}

/// Computes non-empty lexicographical range bounds for `query`, returning
/// `None` when `after` is already past `path_prefix` (avoiding a `BTreeMap::range`
/// panic on inverted bounds).
fn query_bounds(query: MapQuery<'_>) -> Option<(Bound<&str>, Bound<String>)> {
    let start = match query.after {
        Some(after) if after >= query.path_prefix => Bound::Excluded(after),
        _ if !query.path_prefix.is_empty() => Bound::Included(query.path_prefix),
        _ => Bound::Unbounded,
    };
    let end = if query.path_prefix.is_empty() {
        Bound::Unbounded
    } else {
        prefix_upper_bound(query.path_prefix).map_or(Bound::Unbounded, Bound::Excluded)
    };
    if let Bound::Excluded(ref upper) = end
        && matches!(start, Bound::Included(s) | Bound::Excluded(s) if s >= upper.as_str())
    {
        return None;
    }
    Some((start, end))
}

/// Smallest valid UTF-8 string strictly greater than every string starting with
/// `prefix`, or `None` if `prefix` consists solely of `char::MAX`.
fn prefix_upper_bound(prefix: &str) -> Option<String> {
    for (idx, ch) in prefix.char_indices().rev() {
        if ch == char::MAX {
            continue;
        }
        // `0xD7FF + 1` is the start of the surrogate range; skip to `0xE000`.
        let next = char::from_u32(u32::from(ch) + 1).unwrap_or('\u{E000}');
        let mut upper = String::with_capacity(idx + next.len_utf8());
        upper.push_str(&prefix[..idx]);
        upper.push(next);
        return Some(upper);
    }
    None
}

#[cfg(test)]
#[path = "supervisor_surgical_map_tests.rs"]
mod tests;

#[cfg(test)]
mod batch_tests {
    use std::fmt::Write as _;
    use std::fs;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::agent_shell_cargo::TurnMode;
    use crate::agent_surgical::FileReader;
    use crate::agent_zone_c::{CommandConsole, ConsoleRun};
    use crate::config::HarnessConfig;

    #[derive(Debug)]
    struct StaticGit(String);

    impl CommandConsole for StaticGit {
        fn run(&self, _args: &[String]) -> Result<ConsoleRun, String> {
            Ok(ConsoleRun {
                exit_code: Some(0),
                stdout: self.0.clone(),
                ..ConsoleRun::default()
            })
        }
    }

    #[derive(Debug)]
    struct CountingReader {
        root: PathBuf,
        single_calls: Arc<Mutex<usize>>,
        batch_calls: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl FileReader for CountingReader {
        fn read(&self, path: &str, limit: u32) -> Result<Vec<u8>, String> {
            *self.single_calls.lock().unwrap() += 1;
            let mut bytes = fs::read(self.root.join(path)).map_err(|e| e.to_string())?;
            bytes.truncate(usize::try_from(limit).unwrap());
            Ok(bytes)
        }

        fn read_batch(&self, paths: &[&str], limit: u32) -> Vec<Result<Vec<u8>, String>> {
            self.batch_calls
                .lock()
                .unwrap()
                .push(paths.iter().map(|&p| p.to_owned()).collect());
            paths
                .iter()
                .map(|path| {
                    let mut bytes = fs::read(self.root.join(path)).map_err(|e| e.to_string())?;
                    bytes.truncate(usize::try_from(limit).unwrap());
                    Ok(bytes)
                })
                .collect()
        }
    }

    /// Regression: `WorktreeMap::files` issues one `read_batch` call for 10
    /// changed `.rs` files instead of 10 individual reads.
    #[test]
    fn worktree_map_batches_ten_changed_rust_files_in_one_call() {
        let tmp = tempfile::tempdir().unwrap();
        let wt = tmp.path().join("wt");
        fs::create_dir_all(wt.join("src")).unwrap();
        let mut status = String::from("# branch.oid (initial)\0");
        let mut expected = Vec::new();
        for i in 0..10 {
            let rel = format!("src/m{i:02}.rs");
            fs::write(wt.join(&rel), format!("pub fn m{i}() {{}}\n")).unwrap();
            let _ = write!(status, "? {rel}\0");
            expected.push(rel);
        }
        let wt = wt.canonicalize().unwrap();
        let mode = Arc::new(TurnMode::default());
        let git = Arc::new(ShellGit::new(Box::new(StaticGit(status)), wt.clone(), mode));
        let single_calls = Arc::new(Mutex::new(0));
        let batch_calls = Arc::new(Mutex::new(Vec::new()));
        let reads = Arc::new(SurgicalReads::new(
            Box::new(CountingReader {
                root: wt.clone(),
                single_calls: Arc::clone(&single_calls),
                batch_calls: Arc::clone(&batch_calls),
            }),
            wt.clone(),
            None,
        ));
        let supervisor = Supervisor::with_config(tmp.path().join("data"), HarnessConfig::default());
        let map = WorktreeMap::new(supervisor, wt, git, reads);

        // `indexer_sandbox()` may fail when `bwrap` is absent, after the batch read runs.
        let _ = map.files(MapQuery::default());

        assert_eq!(*single_calls.lock().unwrap(), 0);
        let batches = batch_calls.lock().unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0], expected);
    }
}
