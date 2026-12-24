//! The symbols of one tree: list its Rust files, parse the blobs the cache
//! does not hold, and pair each path with its blob's answer.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use collective::cartography::graph::SymbolGraph;
use collective::cartography::names::CrateNames;
use collective::cartography::refs::FileRefs;
use collective::cartography::symbol::FileSymbols;

use super::batch::{BlobIndex, IndexerError, SkipCause, index_blobs};
use super::build_code::BuildCode;
use super::cache::{BlobCache, BlobKey};
use super::manifest::{MANIFEST_NAME, MAX_MANIFESTS, crate_name};
use crate::git_reader::{BlobRead, GitReadError, GitReader, ObjectId, Skipped, TreeFile};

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
        let inputs: Vec<_> = self
            .files
            .values()
            .filter_map(|file| match file {
                FileIndex::Symbols { symbols, refs } => Some((symbols, refs)),
                FileIndex::Skipped(_) => None,
            })
            .collect();
        SymbolGraph::build_with_crates(&inputs, &self.crates)
    }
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

/// What indexing a tree uses.
pub struct Indexer<'a> {
    /// Confined access to the repository's objects.
    pub reader: &'a mut GitReader,
    /// Answers kept from earlier trees.
    pub cache: &'a mut BlobCache,
    /// Makes one confined helper process
    /// ([`IndexerSandbox::command`](super::IndexerSandbox::command)).
    pub launch: &'a dyn Fn() -> Command,
    /// Deadline of each helper answer.
    pub timeout: Duration,
}

/// Indexes the Rust files of `tree`, parsing only blobs the cache lacks.
///
/// # Errors
///
/// A [`TreeIndexError`] when git or the helper fails as a whole. A single
/// blob the helper cannot handle is a [`FileIndex::Skipped`], not an error.
pub fn index_tree(indexer: &mut Indexer<'_>, tree: ObjectId) -> Result<TreeIndex, TreeIndexError> {
    let listing = indexer.reader.list_tree(tree)?;
    let (rust, other): (Vec<_>, Vec<_>) = listing
        .files
        .into_iter()
        .partition(|file| file.path.ends_with(RUST_SOURCE_SUFFIX));
    let mut answers = HashMap::new();
    let mut missing = Vec::new();
    let mut seen = HashSet::new();
    for file in &rust {
        if !seen.insert(file.blob) {
            continue;
        }
        match indexer.cache.get(&BlobKey::current(file.blob)) {
            Some(index) => {
                answers.insert(file.blob, index);
            }
            None => missing.push(file.blob),
        }
    }
    parse_missing(indexer, &missing, &mut answers)?;
    let (crates, build_code) = read_manifests(indexer.reader, &other)?;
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

/// The name of each crate among `files`, by directory, and what a build
/// runs. A manifest that is too large or in an unusual form gives no name.
fn read_manifests(
    reader: &mut GitReader,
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
fn parse_missing(
    indexer: &mut Indexer<'_>,
    missing: &[ObjectId],
    answers: &mut HashMap<ObjectId, Arc<BlobIndex>>,
) -> Result<(), TreeIndexError> {
    let mut batch: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    let mut batch_bytes = 0;
    for &blob in missing {
        match indexer.reader.read_blob(blob)? {
            BlobRead::TooLarge { .. } => {
                record(
                    indexer,
                    answers,
                    blob,
                    BlobIndex::Skipped(SkipCause::TooLarge),
                );
            }
            BlobRead::Bytes(bytes) => {
                batch_bytes += bytes.len();
                batch.push((blob, bytes));
                if batch_bytes >= MAX_BATCH_BYTES {
                    flush(indexer, answers, &mut batch)?;
                    batch_bytes = 0;
                }
            }
        }
    }
    flush(indexer, answers, &mut batch)
}

fn flush(
    indexer: &mut Indexer<'_>,
    answers: &mut HashMap<ObjectId, Arc<BlobIndex>>,
    batch: &mut Vec<(ObjectId, Vec<u8>)>,
) -> Result<(), TreeIndexError> {
    if batch.is_empty() {
        return Ok(());
    }
    let blobs: Vec<&[u8]> = batch.iter().map(|(_, bytes)| bytes.as_slice()).collect();
    let results = index_blobs(indexer.launch, &blobs, indexer.timeout)?;
    for ((blob, _), result) in batch.drain(..).zip(results) {
        record(indexer, answers, blob, result);
    }
    Ok(())
}

fn record(
    indexer: &mut Indexer<'_>,
    answers: &mut HashMap<ObjectId, Arc<BlobIndex>>,
    blob: ObjectId,
    index: BlobIndex,
) {
    let keep = match &index {
        BlobIndex::Symbols { .. } => true,
        BlobIndex::Skipped(cause) => cause.is_deterministic(),
    };
    let index = if keep {
        indexer.cache.insert(BlobKey::current(blob), index)
    } else {
        Arc::new(index)
    };
    answers.insert(blob, index);
}

/// One file's view of its blob's answer. The path was checked by the tree
/// listing; [`FileSymbols::new`] checks it again with the records.
fn file_index(path: String, answer: &BlobIndex) -> FileIndex {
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
