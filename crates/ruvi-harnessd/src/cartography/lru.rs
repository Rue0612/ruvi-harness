//! Shared bounded least-recently-used cache and helpers for cartography caches.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::mem::size_of;
use std::sync::{Mutex, MutexGuard, PoisonError};

use collective::cartography::refs::{FileRefs, Import, SymbolRef};
use collective::cartography::symbol::{FileSymbols, SymbolRecord};
use collective::cartography::written::{Receiver, Start, Step, Written, WrittenType};

/// Bytes counted for every cached entry on top of its payload (key, map slots,
/// and shared pointer).
pub(super) const ENTRY_OVERHEAD_BYTES: usize = 128;

/// Estimated bytes of one [`SymbolRecord`] including its owned strings.
pub(super) fn symbol_record_cost(record: &SymbolRecord) -> usize {
    size_of::<SymbolRecord>() + record.qualname.len() + record.hash.as_str().len()
}

/// Estimated bytes of one [`FileSymbols`] including its struct size, path, and
/// symbol records.
pub(super) fn file_symbols_cost(file: &FileSymbols) -> usize {
    let symbols: usize = file.symbols().iter().map(symbol_record_cost).sum();
    size_of::<FileSymbols>() + file.path().len() + symbols
}

/// Estimated bytes of one [`FileRefs`] including its references, imports, and
/// path segments.
pub(super) fn file_refs_cost(refs: &FileRefs) -> usize {
    let references: usize = refs
        .refs
        .iter()
        .map(|r| {
            let on = r.on.as_ref().map_or(0, receiver_cost);
            size_of::<SymbolRef>() + path_cost(&r.path) + on
        })
        .sum();
    let imports: usize = refs
        .imports
        .iter()
        .map(|i| size_of::<Import>() + i.scope.len() + i.alias.len() + path_cost(&i.path))
        .sum();
    let written: usize = refs
        .written
        .iter()
        .map(|w| size_of::<Written>() + w.field.len() + type_cost(&w.ty))
        .sum();
    references + imports + written
}

/// Estimated bytes of what a method is called on, beside its own size.
fn receiver_cost(on: &Receiver) -> usize {
    let start = match &on.start {
        Some(Start::Type(ty)) => type_cost(ty),
        Some(Start::Item(path)) => path_cost(path),
        None => 0,
    };
    let steps = on.steps.iter().map(|step| {
        let name = match step {
            Step::Field(name) | Step::Method(name) => name.len(),
            Step::Inner => 0,
        };
        size_of::<Step>() + name
    });
    start + steps.sum::<usize>()
}

/// Estimated bytes of a written type, beside its own size.
fn type_cost(ty: &WrittenType) -> usize {
    let args = ty.args.iter();
    let args = args.map(|arg| size_of::<WrittenType>() + type_cost(arg));
    path_cost(&ty.path) + args.sum::<usize>()
}

/// Estimated bytes of one path: its segment headers and text.
fn path_cost(path: &[String]) -> usize {
    path.iter()
        .map(|segment| size_of::<String>() + segment.len())
        .sum()
}

/// Acquires `mutex`, recovering the inner value if a thread panicked while
/// holding it.
pub(crate) fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct LruEntry<V> {
    value: V,
    cost: usize,
    last_use: u64,
}

/// A least-recently-used map bounded by an arbitrary per-entry cost (bytes or
/// entry count).
pub(super) struct BoundedLru<K, V> {
    capacity: usize,
    used: usize,
    clock: u64,
    entries: HashMap<K, LruEntry<V>>,
    by_use: BTreeMap<u64, K>,
}

impl<K, V> BoundedLru<K, V> {
    /// An empty cache holding at most `capacity` cost units.
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            used: 0,
            clock: 0,
            entries: HashMap::new(),
            by_use: BTreeMap::new(),
        }
    }

    /// Number of cached entries.
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is cached.
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total cost currently held.
    pub(super) const fn used(&self) -> usize {
        self.used
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }
}

