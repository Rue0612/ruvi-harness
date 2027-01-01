//! Bounded LRU cache of prepared review-search readings on
//! [`crate::supervisor::Supervisor`].
//!
//! Raw diff [`Piece`] vectors depend only on immutable `(objects_dir,
//! base_tree, head_tree, hidden_path)` inputs and are reused across
//! `review/search_plan`, `review/search`, and multi-page pagination.
//!
//! A secondary stamped [`ScannedReading`] caches the secret-filtered and
//! token-split pieces together with metadata stamps for `.env` and `.envrc` in
//! both the repository root and the agent worktree. Any stamp change, symlink,
//! or unreadable file invalidates the scanned layer so secrets are reloaded
//! fail-closed without rebuilding graphs or diffs.

use std::fmt;
use std::fs;
use std::io;
use std::mem::size_of;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ruvi_harness_sandbox::{CanaryRegistry, ScanVerdict, SecretScanner};

use crate::cartography::{BoundedLru, ENTRY_OVERHEAD_BYTES, lock_or_recover};
use crate::git_reader::ObjectId;
use crate::search::{Piece, bytes_of, one_part};

/// Default byte budget for cached review-search readings across repositories.
pub(crate) const DEFAULT_SEARCH_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Conservative byte reserve per cached [`CanaryRegistry`] for secret strings
/// and its compiled matcher.
const CANARY_RESERVE_BYTES: usize = 4096;
/// Environment files scanned for project and worktree secrets.
const WATCHED_ENV_FILES: [&str; 2] = [".env", ".envrc"];

/// Cache key for prepared raw review-search [`Piece`]s.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SearchCacheKey {
    /// Repository objects directory (first element of `WorktreeStore::objects`).
    pub(crate) objects_dir: PathBuf,
    /// Immutable base tree object ID.
    pub(crate) base_tree: ObjectId,
    /// Immutable head tree object ID.
    pub(crate) head_tree: ObjectId,
    /// Path of the judging test hidden from this agent's search, if any.
    pub(crate) hidden_path: Option<String>,
}

/// Stat fingerprint of one regular `.env` or `.envrc` file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    mtime: i64,
    mtime_nsec: i64,
    len: u64,
    ino: u64,
    dev: u64,
    mode: u32,
}

impl FileStamp {
    fn from_metadata(meta: &fs::Metadata) -> Self {
        Self {
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            len: meta.len(),
            ino: meta.ino(),
            dev: meta.dev(),
            mode: meta.mode(),
        }
    }
}

/// Observed state of one `.env` or `.envrc` path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnvFileState {
    Missing,
    Regular(FileStamp),
}

/// Stamps one `.env` or `.envrc` path without following symlinks.
///
/// Returns `None` for symlinks, directories, special files, or non-`NotFound`
/// errors so callers fall through to fail-closed `project_secrets`.
fn stamp_env_file(path: &Path) -> Option<EnvFileState> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {
            Some(EnvFileState::Regular(FileStamp::from_metadata(&meta)))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Some(EnvFileState::Missing),
        Ok(_) | Err(_) => None,
    }
}

/// Stat stamps for `.env` and `.envrc` across all watched directories
/// (`repo_root` and, when present, the agent worktree).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SecretFileStamps {
    files: Vec<(PathBuf, EnvFileState)>,
}

impl SecretFileStamps {
    /// Captures stamps for `.env` and `.envrc` in every directory of `dirs`.
    ///
    /// Returns `None` if any watched path is a symlink, directory, or cannot
    /// be stated.
    #[must_use]
    pub(crate) fn capture(dirs: &[PathBuf]) -> Option<Self> {
        let mut files = Vec::with_capacity(dirs.len() * WATCHED_ENV_FILES.len());
        for dir in dirs {
            for name in WATCHED_ENV_FILES {
                let path = dir.join(name);
                let state = stamp_env_file(&path)?;
                files.push((path, state));
            }
        }
        Some(Self { files })
    }

    /// Returns whether every stamped `.env` and `.envrc` path still has the
    /// exact recorded metadata.
    #[must_use]
    pub(crate) fn matches(&self) -> bool {
        !self.files.is_empty()
            && self
                .files
                .iter()
                .all(|(path, expected)| stamp_env_file(path) == Some(*expected))
    }

    /// Empty stamp set used only for non-cacheable results.
    #[must_use]
    pub(crate) const fn empty() -> Self {
        Self { files: Vec::new() }
    }
}

/// Secret-filtered and token-split pieces stamped against `.env`/`.envrc`
/// metadata and `max_search_tokens`.
#[derive(Clone, Debug)]
pub(crate) struct ScannedReading {
    pub(crate) clean_pieces: Arc<[Piece]>,
    pub(crate) secret_count: usize,
    pub(crate) max_search_tokens: usize,
    pub(crate) repo_root: PathBuf,
    pub(crate) agent_id: String,
    pub(crate) worktree: Option<PathBuf>,
    pub(crate) stamps: SecretFileStamps,
    pub(crate) secrets: Arc<CanaryRegistry>,
}

