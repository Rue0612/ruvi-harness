//! Where `find_uses` takes its links: the agent's worktree as it is now, the
//! same files as `repo_map` ([`WorktreeMap`]).
//!
//! Committed trees are cached per repository in
//! [`CartographyState::links`](crate::cartography::CartographyState::links)
//! with a lazily resolved `Arc<SymbolGraph>`, so repeated `find_uses` calls on
//! a clean worktree (or one with only non-Rust changes) return the cached
//! graph directly. Dirty worktrees memoize their overlaid `Arc<SymbolGraph>` on
//! [`WorktreeMap`] keyed by `(head, sorted dirty Rust paths, deleted flag,
//! SHA-256 content hash)` and assemble `FileInput<'_>` references directly from
//! the cached committed tree and dirty overlay without cloning committed files.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use collective::cartography::graph::{FileInput, SymbolGraph};
use collective::cartography::names::CrateNames;
use sha2::{Digest, Sha256};

use crate::agent_find_uses::{ProjectUses, UsesSource};
use crate::cartography::{
    BlobIndex, CommittedLinks, DEFAULT_BLOB_TIMEOUT, FileIndex, RUST_SOURCE_SUFFIX,
    SharedTreeLinksCache, SkipCause, TreeIndex, file_index, index_tree_with,
};
use crate::git_reader::ObjectId;
use crate::supervisor::Supervisor;
use crate::supervisor_surgical_map::{MapBackend, WorktreeMap, current_status};

/// Content signature of the dirty Rust files in a worktree for a given `HEAD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DirtyUsesKey {
    head: Option<String>,
    /// Sorted by path: `(path, content_sha256)`. `None` means deleted.
    entries: Vec<(String, Option<[u8; 32]>)>,
}

/// Memoized dirty worktree `find_uses` graph shared across clones of one
/// [`WorktreeMap`].
#[derive(Clone, Debug)]
pub(crate) struct CachedWorktreeUses {
    key: DirtyUsesKey,
    uses: ProjectUses,
}

impl CachedWorktreeUses {
    pub(crate) const fn new(key: DirtyUsesKey, uses: ProjectUses) -> Self {
        Self { key, uses }
    }

    pub(crate) fn get(&self, key: &DirtyUsesKey) -> Option<ProjectUses> {
        (self.key == *key).then(|| self.uses.clone())
    }
}

/// Resolves committed tree links for `commit`, hitting `cache` by commit OID
/// and then by tree OID before opening the parser helper and indexing the tree.
///
/// Cache locks are never held across Git reads or parser subprocess execution.
pub(crate) fn resolve_committed_links<R>(
    cache: &SharedTreeLinksCache,
    commit: ObjectId,
    open_reader: impl FnOnce() -> R,
    tree_of: impl FnOnce(&mut R, ObjectId) -> Result<ObjectId, String>,
    index_tree: impl FnOnce(&mut R, ObjectId) -> Result<TreeIndex, String>,
) -> Result<Arc<CommittedLinks>, String> {
    if let Some(cached) = cache.get_by_commit(&commit) {
        return Ok(cached);
    }
    let mut reader = open_reader();
    let tree = tree_of(&mut reader, commit)?;
    if let Some(cached) = cache.get(&tree) {
        cache.record_commit_tree(commit, tree);
        return Ok(cached);
    }
    let index = index_tree(&mut reader, tree)?;
    Ok(cache.insert(Some(commit), CommittedLinks::from_tree(index)))
}

impl Supervisor {
    /// The symbols of the Rust files `commit` has, and what each one names,
    /// from the shared per-repository cache when it was asked before.
    ///
    /// # Errors
    /// When git or the parser helper can't read them.
    pub(crate) fn links_at(
        &self,
        objects: &[PathBuf],
        commit: ObjectId,
    ) -> Result<Arc<CommittedLinks>, String> {
        let links_cache = self.cartography.links.for_repo(&objects[0]);
        resolve_committed_links(
            &links_cache,
            commit,
            || self.shared_object_reader(objects),
            |reader, commit| {
                reader
                    .request(|reader| reader.tree_of(commit))
                    .map_err(|err| err.to_string())
            },
            |reader, tree| {
                let sandbox = self.indexer_sandbox()?;
                index_tree_with(
                    reader,
                    &self.cartography.blobs,
                    &|| sandbox.command(),
                    DEFAULT_BLOB_TIMEOUT,
                    tree,
                )
                .map_err(|err| err.to_string())
            },
        )
    }
}

impl UsesSource for WorktreeMap {
    fn uses(&self) -> Result<ProjectUses, String> {
        worktree_uses(self)
    }
}