impl<K, V> BoundedLru<K, V>
where
    K: Clone + Eq + Hash,
{
    /// Returns the cached value for `key`, marking it most recently used.
    pub(super) fn get(&mut self, key: &K) -> Option<&V> {
        let now = self.tick();
        let entry = self.entries.get_mut(key)?;
        self.by_use.remove(&entry.last_use);
        entry.last_use = now;
        self.by_use.insert(now, key.clone());
        Some(&entry.value)
    }

    /// Inserts `value` for `key` with the given `cost`, replacing any earlier
    /// entry and evicting least-recently-used entries until `used <= capacity`.
    ///
    /// If `cost > capacity`, any existing entry for `key` is removed and the
    /// new entry is not kept, leaving all other entries untouched.
    pub(super) fn insert(&mut self, key: K, value: V, cost: usize) {
        self.remove(&key);
        if cost > self.capacity {
            return;
        }
        let now = self.tick();
        self.entries.insert(
            key.clone(),
            LruEntry {
                value,
                cost,
                last_use: now,
            },
        );
        self.by_use.insert(now, key);
        self.used += cost;
        while self.used > self.capacity {
            let Some((_, oldest)) = self.by_use.pop_first() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.used -= entry.cost;
            }
        }
    }

    /// Removes `key` if present and subtracts its cost from `used`.
    pub(super) fn remove(&mut self, key: &K) {
        if let Some(entry) = self.entries.remove(key) {
            self.by_use.remove(&entry.last_use);
            self.used -= entry.cost;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BoundedLru;

    #[test]
    fn promotes_recency_on_get() {
        let mut lru = BoundedLru::new(20);
        lru.insert(1_u8, "a", 10);
        lru.insert(2_u8, "b", 10);

        // Touch key 1 so key 2 becomes least recently used.
        assert_eq!(lru.get(&1), Some(&"a"));

        lru.insert(3_u8, "c", 10);
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.used(), 20);
        assert_eq!(lru.get(&1), Some(&"a"));
        assert_eq!(lru.get(&2), None);
        assert_eq!(lru.get(&3), Some(&"c"));
    }

    #[test]
    fn replacement_updates_cost_accounting() {
        let mut lru = BoundedLru::new(100);
        lru.insert("k", 1_u32, 40);
        assert_eq!(lru.len(), 1);
        assert_eq!(lru.used(), 40);

        lru.insert("k", 2_u32, 15);
        assert_eq!(lru.len(), 1);
        assert_eq!(lru.used(), 15);
        assert_eq!(lru.get(&"k"), Some(&2));
    }

    #[test]
    fn oversized_entry_is_rejected_and_removes_stale_key() {
        let mut lru = BoundedLru::new(20);
        lru.insert(1_u8, "a", 10);
        lru.insert(2_u8, "b", 10);

        // Oversized new key does not evict existing entries.
        lru.insert(3_u8, "big", 25);
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.used(), 20);
        assert_eq!(lru.get(&3), None);

        // Oversized update for an existing key removes the stale entry while
        // leaving other entries intact.
        lru.insert(1_u8, "too-big", 25);
        assert_eq!(lru.len(), 1);
        assert_eq!(lru.used(), 10);
        assert_eq!(lru.get(&1), None);
        assert_eq!(lru.get(&2), Some(&"b"));
    }

    #[test]
    fn count_bounded_eviction_keeps_most_recent_entries() {
        let mut lru = BoundedLru::new(3);
        assert!(lru.is_empty());

        for k in 0_u8..5 {
            lru.insert(k, u16::from(k) * 10, 1);
        }

        assert_eq!(lru.len(), 3);
        assert_eq!(lru.used(), 3);
        assert_eq!(lru.get(&0), None);
        assert_eq!(lru.get(&1), None);
        assert_eq!(lru.get(&2), Some(&20));
        assert_eq!(lru.get(&3), Some(&30));
        assert_eq!(lru.get(&4), Some(&40));
    }
}
