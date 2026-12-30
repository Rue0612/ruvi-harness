//! The symbols of one tree: list its Rust files, parse the blobs the cache
//! does not hold, and pair each path with its blob's answer.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use collective::cartography::graph::SymbolGraph;
use collective::cartography::names::CrateNames;
use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::FileSymbols;
use ruvi_harness_sandbox::Launch;

use super::batch::{BlobIndex, IndexerError, SkipCause, index_blobs};
use super::build_code::BuildCode;
use super::cache::{BlobKey, SharedBlobCache};
use super::manifest::{MANIFEST_NAME, MAX_MANIFESTS, crate_name};
use crate::git_reader::{
    BlobRead, GitReadError, GitReader, ObjectId, SharedReader, Skipped, TreeFile, TreeListing,
};

/// Paths that end with this are indexed (Rust only in v1, design §8).
pub const RUST_SOURCE_SUFFIX: &str = ".rs";
/// Blob bytes sent to one helper batch at most, so indexing a large tree
/// never holds all of its sources in memory at once.
pub const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;

/// What one file of a tree yields.
#[derive(Clone, Debug)]
pub enum FileIndex {
    /// Its checked symbols.
    Symbols {
        /// The checked symbols.
        symbols: FileSymbols,
        /// Their raw references and the file's imports.
        refs: FileRefs,
    },
    /// No symbols; why.
    Skipped(SkipCause),
}

/// The symbols of one committed tree, without references, manifests, or
/// build code.
#[derive(Clone, Debug)]
pub struct TreeSymbols {
    /// The indexed tree.
    pub tree: ObjectId,
    /// Every indexed Rust file, sorted by path.
    pub files: BTreeMap<String, FileSymbols>,
    /// Committed Rust paths that could not be indexed.
    pub skipped: BTreeSet<String>,
    /// Whether a path was skipped for a reason that may pass, such as a
    /// missed deadline, so indexing the tree again may find more.
    pub retryable: bool,
}

/// The symbols of one tree.
#[derive(Clone, Debug)]
pub struct TreeIndex {
    /// The indexed tree.
    pub tree: ObjectId,
    /// Every Rust file, by path.
    pub files: BTreeMap<String, FileIndex>,
    /// The names its crates give themselves.
    pub crates: CrateNames,
    /// What cargo runs while it builds them.
    pub build_code: BuildCode,
    /// Regular files that are not Rust sources.
    pub other_files: usize,
    /// Entries the tree listing left out.
    pub skipped: Skipped,
}

impl TreeIndex {
    /// The resolved symbol graph of the indexed files (skipped files have
    /// no nodes; names that pointed into them count as unresolved).
    #[must_use]
    pub fn graph(&self) -> SymbolGraph {
        graph_of(&self.files, &self.crates)
    }
}

/// The resolved symbol graph of `files`, by path, in the crates `crates`
/// names.
pub(crate) fn graph_of(files: &BTreeMap<String, FileIndex>, crates: &CrateNames) -> SymbolGraph {
    let inputs: Vec<_> = files
        .values()
        .filter_map(|file| match file {
            FileIndex::Symbols { symbols, refs } => Some((symbols, refs)),
            FileIndex::Skipped(_) => None,
        })
        .collect();
    SymbolGraph::build_with_crates(&inputs, crates)
}

/// Why a tree could not be indexed.
#[derive(Debug, thiserror::Error)]
pub enum TreeIndexError {
    /// Reading the tree or a blob failed.
    #[error(transparent)]
    Git(#[from] GitReadError),
    /// The helper could not run.
    #[error(transparent)]
    Indexer(#[from] IndexerError),
}

/// Confined repository object access needed to index a tree.
pub(crate) trait TreeReader {
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError>;
    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError>;
}

impl TreeReader for GitReader {
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        Self::list_tree(self, tree)
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        Self::read_blob(self, blob)
    }
}

impl<R, O> TreeReader for SharedReader<R, O>
where
    R: TreeReader,
    O: Fn() -> Result<R, GitReadError>,
{
    fn list_tree(&mut self, tree: ObjectId) -> Result<TreeListing, GitReadError> {
        self.request(|reader| reader.list_tree(tree))
    }

    fn read_blob(&mut self, blob: ObjectId) -> Result<BlobRead, GitReadError> {
        self.request(|reader| reader.read_blob(blob))
    }
}

/// What indexing a tree uses.
pub struct Indexer<'a, L> {
    /// Confined access to the repository's objects.
    pub reader: &'a mut GitReader,
    /// Answers kept from earlier trees, shared across concurrent callers.
    pub cache: &'a SharedBlobCache,
    /// Makes one confined helper process
    /// ([`IndexerSandbox::command`](super::IndexerSandbox::command)).
    pub launch: &'a dyn Fn() -> L,
    /// Deadline of each helper answer.
    pub timeout: Duration,
}

