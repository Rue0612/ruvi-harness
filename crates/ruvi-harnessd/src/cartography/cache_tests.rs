//! The blob cache keeps recent answers within its byte budget.

use collective::cartography::refs::{FileRefs, Import, RefKind, SymbolRef};
use collective::cartography::symbol::{LineSpan, SymbolKind, SymbolRecord};
use collective::memory::anchor::TaggedHash;

use super::{BlobCache, BlobIndex, BlobKey, SkipCause};
use crate::git_reader::ObjectId;

/// A valid `sha256-ast1` hash for test records.
const HASH: &str = "sha256-ast1:0000000000000000000000000000000000000000000000000000000000000000";

fn key(n: u8) -> BlobKey {
    let hex = format!("{n:02x}").repeat(20);
    BlobKey::current(ObjectId::parse(&hex).unwrap())
}

fn symbols(count: usize) -> BlobIndex {
    let record = SymbolRecord {
        qualname: "Store::put".to_owned(),
        kind: SymbolKind::Method,
        hash: TaggedHash::parse(HASH).unwrap(),
        lines: LineSpan { start: 1, end: 2 },
    };
    BlobIndex::Symbols {
        symbols: vec![record; count],
        refs: FileRefs::default(),
    }
}

/// The byte cost the cache charges for `index`, measured on an empty cache.
fn charged(index: BlobIndex) -> usize {
    let mut cache = BlobCache::new(usize::MAX);
    cache.insert(key(0), index);
    cache.used_bytes()
}

#[test]
fn answers_what_was_stored() {
    let mut cache = BlobCache::new(usize::MAX);
    cache.insert(key(1), symbols(2));
    cache.insert(key(2), BlobIndex::Skipped(SkipCause::Crashed));
    assert_eq!(*cache.get(&key(1)).unwrap(), symbols(2));
    assert_eq!(
        *cache.get(&key(2)).unwrap(),
        BlobIndex::Skipped(SkipCause::Crashed)
    );
    assert_eq!(cache.get(&key(3)), None);
    assert_eq!(cache.len(), 2);
}

/// Over budget, the least recently *used* entry goes, not the oldest insert.
#[test]
fn evicts_the_least_recently_used() {
    let one = charged(symbols(1));
    let mut cache = BlobCache::new(2 * one);
    cache.insert(key(1), symbols(1));
    cache.insert(key(2), symbols(1));
    assert!(cache.get(&key(1)).is_some());
    cache.insert(key(3), symbols(1));
    assert!(cache.get(&key(2)).is_none());
    assert!(cache.get(&key(1)).is_some());
    assert!(cache.get(&key(3)).is_some());
    assert_eq!(cache.used_bytes(), 2 * one);
}

/// Bigger answers cost more, so the budget really is about bytes.
#[test]
fn charges_by_size() {
    assert!(charged(symbols(10)) > charged(symbols(1)));
    assert!(charged(symbols(1)) > charged(BlobIndex::Skipped(SkipCause::TooLarge)));
    let BlobIndex::Symbols {
        symbols: records, ..
    } = symbols(1)
    else {
        unreachable!()
    };
    let with_refs = BlobIndex::Symbols {
        symbols: records,
        refs: FileRefs {
            refs: vec![SymbolRef {
                from: 0,
                kind: RefKind::Calls,
                path: vec!["save".to_owned()],
            }],
            imports: vec![Import {
                scope: String::new(),
                alias: "Map".to_owned(),
                path: vec!["std".to_owned(), "collections".to_owned()],
            }],
        },
    };
    assert!(charged(with_refs) > charged(symbols(1)));
}

/// Replacing an entry does not count it twice.
#[test]
fn replacing_keeps_the_accounting() {
    let mut cache = BlobCache::new(usize::MAX);
    cache.insert(key(1), symbols(3));
    cache.insert(key(1), symbols(1));
    assert_eq!(cache.len(), 1);
    assert_eq!(cache.used_bytes(), charged(symbols(1)));
}

/// An answer larger than the whole budget is returned but not kept, and
/// does not push anything else out.
#[test]
fn oversized_answer_is_not_kept() {
    let small = charged(symbols(1));
    let mut cache = BlobCache::new(small);
    cache.insert(key(1), symbols(1));
    let big = cache.insert(key(2), symbols(100));
    assert_eq!(*big, symbols(100));
    assert!(cache.get(&key(2)).is_none());
    assert!(cache.get(&key(1)).is_some());
}

/// Only a missed deadline is not worth remembering.
#[test]
fn only_timeouts_are_not_deterministic() {
    assert!(!SkipCause::TimedOut.is_deterministic());
    assert!(SkipCause::Crashed.is_deterministic());
    assert!(SkipCause::TooLarge.is_deterministic());
}
