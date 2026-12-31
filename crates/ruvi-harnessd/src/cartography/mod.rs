//! Code cartography in the daemon (`docs/cartography-design.md`, Wave 1.1):
//! the confined parser helper runs and the per-blob symbol cache.
//!
//! The daemon never parses source itself (decision 0009). It reads committed
//! blobs with the confined [`git_reader`](crate::git_reader), sends them to
//! `ruvi-harness-indexer` running in the sandbox ([`IndexerSandbox`]), checks
//! every answer as untrusted ([`index_blobs`]), and keeps the results in
//! memory, keyed by content ([`BlobCache`]). [`index_tree`] puts the three
//! together for one tree, with the crate names its manifests give.
//!
//! Fail closed: a blob the helper skips, crashes on, or does not answer in
//! time yields no symbols. A crash or a missed deadline costs only that blob;
//! the rest of the batch goes to a fresh helper process.

mod batch;
mod build_code;
mod cache;
mod helper;
mod links_cache;
mod lru;
mod manifest;
pub mod stubs;
mod tree;
mod tree_cache;

pub use self::batch::{BlobIndex, DEFAULT_BLOB_TIMEOUT, IndexerError, SkipCause, index_blobs};
pub use self::build_code::BuildCode;
pub use self::cache::{BlobCache, BlobKey, DEFAULT_CACHE_BYTES, SharedBlobCache};
pub use self::helper::{
    INDEXER_CPU_SECS, INDEXER_NOFILE, INDEXER_PROGRAM_NAME, IndexerSandbox, find_indexer,
};
pub use self::links_cache::{
    CommittedLinks, DEFAULT_LINKS_CACHE_BYTES, RepoTreeLinksCaches, SharedTreeLinksCache,
    TreeLinksCache,
};
pub(crate) use self::lru::lock_or_recover;
#[cfg(test)]
pub(crate) use self::tree::TreeReader;
pub use self::tree::{
    FileIndex, Indexer, MAX_BATCH_BYTES, RUST_SOURCE_SUFFIX, TreeIndex, TreeIndexError,
    TreeSymbols, index_tree,
};
pub(crate) use self::tree::{file_index, index_tree_symbols, index_tree_with};
pub use self::tree_cache::{
    DEFAULT_TREE_CACHE_BYTES, RepoTreeSymbolCaches, SharedTreeSymbolCache, TreeSymbolCache,
};

/// Shared cartography caches and confined per-repository git readers held by
/// the supervisor.
#[derive(Clone, Debug, Default)]
pub(crate) struct CartographyState {
    /// Per-blob parsed symbols and references shared across reviews and maps.
    pub(crate) blobs: SharedBlobCache,
    /// Bounded per-repository LRU caches of symbols-only committed trees.
    pub(crate) trees: RepoTreeSymbolCaches,
    /// Bounded per-repository LRU caches of committed tree links and graphs.
    pub(crate) links: RepoTreeLinksCaches,
    /// Shared confined git readers, one per repository.
    pub(crate) readers: crate::git_reader::SharedGitReaders,
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod cache_tests;