/// Indexes the Rust files of `tree`, parsing only blobs the cache lacks.
///
/// The shared cache lock is acquired only for in-memory batch lookups and
/// inserts, never across git or parser subprocess I/O.
///
/// # Errors
///
/// A [`TreeIndexError`] when git or the helper fails as a whole. A single
/// blob the helper cannot handle is a [`FileIndex::Skipped`], not an error.
pub fn index_tree<L: Launch>(
    indexer: &mut Indexer<'_, L>,
    tree: ObjectId,
) -> Result<TreeIndex, TreeIndexError> {
    index_tree_with(
        indexer.reader,
        indexer.cache,
        indexer.launch,
        indexer.timeout,
        tree,
    )
}

/// Indexes only the symbols of the Rust files in `tree`, skipping manifest
/// reads and reference cloning.
///
/// Reuses the shared [`SharedBlobCache`] so blobs parsed here or by
/// [`index_tree`] are parsed once.
///
/// # Errors
///
/// A [`TreeIndexError`] when git or the helper fails as a whole. A single
/// blob the helper cannot handle is recorded in [`TreeSymbols::skipped`].
pub(crate) fn index_tree_symbols<R: TreeReader, L: Launch>(
    reader: &mut R,
    cache: &SharedBlobCache,
    launch: &dyn Fn() -> L,
    timeout: Duration,
    tree: ObjectId,
) -> Result<TreeSymbols, TreeIndexError> {
    let listing = reader.list_tree(tree)?;
    let rust: Vec<TreeFile> = listing
        .files
        .into_iter()
        .filter(|file| file.path.ends_with(RUST_SOURCE_SUFFIX))
        .collect();
    let answers = resolve_rust_blobs(reader, cache, launch, timeout, &rust)?;
    let mut files = BTreeMap::new();
    let mut skipped = BTreeSet::new();
    let mut retryable = false;
    for file in rust {
        let parsed = answers.get(&file.blob).and_then(|answer| {
            retryable |= !should_cache(answer);
            let BlobIndex::Symbols { symbols, .. } = answer.as_ref() else {
                return None;
            };
            FileSymbols::new(file.path.clone(), symbols.clone()).ok()
        });
        match parsed {
            Some(symbols) => {
                files.insert(file.path, symbols);
            }
            None => {
                skipped.insert(file.path);
            }
        }
    }
    Ok(TreeSymbols {
        tree,
        files,
        skipped,
        retryable,
    })
}

/// Like [`index_tree`], with a reader that others may share.
pub(crate) fn index_tree_with<R: TreeReader, L: Launch>(
    reader: &mut R,
    cache: &SharedBlobCache,
    launch: &dyn Fn() -> L,
    timeout: Duration,
    tree: ObjectId,
) -> Result<TreeIndex, TreeIndexError> {
    let listing = reader.list_tree(tree)?;
    let (rust, other): (Vec<_>, Vec<_>) = listing
        .files
        .into_iter()
        .partition(|file| file.path.ends_with(RUST_SOURCE_SUFFIX));
    let answers = resolve_rust_blobs(reader, cache, launch, timeout, &rust)?;
    let (crates, build_code) = read_manifests(reader, &other)?;
    let files = rust
        .into_iter()
        .map(|file| {
            // Every blob got an answer above; a missing one would still fail
            // closed.
            let index = answers
                .get(&file.blob)
                .map_or(FileIndex::Skipped(SkipCause::Crashed), |answer| {
                    file_index(file.path.clone(), answer)
                });
            (file.path, index)
        })
        .collect();
    Ok(TreeIndex {
        tree,
        files,
        crates,
        build_code,
        other_files: other.len(),
        skipped: listing.skipped,
    })
}

fn resolve_rust_blobs<R: TreeReader, L: Launch>(
    reader: &mut R,
    cache: &SharedBlobCache,
    launch: &dyn Fn() -> L,
    timeout: Duration,
    rust: &[TreeFile],
) -> Result<HashMap<ObjectId, Arc<BlobIndex>>, TreeIndexError> {
    let mut seen = HashSet::new();
    let unique: Vec<ObjectId> = rust
        .iter()
        .map(|file| file.blob)
        .filter(|&blob| seen.insert(blob))
        .collect();
    let keys: Vec<BlobKey> = unique.iter().map(|&blob| BlobKey::current(blob)).collect();
    let cached = cache.get_batch(&keys);
    let mut answers = HashMap::with_capacity(unique.len());
    let mut missing = Vec::new();
    for (blob, hit) in unique.into_iter().zip(cached) {
        match hit {
            Some(index) => {
                answers.insert(blob, index);
            }
            None => missing.push(blob),
        }
    }
    parse_missing(reader, cache, launch, timeout, &missing, &mut answers)?;
    Ok(answers)
}

