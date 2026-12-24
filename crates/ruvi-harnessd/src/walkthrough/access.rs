//! What a changed function newly reaches outside the program
//! (`docs/reviewer-design.md` §1): processes, the network, file writes and
//! environment variables, by name and at 0 tokens.

use std::collections::BTreeSet;

use collective::cartography::ambient::Ambient;
use collective::cartography::graph::{NodeId, SymbolGraph};

/// Opens the sentence.
pub const NEW_ACCESS: &str = "New here:";

/// The words for one kind of access.
const fn words(access: Ambient) -> &'static str {
    match access {
        Ambient::Process => "starts processes",
        Ambient::Network => "uses the network",
        Ambient::FileWrite => "writes files",
        Ambient::Environment => "uses environment variables",
    }
}

/// The sentence for what `now` reaches and `before`, its old version, did
/// not; `None` when there is nothing new.
#[must_use]
pub fn new_access(
    head: &SymbolGraph,
    now: NodeId,
    base: &SymbolGraph,
    before: Option<NodeId>,
) -> Option<String> {
    let old: BTreeSet<Ambient> = before
        .into_iter()
        .flat_map(|node| base.ambient(node))
        .collect();
    let new: Vec<&str> = head
        .ambient(now)
        .filter(|access| !old.contains(access))
        .map(words)
        .collect();
    (!new.is_empty()).then(|| format!("{NEW_ACCESS} {}.", new.join(", ")))
}
