//! The ids of the walkthrough's nodes. Later updates, such as test proofs,
//! find a node by its id, so the same thing always gets the same one.

use collective::cartography::arch_diff::SymbolKey;
use sha2::{Digest, Sha256};

use crate::review::hex;

/// Characters of a node id Ruvi takes. It refuses the whole map for one more.
pub const MAX_NODE_ID_CHARS: usize = 80;
/// Bytes of a hash in an id: enough that no two names share one, and two of
/// them fit.
const HASH_BYTES: usize = 16;

/// The id of a symbol's node.
#[must_use]
pub fn symbol_node_id(key: &SymbolKey) -> String {
    node_id("sym", &key.path, &format!(":{}:{}", key.qualname, key.kind))
}

/// The id of a file's node.
#[must_use]
pub fn file_node_id(path: &str) -> String {
    node_id("file", path, "")
}

/// The id of the node of a directory.
pub(super) fn dir_node_id(path: &str) -> String {
    node_id("dir", path, "")
}

/// Whether the node `id` is one of the file `path`, or of a symbol in it.
#[must_use]
pub(crate) fn names_file(id: &str, path: &str) -> bool {
    id.contains(path) || id.contains(&hash(path))
}

/// The names themselves when Ruvi takes them, or else a hash of each: `#`
/// keeps the two apart. Ruvi drops control characters, which would leave two
/// names equal.
fn node_id(kind: &str, path: &str, symbol: &str) -> String {
    let whole = format!("{kind}:{path}{symbol}");
    if whole.chars().count() <= MAX_NODE_ID_CHARS && !whole.contains(char::is_control) {
        return whole;
    }
    format!("{kind}#{}:{}", hash(path), hash(symbol))
}

fn hash(name: &str) -> String {
    hex(&Sha256::digest(name)[..HASH_BYTES])
}