/// The name of each crate among `files`, by directory, and what a build
/// runs. A manifest that is too large or in an unusual form gives no name.
fn read_manifests<R: TreeReader>(
    reader: &mut R,
    files: &[TreeFile],
) -> Result<(CrateNames, BuildCode), GitReadError> {
    let mut build_code = BuildCode::default();
    let mut crates = CrateNames::new();
    let manifests = files.iter().filter_map(|file| {
        let dir = file.path.strip_suffix(MANIFEST_NAME)?;
        let dir = if dir.is_empty() {
            dir
        } else {
            dir.strip_suffix('/')?
        };
        Some((dir, file.blob))
    });
    for (dir, blob) in manifests.take(MAX_MANIFESTS) {
        if let BlobRead::Bytes(bytes) = reader.read_blob(blob)? {
            build_code.add(dir, &bytes);
            if let Some(name) = crate_name(&bytes) {
                crates.insert(dir.to_owned(), name);
            }
        }
    }
    Ok((crates, build_code))
}

/// Reads and parses `missing` in batches of at most [`MAX_BATCH_BYTES`],
/// recording each answer in the cache (when worth keeping) and in `answers`.
fn parse_missing<R: TreeReader, L: Launch>(
    reader: &mut R,
    cache: &SharedBlobCache,
    launch: &dyn Fn() -> L,
    timeout: Duration,
    missing: &[ObjectId],
    answers: &mut HashMap<ObjectId, Arc<BlobIndex>>,
) -> Result<(), TreeIndexError> {
    let mut batch: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    let mut too_large: Vec<(BlobKey, BlobIndex)> = Vec::new();
    let mut batch_bytes = 0;
    for &blob in missing {
        match reader.read_blob(blob)? {
            BlobRead::TooLarge { .. } => {
                too_large.push((
                    BlobKey::current(blob),
                    BlobIndex::Skipped(SkipCause::TooLarge),
                ));
            }
            BlobRead::Bytes(bytes) => {
                batch_bytes += bytes.len();
                batch.push((blob, bytes));
                if batch_bytes >= MAX_BATCH_BYTES {
                    flush(cache, launch, timeout, answers, &mut batch)?;
                    batch_bytes = 0;
                }
            }
        }
    }
    flush(cache, launch, timeout, answers, &mut batch)?;
    for (key, index) in cache.insert_batch(too_large) {
        answers.insert(key.blob, index);
    }
    Ok(())
}

fn flush<L: Launch>(
    cache: &SharedBlobCache,
    launch: &dyn Fn() -> L,
    timeout: Duration,
    answers: &mut HashMap<ObjectId, Arc<BlobIndex>>,
    batch: &mut Vec<(ObjectId, Vec<u8>)>,
) -> Result<(), TreeIndexError> {
    if batch.is_empty() {
        return Ok(());
    }
    let blobs: Vec<&[u8]> = batch.iter().map(|(_, bytes)| bytes.as_slice()).collect();
    let results = index_blobs(launch, &blobs, timeout)?;
    let mut to_cache = Vec::new();
    for ((blob, _), result) in batch.drain(..).zip(results) {
        if should_cache(&result) {
            to_cache.push((BlobKey::current(blob), result));
        } else {
            answers.insert(blob, Arc::new(result));
        }
    }
    for (key, index) in cache.insert_batch(to_cache) {
        answers.insert(key.blob, index);
    }
    Ok(())
}

const fn should_cache(index: &BlobIndex) -> bool {
    match index {
        BlobIndex::Symbols { .. } => true,
        BlobIndex::Skipped(cause) => cause.is_deterministic(),
    }
}

/// One file's view of its blob's answer. The path was checked by the tree
/// listing; [`FileSymbols::new`] checks it again with the records.
pub(crate) fn file_index(path: String, answer: &BlobIndex) -> FileIndex {
    match answer {
        BlobIndex::Symbols { symbols, refs } => FileSymbols::new(path, symbols.clone()).map_or(
            FileIndex::Skipped(SkipCause::InvalidSymbols),
            |symbols| FileIndex::Symbols {
                symbols,
                refs: refs.clone(),
            },
        ),
        BlobIndex::Skipped(cause) => FileIndex::Skipped(*cause),
    }
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
