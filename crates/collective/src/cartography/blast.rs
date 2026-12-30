//! Blast radius (design §4): the symbols that depend on a set of changed
//! symbols, by reverse reachability over `calls`, `references_type` and
//! `implements` edges, bounded by depth.
//!
//! `contains` edges are structure, not use: a changed method does not
//! change what its siblings do, so they are not followed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::graph::{Coverage, EdgeKind, NodeId, SymbolGraph};

/// Reverse hops followed when a caller names no depth: direct users, their
/// users, and one more ring.
pub const DEFAULT_BLAST_DEPTH: u32 = 3;
/// Most reverse hops a caller may ask for; deeper rings of a name-resolved
/// graph are mostly noise.
pub const MAX_BLAST_DEPTH: u32 = 16;

/// What a change may affect.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlastRadius {
    /// Each affected symbol (the changed ones excluded) and the fewest hops
    /// that reach it.
    pub affected: BTreeMap<NodeId, u32>,
    /// Affected symbols reached only through an ambiguous edge: they may
    /// not depend on the change at all.
    pub uncertain: BTreeSet<NodeId>,
    /// The graph's resolution counts, so callers see how much is missing.
    pub coverage: Coverage,
}

impl SymbolGraph {
    /// The symbols that depend on `changed`, at most `depth` hops away
    /// (capped at [`MAX_BLAST_DEPTH`]).
    #[must_use]
    pub fn blast_radius(&self, changed: &[NodeId], depth: u32) -> BlastRadius {
        let depth = depth.min(MAX_BLAST_DEPTH);
        let mut best: BTreeMap<NodeId, (u32, bool)> =
            changed.iter().map(|node| (*node, (0, true))).collect();
        let mut queue: VecDeque<NodeId> = changed.iter().copied().collect();
        while let Some(node) = queue.pop_front() {
            let (hops, certain) = best[&node];
            if hops >= depth {
                continue;
            }
            for edge in self.incoming(node) {
                if edge.kind == EdgeKind::Contains {
                    continue;
                }
                let next = (hops + 1, certain && !edge.ambiguous);
                match best.get_mut(&edge.from) {
                    Some(seen) if seen.0 < next.0 || (seen.0 == next.0 && seen.1 >= next.1) => {}
                    Some(seen) => *seen = next,
                    None => {
                        best.insert(edge.from, next);
                        queue.push_back(edge.from);
                    }
                }
            }
        }
        for node in changed {
            best.remove(node);
        }
        BlastRadius {
            uncertain: best
                .iter()
                .filter(|(_, (_, certain))| !certain)
                .map(|(node, _)| *node)
                .collect(),
            affected: best
                .into_iter()
                .map(|(node, (hops, _))| (node, hops))
                .collect(),
            coverage: self.coverage(),
        }
    }
}
