//! Confined Rust symbol parser for 3-way joins backed by `ruvi-harness-indexer`
//! (`docs/decisions/0009-parser-helper-crate.md`, `AGENTS.md` rule 4).
//!
//! `ruvi-harnessd` never links `syn`; uncached Rust blobs are deduplicated and
//! flushed in chunks up to [`MAX_BATCH_BYTES`] to the confined
//! `ruvi-harness-indexer` helper via [`index_blobs`], reusing
//! [`SharedBlobCache`] for sides with known Git [`ObjectId`]s.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use collective::cartography::symbol::{FileSymbols, SymbolError};
use ruvi_harness_sandbox::Bubblewrap;

use super::{BlobInput, JoinError, SymbolParser};
use crate::cartography::{
    BlobIndex, BlobKey, DEFAULT_BLOB_TIMEOUT, IndexerError, IndexerSandbox, MAX_BATCH_BYTES,
    SharedBlobCache, find_indexer, index_blobs,
};
use crate::git_reader::ObjectId;

/// Confined Rust symbol parser backed by `ruvi-harness-indexer`.
#[derive(Clone, Debug)]
pub struct IndexerSymbolParser {
    sandbox: IndexerSandbox,
    cache: Option<SharedBlobCache>,
    timeout: Duration,
}

impl IndexerSymbolParser {
    /// Locates `ruvi-harness-indexer` next to `trampoline` and `bwrap` in `$PATH`.
    pub fn new(trampoline: PathBuf) -> Result<Self, JoinError> {
        let helper = find_indexer(&trampoline).ok_or(JoinError::IndexerNotFound)?;
        let bubblewrap = Bubblewrap::find(std::env::var_os("PATH").as_deref())
            .ok_or(JoinError::BubblewrapNotFound)?;
        Ok(Self::from_sandbox(IndexerSandbox {
            bubblewrap,
            trampoline,
            helper,
        }))
    }

    /// Creates a parser from an explicit [`IndexerSandbox`] and default timeout.
    #[must_use]
    pub fn from_sandbox(sandbox: IndexerSandbox) -> Self {
        Self {
            sandbox,
            cache: None,
            timeout: DEFAULT_BLOB_TIMEOUT,
        }
    }

    /// Attaches a [`SharedBlobCache`] used for blobs with known Git
    /// [`ObjectId`]s.
    #[must_use]
    pub fn with_cache(mut self, cache: SharedBlobCache) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Sets the per-blob timeout passed to [`index_blobs`].
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The underlying confined helper specification.
    #[must_use]
    pub const fn sandbox(&self) -> &IndexerSandbox {
        &self.sandbox
    }
}

impl SymbolParser for IndexerSymbolParser {
    fn parse_rust_file(&self, path: &str, bytes: &[u8]) -> Result<Option<FileSymbols>, JoinError> {
        let mut results = self.parse_blobs(&[BlobInput {
            path,
            bytes,
            oid: None,
        }])?;
        Ok(results.pop().flatten())
    }

    fn parse_four_sides(
        &self,
        path: &str,
        sides: [&[u8]; 4],
    ) -> Result<[Option<FileSymbols>; 4], JoinError> {
        let inputs = sides.map(|bytes| BlobInput {
            path,
            bytes,
            oid: None,
        });
        let results = self.parse_blobs(&inputs)?;
        results.try_into().map_err(|_| {
            JoinError::Indexer(IndexerError::NoHello(
                "unexpected answer count from indexer".to_owned(),
            ))
        })
    }

    fn parse_blobs(&self, blobs: &[BlobInput<'_>]) -> Result<Vec<Option<FileSymbols>>, JoinError> {
        parse_blobs_with_launcher(
            &|| self.sandbox.command(),
            self.cache.as_ref(),
            self.timeout,
            MAX_BATCH_BYTES,
            blobs,
        )
    }
}

/// One unique uncached blob to send to `index_blobs`, together with any known
/// Git [`ObjectId`]s that share these exact bytes.
struct UncachedBlob<'a> {
    bytes: &'a [u8],
    oids: Vec<ObjectId>,
}

/// How one slot in `blobs` is resolved.
enum SlotResolution {
    Cached(Arc<BlobIndex>),
    Uncached(usize),
}