impl ScannedReading {
    /// Filters `raw_pieces` against `secrets` and splits clean pieces for
    /// `max_search_tokens`, recording `stamps`.
    #[must_use]
    pub(crate) fn build(
        raw_pieces: &[Piece],
        secrets: Arc<CanaryRegistry>,
        max_search_tokens: usize,
        repo_root: PathBuf,
        agent_id: String,
        worktree: Option<PathBuf>,
        stamps: SecretFileStamps,
    ) -> Arc<Self> {
        let scanner = SecretScanner::new(&secrets);
        let found = raw_pieces.len();
        let clean: Vec<Piece> = raw_pieces
            .iter()
            .filter(|piece| scanner.scan_str(&piece.text) == ScanVerdict::Clean)
            .cloned()
            .collect();
        let secret_count = found - clean.len();
        // Checked whole and split after, so that no secret is cut in two.
        let max_bytes = bytes_of(max_search_tokens);
        let clean_pieces: Arc<[Piece]> = clean
            .into_iter()
            .flat_map(|piece| piece.split(max_bytes))
            .collect::<Vec<_>>()
            .into();
        Arc::new(Self {
            clean_pieces,
            secret_count,
            max_search_tokens,
            repo_root,
            agent_id,
            worktree,
            stamps,
            secrets,
        })
    }

    /// Whether this scanned result can be reused without spawning git, using
    /// only stat checks on the worktree directory and watched env files.
    #[must_use]
    pub(crate) fn is_fresh_for(
        &self,
        repo_root: &Path,
        worktrees_base: &Path,
        agent_id: &str,
        max_search_tokens: usize,
    ) -> bool {
        if self.max_search_tokens != max_search_tokens
            || self.agent_id != agent_id
            || self.repo_root != repo_root
        {
            return false;
        }
        let worktree_ok = match &self.worktree {
            Some(dir) => dir.is_dir(),
            None => !worktrees_base.join(agent_id).exists(),
        };
        worktree_ok && self.stamps.matches()
    }

    /// Slices one page starting at `from` using [`one_part`].
    #[must_use]
    pub(crate) fn slice_page(&self, from: usize, max_search_tokens: usize) -> (Vec<Piece>, usize) {
        let tail = self.clean_pieces.get(from..).unwrap_or(&[]);
        let (count, tokens) = one_part(tail, max_search_tokens);
        (tail[..count].to_vec(), tokens)
    }
}

/// Cached review-search entry holding immutable raw pieces and an optional
/// stamped secret-scanned layer.
#[derive(Clone, Debug)]
pub(crate) struct CachedSearchEntry {
    pub(crate) raw_pieces: Arc<[Piece]>,
    pub(crate) scanned: Option<Arc<ScannedReading>>,
}

/// Byte-bounded LRU cache of prepared review-search readings.
#[derive(Clone)]
pub(crate) struct SearchReadingCache {
    inner: Arc<Mutex<BoundedLru<SearchCacheKey, CachedSearchEntry>>>,
    #[cfg(test)]
    raw_builds: Arc<AtomicU64>,
    #[cfg(test)]
    secret_scans: Arc<AtomicU64>,
    #[cfg(test)]
    cache_hits: Arc<AtomicU64>,
}

impl Default for SearchReadingCache {
    fn default() -> Self {
        Self::new(DEFAULT_SEARCH_CACHE_BYTES)
    }
}

impl fmt::Debug for SearchReadingCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SearchReadingCache")
    }
}

impl SearchReadingCache {
    /// An empty cache holding at most `capacity_bytes` of cached readings.
    #[must_use]
    pub(crate) fn new(capacity_bytes: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(BoundedLru::new(capacity_bytes))),
            #[cfg(test)]
            raw_builds: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            secret_scans: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            cache_hits: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Returns a cloned handle to the cached entry for `key`, promoting its
    /// recency.
    #[must_use]
    pub(crate) fn get(&self, key: &SearchCacheKey) -> Option<CachedSearchEntry> {
        lock_or_recover(&self.inner).get(key).cloned()
    }

    /// Inserts or replaces `entry` under `key`, evicting least-recently-used
    /// entries until the byte budget is satisfied.
    pub(crate) fn insert(&self, key: SearchCacheKey, entry: CachedSearchEntry) {
        let cost = entry_cost(&key, &entry);
        lock_or_recover(&self.inner).insert(key, entry, cost);
    }

    /// Records a full raw diff + `pieces_of` build.
    #[cfg(test)]
    pub(crate) fn record_raw_build(&self) {
        self.raw_builds.fetch_add(1, Ordering::Relaxed);
    }

    /// Records a `project_secrets` + secret-scan + split pass.
    #[cfg(test)]
    pub(crate) fn record_secret_scan(&self) {
        self.secret_scans.fetch_add(1, Ordering::Relaxed);
    }

