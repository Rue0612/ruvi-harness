//! What the standard library's types do to what they hold, for following a
//! value to the one a method is called on (design §4, Whose method).
//!
//! Short on purpose: a name that is missing only leaves a link unsure.

use super::refs::PRIMITIVE_TYPES;
use super::written::{SLICE, TUPLE};

/// Crates of the standard library.
const ROOTS: &[&str] = &["std", "core", "alloc"];
/// Types in sight without a `use`.
const PRELUDE: &[&str] = &["Box", "Option", "Result", "String", "Vec"];
/// Types whose methods are also those of what they hold.
const WRAPPERS: &[&str] = &[
    "Arc",
    "Box",
    "Cow",
    "LazyCell",
    "LazyLock",
    "MutexGuard",
    "Pin",
    "Rc",
    "Ref",
    "RefMut",
    "RwLockReadGuard",
    "RwLockWriteGuard",
];
/// Methods that are the wrapper's own, whatever it holds.
const OF_WRAPPERS: &[&str] = &["as_mut", "as_ref", "borrow", "borrow_mut", "clone"];
/// Types that hold values of their first argument.
const HOLDERS: &[&str] = &[
    SLICE,
    "BTreeSet",
    "BinaryHeap",
    "HashSet",
    "LinkedList",
    "Option",
    "Result",
    "Vec",
    "VecDeque",
];
/// Types that hold a value behind a lock or for later.
const CELLS: &[&str] = &["Mutex", "OnceCell", "OnceLock", "RefCell", "RwLock"];
/// Types that hold values of their second argument by their first.
const MAPS: &[&str] = &["BTreeMap", "HashMap"];

/// Methods of a holder that give the value itself.
const TAKE_OUT: &[&str] = &[
    "expect",
    "get_or_insert_with",
    "insert",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];
/// Methods of a holder that give another holder of the same values.
const KEEP: &[&str] = &[
    "as_deref",
    "as_deref_mut",
    "as_mut",
    "as_mut_slice",
    "as_ref",
    "as_slice",
    "back",
    "back_mut",
    "by_ref",
    "chain",
    "clone",
    "cloned",
    "copied",
    "drain",
    "filter",
    "find",
    "first",
    "first_mut",
    "front",
    "front_mut",
    "fuse",
    "get",
    "get_mut",
    "inspect",
    "into_iter",
    "iter",
    "iter_mut",
    "last",
    "last_mut",
    "map_err",
    "max_by_key",
    "min_by_key",
    "next",
    "next_back",
    "nth",
    "ok",
    "ok_or",
    "ok_or_else",
    "or",
    "or_else",
    "peek",
    "peekable",
    "pop",
    "pop_back",
    "pop_front",
    "replace",
    "rev",
    "rfind",
    "skip",
    "skip_while",
    "split_off",
    "take",
    "take_while",
    "to_owned",
    "to_vec",
];
/// Methods of a cell that give its value.
const OPEN: &[&str] = &["borrow", "borrow_mut", "get_or_init"];
/// Methods of a cell that may fail to give its value.
const TRY_OPEN: &[&str] = &[
    "get",
    "get_mut",
    "into_inner",
    "lock",
    "read",
    "try_lock",
    "write",
];
/// Methods of a map that may give one of its values.
const VALUE: &[&str] = &["get", "get_mut", "insert", "remove"];
/// Methods of a map that give all its values.
const VALUES: &[&str] = &["into_values", "values", "values_mut"];
/// Methods of a map's entry that give its value.
const ENTRY_VALUE: &[&str] = &["or_default", "or_insert", "or_insert_with"];

/// What a method of a standard type gives, of what the type holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gives {
    /// A holder of the same kind and values.
    Same,
    /// The value of this argument.
    Argument(usize),
    /// A holder of values of this argument.
    HolderOf(usize),
    /// The code doesn't say.
    Unknown,
}

/// Whether `root` starts the path of a standard type.
pub(super) fn is_std_root(root: &str) -> bool {
    ROOTS.contains(&root)
}

/// Whether `name` is a standard type with no `use` needed.
pub(super) fn is_in_prelude(name: &str) -> bool {
    PRELUDE.contains(&name) || PRIMITIVE_TYPES.contains(&name) || [SLICE, TUPLE].contains(&name)
}

/// Whether a method called on `name` may be one of what it holds.
pub(super) fn is_wrapper(name: &str) -> bool {
    WRAPPERS.contains(&name)
}

/// Whether every wrapper has a `method` of its own.
pub(super) fn is_of_wrappers(method: &str) -> bool {
    OF_WRAPPERS.contains(&method)
}

/// What `value?`, `value[0]` or `for x in value` gives for a standard type.
pub(super) fn held(name: &str) -> Gives {
    if HOLDERS.contains(&name) {
        Gives::Argument(0)
    } else {
        Gives::Unknown
    }
}

/// What `method` of the standard type `name` gives.
pub(super) fn given(name: &str, method: &str) -> Gives {
    let has = |list: &[&str]| list.contains(&method);
    if HOLDERS.contains(&name) {
        let single = matches!(name, "Option" | "Result");
        if single && has(TAKE_OUT) {
            return Gives::Argument(0);
        }
        if has(KEEP) {
            return Gives::Same;
        }
    } else if CELLS.contains(&name) {
        if has(OPEN) {
            return Gives::Argument(0);
        }
        if has(TRY_OPEN) {
            return Gives::HolderOf(0);
        }
    } else if MAPS.contains(&name) {
        if has(VALUE) || has(VALUES) {
            return Gives::HolderOf(1);
        }
        if method == "entry" {
            return Gives::Same;
        }
        if has(ENTRY_VALUE) {
            return Gives::Argument(1);
        }
    }
    Gives::Unknown
}