/// Resolves `blobs` using `cache` for known [`ObjectId`]s, deduplicating
/// uncached blobs within the batch and flushing them in chunks up to
/// `max_batch_bytes` via [`index_blobs`].
///
/// The `cache` lock is acquired only for in-memory `get_batch` and
/// `insert_batch` calls and never across subprocess I/O. Transient buffers
/// (`oid == None`) and non-deterministic skips (`SkipCause::TimedOut`) are
/// never inserted into `cache`.
pub(crate) fn parse_blobs_with_launcher(
    launch: &dyn Fn() -> Command,
    cache: Option<&SharedBlobCache>,
    timeout: Duration,
    max_batch_bytes: usize,
    blobs: &[BlobInput<'_>],
) -> Result<Vec<Option<FileSymbols>>, JoinError> {
    if blobs.is_empty() {
        return Ok(Vec::new());
    }
    for blob in blobs {
        super::validate_repo_path(blob.path)?;
    }

    let cached_by_oid = lookup_cached(cache, blobs);
    let mut cached_by_bytes: HashMap<&[u8], Arc<BlobIndex>> = HashMap::new();
    for blob in blobs {
        if let Some(oid) = blob.oid
            && let Some(answer) = cached_by_oid.get(&oid)
        {
            cached_by_bytes
                .entry(blob.bytes)
                .or_insert_with(|| Arc::clone(answer));
        }
    }

    let mut slots = Vec::with_capacity(blobs.len());
    let mut uncached: Vec<UncachedBlob<'_>> = Vec::new();
    let mut uncached_by_bytes: HashMap<&[u8], usize> = HashMap::new();
    for blob in blobs {
        if let Some(oid) = blob.oid
            && let Some(answer) = cached_by_oid.get(&oid)
        {
            slots.push(SlotResolution::Cached(Arc::clone(answer)));
            continue;
        }
        if let Some(answer) = cached_by_bytes.get(blob.bytes) {
            slots.push(SlotResolution::Cached(Arc::clone(answer)));
            continue;
        }
        if let Some(&idx) = uncached_by_bytes.get(blob.bytes) {
            if let Some(oid) = blob.oid
                && !uncached[idx].oids.contains(&oid)
            {
                uncached[idx].oids.push(oid);
            }
            slots.push(SlotResolution::Uncached(idx));
        } else {
            let idx = uncached.len();
            uncached.push(UncachedBlob {
                bytes: blob.bytes,
                oids: blob.oid.into_iter().collect(),
            });
            uncached_by_bytes.insert(blob.bytes, idx);
            slots.push(SlotResolution::Uncached(idx));
        }
    }

    let uncached_answers =
        index_uncached_chunks(launch, cache, timeout, max_batch_bytes, &uncached)?;

    let mut parsed = Vec::with_capacity(blobs.len());
    for (blob, slot) in blobs.iter().zip(slots) {
        let answer = match &slot {
            SlotResolution::Cached(answer) => answer.as_ref(),
            SlotResolution::Uncached(idx) => uncached_answers[*idx].as_ref(),
        };
        parsed.push(blob_to_file_symbols(blob.path, answer)?);
    }
    Ok(parsed)
}

fn lookup_cached(
    cache: Option<&SharedBlobCache>,
    blobs: &[BlobInput<'_>],
) -> HashMap<ObjectId, Arc<BlobIndex>> {
    let Some(cache) = cache else {
        return HashMap::new();
    };
    let mut seen = HashSet::new();
    let unique: Vec<ObjectId> = blobs
        .iter()
        .filter_map(|blob| blob.oid)
        .filter(|&oid| seen.insert(oid))
        .collect();
    if unique.is_empty() {
        return HashMap::new();
    }
    let keys: Vec<BlobKey> = unique.iter().map(|&oid| BlobKey::current(oid)).collect();
    let hits = cache.get_batch(&keys);
    let mut answers = HashMap::new();
    for (oid, hit) in unique.into_iter().zip(hits) {
        if let Some(index) = hit {
            answers.insert(oid, index);
        }
    }
    answers
}

fn index_uncached_chunks(
    launch: &dyn Fn() -> Command,
    cache: Option<&SharedBlobCache>,
    timeout: Duration,
    max_batch_bytes: usize,
    uncached: &[UncachedBlob<'_>],
) -> Result<Vec<Arc<BlobIndex>>, JoinError> {
    let mut answers = Vec::with_capacity(uncached.len());
    let mut start = 0;
    while start < uncached.len() {
        let mut end = start;
        let mut chunk_bytes = 0usize;
        while end < uncached.len() {
            let next_len = uncached[end].bytes.len();
            if end > start && chunk_bytes.saturating_add(next_len) > max_batch_bytes {
                break;
            }
            chunk_bytes = chunk_bytes.saturating_add(next_len);
            end += 1;
            if chunk_bytes >= max_batch_bytes {
                break;
            }
        }
        let slice = &uncached[start..end];
        let raw_blobs: Vec<&[u8]> = slice.iter().map(|entry| entry.bytes).collect();
        let results = index_blobs(launch, &raw_blobs, timeout)?;
        if results.len() != slice.len() {
            return Err(JoinError::Indexer(IndexerError::NoHello(
                "unexpected answer count from indexer".to_owned(),
            )));
        }
        let mut to_cache = Vec::new();
        for (entry, result) in slice.iter().zip(results) {
            if cache.is_some() && !entry.oids.is_empty() && result.should_cache() {
                for &oid in &entry.oids {
                    to_cache.push((BlobKey::current(oid), result.clone()));
                }
            }
            answers.push(Arc::new(result));
        }
        if let Some(cache) = cache
            && !to_cache.is_empty()
        {
            let _ = cache.insert_batch(to_cache);
        }
        start = end;
    }
    Ok(answers)
}

fn blob_to_file_symbols(path: &str, answer: &BlobIndex) -> Result<Option<FileSymbols>, JoinError> {
    match answer {
        BlobIndex::Symbols { symbols, .. } => {
            match FileSymbols::new(path.to_owned(), symbols.clone()) {
                Ok(file_symbols) => Ok(Some(file_symbols)),
                Err(SymbolError::Path(err)) => Err(JoinError::InvalidPath(err.to_string())),
                Err(_) => Ok(None),
            }
        }
        BlobIndex::Skipped(_) => Ok(None),
    }
}
