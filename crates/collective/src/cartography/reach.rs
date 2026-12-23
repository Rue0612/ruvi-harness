//! Forward reachability over `calls`: what a set of symbols may run. The
//! mirror of [`blast`](super::blast), which walks towards the callers.
//!
//! Only calls count. A test that names a type runs none of its methods, so
//! `references_type` and `implements` edges are not followed.

use std::collections::{BTreeMap, HashMap, VecDeque};

use super::graph::{Edge, EdgeKind, NodeId, SymbolGraph};

impl SymbolGraph {
    /// Every symbol `roots` may call, directly or not, and whether some
    /// chain of calls gets there without an ambiguous name. The roots are in
    /// the answer, as certain.
    #[must_use]
    pub fn called_from(&self, roots: &[NodeId]) -> BTreeMap<NodeId, bool> {
        let mut outgoing: HashMap<NodeId, Vec<&Edge>> = HashMap::new();
        for edge in self.edges().iter().filter(|e| e.kind == EdgeKind::Calls) {
            outgoing.entry(edge.from).or_default().push(edge);
        }
        let mut reached: BTreeMap<NodeId, bool> = roots.iter().map(|node| (*node, true)).collect();
        // Certain chains first, so a later ambiguous one never hides them.
        for certain in [true, false] {
            let mut queue: VecDeque<NodeId> = reached.keys().copied().collect();
            while let Some(node) = queue.pop_front() {
                for edge in outgoing.get(&node).into_iter().flatten() {
                    if (certain && edge.ambiguous) || reached.contains_key(&edge.to) {
                        continue;
                    }
                    reached.insert(edge.to, certain);
                    queue.push_back(edge.to);
                }
            }
        }
        reached
    }
}
