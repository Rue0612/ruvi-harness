//! Bounded per-repository LRU cache of immutable committed tree symbol maps
//! (`TreeSymbols`), keyed by tree [`ObjectId`].
//!
//! Also keeps a small bounded `commit -> tree` lookup map so paginated
//! `repo_map` calls on an unchanged `HEAD` commit avoid even `cat-file`
//! round-trips while commits sharing a tree still hit the tree cache.

use std::mem::size_of;

use super::committed_cache::{
    CommittedTreeCache, CommittedTreeEntry, RepoCommittedTreeCaches, SharedCommittedTreeCache,
};
use super::lru::{ENTRY_OVERHEAD_BYTES, file_symbols_cost};
use super::tree::TreeSymbols;
use crate::git_reader::ObjectId;

/// Default byte budget per repository for cached committed tree symbol maps.
pub const DEFAULT_TREE_CACHE_BYTES: usize = 32 * 1024 * 1024;

impl CommittedTreeEntry for TreeSymbols {
    const DEFAULT_CAPACITY_BYTES: usize = DEFAULT_TREE_CACHE_BYTES;
    const SHARED_DEBUG_NAME: &'static str = "SharedTreeSymbolCache";
    const REPOS_DEBUG_NAME: &'static str = "RepoTreeSymbolCaches";

    fn tree_id(&self) -> ObjectId {
        self.tree
    }

    fn is_retryable(&self) -> bool {
        self.retryable
    }

    fn byte_cost(&self) -> usize {
        tree_cost(self)
    }
}

/// A byte-bounded least-recently-used cache of committed [`TreeSymbols`]
/// keyed by tree [`ObjectId`].
pub type TreeSymbolCache = CommittedTreeCache<TreeSymbols>;

/// Thread-safe [`TreeSymbolCache`] for one repository.
pub type SharedTreeSymbolCache = SharedCommittedTreeCache<TreeSymbols>;

/// Per-repository [`SharedTreeSymbolCache`] table, keyed by repository
/// objects directory.
pub type RepoTreeSymbolCaches = RepoCommittedTreeCaches<TreeSymbols>;

fn tree_cost(tree: &TreeSymbols) -> usize {
    let files: usize = tree
        .files
        .iter()
        .map(|(path, file)| size_of::<String>() + path.len() + file_symbols_cost(file))
        .sum();
    let skipped: usize = tree
        .skipped
        .iter()
        .map(|path| size_of::<String>() + path.len())
        .sum();
    ENTRY_OVERHEAD_BYTES + files + skipped
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::mem::size_of;

    use collective::cartography::symbol::{FileSymbols, LineSpan, SymbolKind, SymbolRecord};
    use collective::memory::anchor::TaggedHash;

    use super::{RepoTreeSymbolCaches, SharedTreeSymbolCache, TreeSymbols, tree_cost};
    use crate::cartography::lru::{ENTRY_OVERHEAD_BYTES, symbol_record_cost};
    use crate::git_reader::ObjectId;

    const HASH: &str =
        "sha256-ast1:3333333333333333333333333333333333333333333333333333333333333333";

    fn id(n: u8) -> ObjectId {
        ObjectId::parse(&format!("{n:02x}").repeat(20)).expect("oid")
    }

    #[test]
    fn tree_cost_accounts_for_files_symbols_and_skipped_paths() {
        let sym = SymbolRecord {
            qualname: "f".to_owned(),
            kind: SymbolKind::Fn,
            hash: TaggedHash::parse(HASH).expect("hash"),
            lines: LineSpan { start: 1, end: 2 },
        };
        let expected_sym_cost = symbol_record_cost(&sym);
        let path = "src/lib.rs";
        let skipped_path = "src/slow.rs";

        let mut files = BTreeMap::new();
        files.insert(
            path.to_owned(),
            FileSymbols::new(path.to_owned(), vec![sym]).expect("file symbols"),
        );
        let mut skipped = BTreeSet::new();
        skipped.insert(skipped_path.to_owned());

        let tree = TreeSymbols {
            tree: id(1),
            files,
            skipped,
            retryable: false,
        };

        let expected = ENTRY_OVERHEAD_BYTES
            + size_of::<String>()
            + path.len()
            + size_of::<FileSymbols>()
            + path.len()
            + expected_sym_cost
            + size_of::<String>()
            + skipped_path.len();
        assert_eq!(tree_cost(&tree), expected);
    }

    #[test]
    fn debug_formatting_matches_type_alias_names() {
        assert_eq!(
            format!("{:?}", SharedTreeSymbolCache::default()),
            "SharedTreeSymbolCache"
        );
        assert_eq!(
            format!("{:?}", RepoTreeSymbolCaches::default()),
            "RepoTreeSymbolCaches"
        );
    }
}
