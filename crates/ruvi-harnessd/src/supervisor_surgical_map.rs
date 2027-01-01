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
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use collective::cartography::symbol::FileSymbols;
use collective::verify::status::{MAX_CHANGED_PATHS, STATUS_ARGS, WorktreeStatus, parse_status};

use crate::agent_find_uses::ProjectUses;
use crate::agent_shell_git::ShellGit;
use crate::agent_surgical::SurgicalReads;
use crate::agent_surgical_map::{MapFiles, MapQuery, MapSource};
use crate::cartography::{
    BlobIndex, CommittedLinks, DEFAULT_BLOB_TIMEOUT, RUST_SOURCE_SUFFIX, TreeSymbols, index_blobs,
    index_tree_symbols, lock_or_recover,
};
use crate::git_reader::ObjectId;
use crate::supervisor::Supervisor;
use crate::supervisor_find_uses::{CachedWorktreeUses, DirtyUsesKey};
use crate::worktrees::WorktreeStore;

/// The exit code of a run that succeeded.
const EXIT_OK: i32 = 0;

/// Internal backend seam so [`WorktreeMap`]'s caching, range-slicing, and
/// query-scoped dirty-file filtering are regression-tested and benchmarked
/// without a sandbox.
pub(crate) trait MapBackend {
    fn status(&self) -> Result<WorktreeStatus, String>;
    fn committed(&self, head: &str) -> Result<Arc<TreeSymbols>, String>;
    /// Like [`committed`](Self::committed), with what each symbol names.
    fn committed_links(&self, head: &str) -> Result<Arc<CommittedLinks>, String>;
    fn read_dirty(&self, paths: &[&str]) -> Vec<Result<(String, String), String>>;
    fn index_dirty(&self, blobs: &[&[u8]]) -> Result<Vec<BlobIndex>, String>;
    /// Returns the memoized dirty `find_uses` graph when its content signature
    /// matches `key`.
    fn cached_dirty_uses(&self, _key: &DirtyUsesKey) -> Option<ProjectUses> {
        None
    }
    /// Stores the memoized dirty `find_uses` graph for `key`.
    fn store_dirty_uses(&self, _key: DirtyUsesKey, _uses: ProjectUses) {}
}

/// The map of one agent's worktree.
#[derive(Clone, Debug)]
pub struct WorktreeMap {
    supervisor: Supervisor,
    worktree: PathBuf,
    git: Arc<ShellGit>,
    reads: Arc<SurgicalReads>,
    objects: OnceLock<Vec<PathBuf>>,
    dirty_uses: Arc<Mutex<Option<CachedWorktreeUses>>>,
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
            objects: OnceLock::new(),
            dirty_uses: Arc::new(Mutex::new(None)),
        }
    }

    fn objects(&self) -> Result<&[PathBuf], String> {
        if let Some(objects) = self.objects.get() {
            return Ok(objects);
        }
        let store = WorktreeStore::open(&self.worktree, self.supervisor.collective.data_dir())
            .map_err(|err| err.to_string())?;
        Ok(self.objects.get_or_init(|| store.objects()))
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
        let objects = self.objects()?;
        let commit = ObjectId::parse(head).map_err(|err| err.to_string())?;
        self.supervisor.symbols_at(objects, commit)
    }

    fn committed_links(&self, head: &str) -> Result<Arc<CommittedLinks>, String> {
        let objects = self.objects()?;
        let commit = ObjectId::parse(head).map_err(|err| err.to_string())?;
        self.supervisor.links_at(objects, commit)
    }

    fn read_dirty(&self, paths: &[&str]) -> Vec<Result<(String, String), String>> {
        self.reads.files(paths)
    }

    fn index_dirty(&self, blobs: &[&[u8]]) -> Result<Vec<BlobIndex>, String> {
        let sandbox = self.supervisor.indexer_sandbox()?;
        index_blobs(&|| sandbox.command(), blobs, DEFAULT_BLOB_TIMEOUT)
            .map_err(|err| err.to_string())
    }

    fn cached_dirty_uses(&self, key: &DirtyUsesKey) -> Option<ProjectUses> {
        let guard = lock_or_recover(&self.dirty_uses);
        guard.as_ref().and_then(|cached| cached.get(key))
    }

    fn store_dirty_uses(&self, key: DirtyUsesKey, uses: ProjectUses) {
        let mut guard = lock_or_recover(&self.dirty_uses);
        *guard = Some(CachedWorktreeUses::new(key, uses));
    }
}