    /// Records a full cache hit that reused stamped clean pieces.
    #[cfg(test)]
    pub(crate) fn record_cache_hit(&self) {
        self.cache_hits.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of full raw diff + `pieces_of` builds performed.
    #[cfg(test)]
    pub(crate) fn raw_build_count(&self) -> u64 {
        self.raw_builds.load(Ordering::Relaxed)
    }

    /// Number of secret-scan + split passes performed.
    #[cfg(test)]
    pub(crate) fn secret_scan_count(&self) -> u64 {
        self.secret_scans.load(Ordering::Relaxed)
    }

    /// Number of full cache hits.
    #[cfg(test)]
    pub(crate) fn cache_hit_count(&self) -> u64 {
        self.cache_hits.load(Ordering::Relaxed)
    }

    /// Number of cached entries.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        lock_or_recover(&self.inner).len()
    }

    /// Estimated bytes currently held in the cache.
    #[cfg(test)]
    pub(crate) fn used_bytes(&self) -> usize {
        lock_or_recover(&self.inner).used()
    }
}

fn piece_cost(piece: &Piece) -> usize {
    size_of::<Piece>() + piece.node.len() + piece.path.len() + piece.text.len()
}

fn entry_cost(key: &SearchCacheKey, entry: &CachedSearchEntry) -> usize {
    let key_bytes = size_of::<SearchCacheKey>()
        + key.objects_dir.as_os_str().len()
        + key.hidden_path.as_ref().map_or(0, String::len);
    let raw_bytes: usize = entry.raw_pieces.iter().map(piece_cost).sum();
    let scanned_bytes = entry.scanned.as_ref().map_or(0, |scanned| {
        let pieces: usize = scanned.clean_pieces.iter().map(piece_cost).sum();
        let stamps: usize = scanned
            .stamps
            .files
            .iter()
            .map(|(path, _)| size_of::<(PathBuf, EnvFileState)>() + path.as_os_str().len())
            .sum();
        size_of::<ScannedReading>() + CANARY_RESERVE_BYTES + pieces + stamps
    });
    ENTRY_OVERHEAD_BYTES + key_bytes + raw_bytes + scanned_bytes
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn oid(byte: u8) -> ObjectId {
        ObjectId::parse(&format!("{byte:02x}").repeat(20)).expect("oid")
    }

    fn sample_key(id: u8, hidden: Option<&str>) -> SearchCacheKey {
        SearchCacheKey {
            objects_dir: PathBuf::from("/repo/.git/objects"),
            base_tree: oid(id),
            head_tree: oid(id.wrapping_add(1)),
            hidden_path: hidden.map(ToOwned::to_owned),
        }
    }

    fn sample_entry(text_len: usize) -> CachedSearchEntry {
        CachedSearchEntry {
            raw_pieces: vec![Piece {
                node: "sym:src/lib.rs:f:fn".to_owned(),
                path: "src/lib.rs".to_owned(),
                lines: Some((1, 2)),
                text: "x".repeat(text_len),
            }]
            .into(),
            scanned: None,
        }
    }

    #[test]
    fn evicts_least_recently_used_entry_within_byte_budget() {
        let k1 = sample_key(1, None);
        let k2 = sample_key(2, None);
        let k3 = sample_key(3, None);
        let e1 = sample_entry(128);
        let e2 = sample_entry(128);
        let e3 = sample_entry(128);
        let budget = entry_cost(&k1, &e1) + entry_cost(&k2, &e2);
        let cache = SearchReadingCache::new(budget);

        cache.insert(k1.clone(), e1);
        cache.insert(k2.clone(), e2);
        assert!(cache.get(&k1).is_some());
        cache.insert(k3.clone(), e3);

        assert_eq!(cache.len(), 2);
        assert!(cache.used_bytes() <= budget);
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k3).is_some());
    }

    #[test]
    fn oversized_entry_is_not_cached_and_keys_isolate_hidden_path() {
        let k_none = sample_key(1, None);
        let k_hidden = sample_key(1, Some("tests/judge.rs"));
        let small = sample_entry(64);
        let budget = entry_cost(&k_none, &small) * 3;
        let cache = SearchReadingCache::new(budget);

        cache.insert(k_none.clone(), small.clone());
        cache.insert(k_hidden.clone(), small);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&k_none).is_some());
        assert!(cache.get(&k_hidden).is_some());

        let k_big = sample_key(9, None);
        cache.insert(k_big.clone(), sample_entry(budget + 1));
        assert!(cache.get(&k_big).is_none());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn secret_stamps_detect_changes_and_reject_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dirs = vec![dir.path().to_path_buf()];

        let missing = SecretFileStamps::capture(&dirs).expect("missing stamps");
        let env_path = dir.path().join(".env");
        fs::write(&env_path, "API_KEY=secretvalue123\n").expect("write env");
        let present = SecretFileStamps::capture(&dirs).expect("present stamps");
        assert_ne!(missing, present);

        fs::write(
            &env_path,
            "API_KEY=secretvalue123\nEXTRA_TOKEN=another123\n",
        )
        .expect("rewrite");
        let modified = SecretFileStamps::capture(&dirs).expect("modified stamps");
        assert_ne!(present, modified);

        fs::remove_file(&env_path).expect("remove env");
        symlink("/etc/hosts", &env_path).expect("symlink env");
        assert!(
            SecretFileStamps::capture(&dirs).is_none(),
            "symlinked .env must fail closed"
        );
    }
}