/// The links of the committed files, with the changed ones as they are now.
/// The names of the crates come from the committed manifests.
pub(crate) fn worktree_uses<B: MapBackend>(backend: &B) -> Result<ProjectUses, String> {
    let status = current_status(backend)?;
    let mut deleted = Vec::new();
    let mut present = Vec::new();
    for change in &status.changes {
        if !change.path.ends_with(RUST_SOURCE_SUFFIX) {
            continue;
        }
        if change.deleted {
            deleted.push(change.path.clone());
        } else {
            present.push(change.path.as_str());
        }
    }

    // Fast path: clean worktree or only non-Rust files changed.
    if deleted.is_empty() && present.is_empty() {
        return match &status.head {
            Some(head) => {
                let committed = backend.committed_links(head)?;
                Ok(ProjectUses {
                    graph: committed.graph(),
                    unindexed: committed.unindexed,
                })
            }
            None => Ok(ProjectUses::default()),
        };
    }

    let mut texts = Vec::new();
    let mut unreadable = Vec::new();
    if !present.is_empty() {
        for (path, read) in present.iter().zip(backend.read_dirty(&present)) {
            match read {
                Ok(read) => texts.push(read),
                Err(_) => unreadable.push((*path).to_owned()),
            }
        }
    }

    let cache_key = unreadable.is_empty().then(|| {
        let mut entries = Vec::with_capacity(deleted.len() + texts.len());
        for path in &deleted {
            entries.push((path.clone(), None));
        }
        for (path, text) in &texts {
            let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
            entries.push((path.clone(), Some(digest)));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        DirtyUsesKey {
            head: status.head.clone(),
            entries,
        }
    });

    if let Some(ref key) = cache_key
        && let Some(cached) = backend.cached_dirty_uses(key)
    {
        return Ok(cached);
    }

    let committed = match &status.head {
        Some(head) => Some(backend.committed_links(head)?),
        None => None,
    };

    let (overlay, dirty_retryable) = build_dirty_overlay(backend, deleted, unreadable, texts)?;
    let uses = build_overlaid_uses(committed.as_deref(), &overlay);

    let committed_retryable = committed.as_ref().is_some_and(|links| links.retryable);
    if let Some(key) = cache_key
        && !dirty_retryable
        && !committed_retryable
    {
        backend.store_dirty_uses(key, uses.clone());
    }
    Ok(uses)
}

fn build_dirty_overlay<B: MapBackend>(
    backend: &B,
    deleted: Vec<String>,
    unreadable: Vec<String>,
    texts: Vec<(String, String)>,
) -> Result<(BTreeMap<String, Option<FileIndex>>, bool), String> {
    let mut overlay = BTreeMap::new();
    for path in deleted {
        overlay.insert(path, None);
    }
    for path in unreadable {
        overlay.insert(path, Some(FileIndex::Skipped(SkipCause::Crashed)));
    }
    let mut retryable = false;
    if !texts.is_empty() {
        let blobs: Vec<&[u8]> = texts.iter().map(|(_, text)| text.as_bytes()).collect();
        let answers = backend.index_dirty(&blobs)?;
        for ((path, _), answer) in texts.into_iter().zip(answers) {
            if matches!(answer, BlobIndex::Skipped(cause) if !cause.is_deterministic()) {
                retryable = true;
            }
            let index = file_index(path.clone(), &answer);
            overlay.insert(path, Some(index));
        }
    }
    Ok((overlay, retryable))
}

/// Assembles `FileInput<'_>` references directly from `committed` and `overlay`
/// in sorted path order without cloning committed [`FileIndex`] entries.
pub(crate) fn build_overlaid_uses(
    committed: Option<&CommittedLinks>,
    overlay: &BTreeMap<String, Option<FileIndex>>,
) -> ProjectUses {
    let empty_files = BTreeMap::new();
    let empty_crates = CrateNames::new();
    let (committed_files, crates) = match committed {
        Some(links) => (&links.index.files, &links.index.crates),
        None => (&empty_files, &empty_crates),
    };
    let mut inputs: Vec<FileInput<'_>> = Vec::with_capacity(committed_files.len() + overlay.len());
    let mut unindexed = 0;

    let mut base = committed_files.iter().peekable();
    let mut dirty = overlay.iter().peekable();
    loop {
        match (base.peek(), dirty.peek()) {
            (Some(&(b_path, b_file)), Some(&(d_path, d_entry))) => match b_path.cmp(d_path) {
                Ordering::Less => {
                    push_file(&mut inputs, &mut unindexed, b_file);
                    base.next();
                }
                Ordering::Greater => {
                    if let Some(file) = d_entry {
                        push_file(&mut inputs, &mut unindexed, file);
                    }
                    dirty.next();
                }
                Ordering::Equal => {
                    if let Some(file) = d_entry {
                        push_file(&mut inputs, &mut unindexed, file);
                    }
                    base.next();
                    dirty.next();
                }
            },
            (Some(&(_, b_file)), None) => {
                push_file(&mut inputs, &mut unindexed, b_file);
                base.next();
            }
            (None, Some(&(_, d_entry))) => {
                if let Some(file) = d_entry {
                    push_file(&mut inputs, &mut unindexed, file);
                }
                dirty.next();
            }
            (None, None) => break,
        }
    }

    ProjectUses {
        graph: Arc::new(SymbolGraph::build_with_crates(&inputs, crates)),
        unindexed,
    }
}

fn push_file<'a>(inputs: &mut Vec<FileInput<'a>>, unindexed: &mut usize, file: &'a FileIndex) {
    match file {
        FileIndex::Symbols { symbols, refs } => inputs.push((symbols, refs)),
        FileIndex::Skipped(_) => *unindexed += 1,
    }
}

#[cfg(test)]
#[path = "supervisor_find_uses_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "supervisor_find_uses_cache_tests.rs"]
mod cache_tests;
