//! The per-blob symbol cache (`docs/cartography-design.md` §5): in memory
//! only, keyed purely by content, least recently used entries evicted by
//! byte size.
//!
//! A blob's symbols depend only on its bytes, the hash scheme and the parser
//! pin, so agent worktrees of one repository share almost every entry, and a
//! new tree re-parses only the blobs it changed.

use std::fmt;
use std::mem::size_of;
use std::sync::{Arc, Mutex, MutexGuard};

use collective::cartography::ast1::{AST1_PARSER_PIN, AST1_SCHEME};
use collective::cartography::refs::{Import, SymbolRef};

use super::batch::BlobIndex;
use super::lru::{BoundedLru, ENTRY_OVERHEAD_BYTES, lock_or_recover, symbol_record_cost};
use crate::git_reader::ObjectId;

/// Default byte budget of one cache. A 100 kLOC repository indexes to a few
/// MiB of records, so this holds many trees' worth of distinct blobs.
pub const DEFAULT_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// What a cached answer depends on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlobKey {
    /// Hash scheme of the symbol hashes.
    pub scheme: &'static str,
    /// Exact parser release.
    pub parser: &'static str,
    /// The blob.
    pub blob: ObjectId,
}

impl BlobKey {
    /// The key of `blob` for the scheme and parser this build speaks.
    #[must_use]
    pub const fn current(blob: ObjectId) -> Self {
        Self {
            scheme: AST1_SCHEME,
            parser: AST1_PARSER_PIN,
            blob,
        }
    }
}

/// A least-recently-used map from blobs to their [`BlobIndex`], bounded by
/// an estimate of the bytes it holds.
pub struct BlobCache {
    entries: BoundedLru<BlobKey, Arc<BlobIndex>>,
}

impl BlobCache {
    /// An empty cache holding at most about `capacity` bytes.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: BoundedLru::new(capacity),
        }
    }

    /// The cached answer for `key`, now the most recently used.
    pub fn get(&mut self, key: &BlobKey) -> Option<Arc<BlobIndex>> {
        self.entries.get(key).map(Arc::clone)
    }

    /// Stores `index` for `key` (replacing any earlier answer) and evicts
    /// the least recently used entries until the cache fits. An answer
    /// larger than the whole budget is answered but not kept.
    pub fn insert(&mut self, key: BlobKey, index: BlobIndex) -> Arc<BlobIndex> {
        let index = Arc::new(index);
        let bytes = cost(&index);
        self.entries.insert(key, Arc::clone(&index), bytes);
        index
    }

    /// Number of cached blobs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Estimated bytes held.
    #[must_use]
    pub const fn used_bytes(&self) -> usize {
        self.entries.used()
    }
}

/// Estimated bytes of one answer: its records, references, imports and
/// their strings.
fn cost(index: &BlobIndex) -> usize {
    let records = match index {
        BlobIndex::Symbols { symbols, refs } => {
            let symbols: usize = symbols.iter().map(symbol_record_cost).sum();
            let references: usize = refs
                .refs
                .iter()
                .map(|r| size_of::<SymbolRef>() + path_cost(&r.path))
                .sum();
            let imports: usize = refs
                .imports
                .iter()
                .map(|i| size_of::<Import>() + i.scope.len() + i.alias.len() + path_cost(&i.path))
                .sum();
            symbols + references + imports
        }
        BlobIndex::Skipped(_) => 0,
    };
    ENTRY_OVERHEAD_BYTES + records
}

/// Estimated bytes of one path: its segment headers and text.
fn path_cost(path: &[String]) -> usize {
    path.iter()
        .map(|segment| size_of::<String>() + segment.len())
        .sum()
}

/// One [`BlobCache`] shared by every review the daemon prepares, so a turn
/// re-parses only the blobs it changed.
///
/// The internal lock is held only for in-memory lookups and inserts—never
/// across git or parser subprocess I/O—so cache hits do not wait behind active
/// indexing runs.
#[derive(Clone)]
pub struct SharedBlobCache(Arc<Mutex<BlobCache>>);

impl Default for SharedBlobCache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_BYTES)
    }
}

impl SharedBlobCache {
    /// An empty shared cache holding at most about `capacity` bytes.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self(Arc::new(Mutex::new(BlobCache::new(capacity))))
    }

    /// Looks up every key in one lock acquisition, updating recency for hits.
    #[must_use]
    pub fn get_batch(&self, keys: &[BlobKey]) -> Vec<Option<Arc<BlobIndex>>> {
        if keys.is_empty() {
            return Vec::new();
        }
        let mut cache = self.lock();
        keys.iter().map(|key| cache.get(key)).collect()
    }

    /// Inserts every `(key, index)` pair in one lock acquisition and returns
    /// the stored pointers in the same order.
    #[must_use]
    pub fn insert_batch(
        &self,
        entries: Vec<(BlobKey, BlobIndex)>,
    ) -> Vec<(BlobKey, Arc<BlobIndex>)> {
        if entries.is_empty() {
            return Vec::new();
        }
        let mut cache = self.lock();
        entries
            .into_iter()
            .map(|(key, index)| {
                let stored = cache.insert(key, index);
                (key, stored)
            })
            .collect()
    }

    /// Number of cached blobs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether nothing is cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Estimated bytes held.
    #[must_use]
    pub fn used_bytes(&self) -> usize {
        self.lock().used_bytes()
    }

    /// Acquires the inner cache lock, recovering from a poisoned mutex.
    fn lock(&self) -> MutexGuard<'_, BlobCache> {
        // A panic while indexing leaves the cache usable: entries are
        // inserted whole.
        lock_or_recover(&self.0)
    }
}

impl fmt::Debug for SharedBlobCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedBlobCache")
    }
}

#[cfg(test)]
mod tests {
    use super::{BlobIndex, BlobKey, DEFAULT_CACHE_BYTES, SharedBlobCache};
    use crate::cartography::SkipCause;
    use crate::git_reader::ObjectId;

    #[test]
    fn shared_cache_recovers_from_poisoned_mutex() {
        let cache = SharedBlobCache::new(DEFAULT_CACHE_BYTES);
        let key = BlobKey::current(ObjectId::parse(&"ab".repeat(20)).expect("object id"));
        let _ = cache.insert_batch(vec![(key, BlobIndex::Skipped(SkipCause::Crashed))]);

        let poisoned = cache.clone();
        let handle = std::thread::spawn(move || {
            let _guard = poisoned.0.lock().expect("lock before panic");
            panic!("simulated panic while holding inner lock");
        });
        assert!(handle.join().is_err());

        assert_eq!(cache.len(), 1);
        let hits = cache.get_batch(&[key]);
        assert_eq!(
            hits[0].as_deref(),
            Some(&BlobIndex::Skipped(SkipCause::Crashed))
        );
    }
}