impl Supervisor {
    /// The symbols of the Rust files `commit` has, from the shared cache
    /// when it was asked before.
    ///
    /// # Errors
    /// When git or the parser helper can't read them.
    pub(crate) fn symbols_at(
        &self,
        objects: &[PathBuf],
        commit: ObjectId,
    ) -> Result<Arc<TreeSymbols>, String> {
        let tree_cache = self.cartography.trees.for_repo(&objects[0]);
        if let Some(cached) = tree_cache.get_by_commit(&commit) {
            return Ok(cached);
        }
        let mut reader = self.shared_object_reader(objects);
        let tree = reader
            .request(|reader| reader.tree_of(commit))
            .map_err(|err| err.to_string())?;
        if let Some(cached) = tree_cache.get(&tree) {
            tree_cache.record_commit_tree(commit, tree);
            return Ok(cached);
        }
        let sandbox = self.indexer_sandbox()?;
        let symbols = index_tree_symbols(
            &mut reader,
            &self.cartography.blobs,
            &|| sandbox.command(),
            DEFAULT_BLOB_TIMEOUT,
            tree,
        )
        .map_err(|err| err.to_string())?;
        Ok(tree_cache.insert(Some(commit), symbols))
    }

    /// The symbols of the Rust files the agent `id` started from: the last
    /// commit of its branch.
    ///
    /// # Errors
    /// When the worktree is gone or its files can't be read.
    pub(crate) fn agent_symbols(
        &self,
        store: &WorktreeStore,
        id: &str,
    ) -> Result<Arc<TreeSymbols>, String> {
        let head = store.review_range(id).map_err(|err| err.to_string())?.tip;
        let commit = ObjectId::parse(&head).map_err(|err| err.to_string())?;
        self.symbols_at(&store.objects(), commit)
    }
}

impl MapSource for WorktreeMap {
    fn files(&self, query: MapQuery<'_>) -> Result<MapFiles, String> {
        resolve_worktree_map(self, query)
    }
}

/// The worktree's status, or a refusal when it doesn't list every change: the
/// answer could show old symbols as current.
pub(crate) fn current_status<B: MapBackend>(backend: &B) -> Result<WorktreeStatus, String> {
    let status = backend.status()?;
    if status.truncated {
        return Err(format!(
            "more than {MAX_CHANGED_PATHS} files changed; the map cannot tell which \
             symbols are current"
        ));
    }
    Ok(status)
}

/// What became of a Rust file that `git status` shows changed.
pub(crate) enum ChangedFile {
    Deleted,
    /// It is there and can't be read.
    Unreadable,
    /// What the parser helper answered for its current text.
    Indexed(BlobIndex),
}

/// The changed Rust files that match `query`, each read and indexed again.
pub(crate) fn changed_files<B: MapBackend>(
    backend: &B,
    status: &WorktreeStatus,
    query: MapQuery<'_>,
) -> Result<Vec<(String, ChangedFile)>, String> {
    let mut changed = Vec::new();
    let mut present = Vec::new();
    for change in &status.changes {
        if !change.path.ends_with(RUST_SOURCE_SUFFIX) || !query.matches(&change.path) {
            continue;
        }
        if change.deleted {
            changed.push((change.path.clone(), ChangedFile::Deleted));
        } else {
            present.push(change.path.as_str());
        }
    }
    if present.is_empty() {
        return Ok(changed);
    }
    let mut texts = Vec::new();
    for (path, read) in present.iter().zip(backend.read_dirty(&present)) {
        match read {
            Ok(read) => texts.push(read),
            Err(_) => changed.push(((*path).to_owned(), ChangedFile::Unreadable)),
        }
    }
    if !texts.is_empty() {
        let blobs: Vec<&[u8]> = texts.iter().map(|(_, text)| text.as_bytes()).collect();
        let answers = backend.index_dirty(&blobs)?;
        for ((path, _), answer) in texts.into_iter().zip(answers) {
            changed.push((path, ChangedFile::Indexed(answer)));
        }
    }
    Ok(changed)
}

/// Core `WorktreeMap::files` algorithm: checks live `git status`, slices
/// committed symbols and skipped paths via `BTreeMap::range` / `BTreeSet::range`,
/// and overlays only matching dirty `.rs` files.
pub(crate) fn resolve_worktree_map<B: MapBackend>(
    backend: &B,
    query: MapQuery<'_>,
) -> Result<MapFiles, String> {
    let status = current_status(backend)?;
    let (mut files, mut skipped) = match &status.head {
        Some(head) => {
            let committed = backend.committed(head)?;
            slice_committed(&committed, query)
        }
        None => (BTreeMap::new(), BTreeSet::new()),
    };
    // A changed file's committed symbols (or committed skip) no longer describe it.
    for (path, change) in changed_files(backend, &status, query)? {
        files.remove(&path);
        skipped.remove(&path);
        let symbols = match change {
            ChangedFile::Deleted => continue,
            ChangedFile::Indexed(BlobIndex::Symbols { symbols, .. }) => {
                FileSymbols::new(path.clone(), symbols).ok()
            }
            ChangedFile::Indexed(BlobIndex::Skipped(_)) | ChangedFile::Unreadable => None,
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

        // `indexer_sandbox()` may fail without Ruvi's service, after the batch read runs.
        let _ = map.files(MapQuery::default());

        assert_eq!(*single_calls.lock().unwrap(), 0);
        let batches = batch_calls.lock().unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0], expected);
    }
}
