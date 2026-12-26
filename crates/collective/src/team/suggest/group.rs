//! Splits a weighted graph into groups with strong ties inside and weak ones
//! between them: the Louvain method (Blondel et al., 2008), which moves one
//! node at a time to the group where the modularity grows most, then does
//! the same with whole groups. Always in the same order, so the same graph
//! gives the same groups.

use std::collections::BTreeMap;

use super::links::Weights;

/// Rounds over every node before it stops, in case the gains get tiny.
const MAX_ROUNDS: usize = 50;
/// A smaller gain is only the error of the sums.
const MIN_GAIN: f64 = 1e-9;

/// The ties of each node, each one on both sides.
type Graph = Vec<BTreeMap<usize, f64>>;

/// The groups of the nodes `0..count` tied by `weights`.
pub fn groups(count: usize, weights: &Weights) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = (0..count).map(|node| vec![node]).collect();
    let mut graph: Graph = vec![BTreeMap::new(); count];
    for (&(a, b), &tie) in weights {
        graph[a].insert(b, tie);
        graph[b].insert(a, tie);
    }
    while let Some(group_of) = moved(&graph) {
        (groups, graph) = joined(&groups, &graph, &group_of);
    }
    for group in &mut groups {
        group.sort_unstable();
    }
    groups
}

/// The group of each node once no move helps, or `None` if none ever did.
fn moved(graph: &Graph) -> Option<Vec<usize>> {
    let degrees: Vec<f64> = graph.iter().map(|ties| ties.values().sum()).collect();
    let total: f64 = degrees.iter().sum();
    let mut group_of: Vec<usize> = (0..graph.len()).collect();
    let mut group_degrees = degrees.clone();
    let mut any = false;
    for _ in 0..MAX_ROUNDS {
        let mut again = false;
        for (node, ties) in graph.iter().enumerate() {
            let own = group_of[node];
            let mut to_group = BTreeMap::from([(own, 0.0)]);
            for (&other, tie) in ties.iter().filter(|(other, _)| **other != node) {
                *to_group.entry(group_of[other]).or_default() += tie;
            }
            group_degrees[own] -= degrees[node];
            let gain =
                |group: usize| to_group[&group] - degrees[node] * group_degrees[group] / total;
            let mut best = (own, gain(own));
            for &group in to_group.keys() {
                if gain(group) > best.1 + MIN_GAIN {
                    best = (group, gain(group));
                }
            }
            group_degrees[best.0] += degrees[node];
            group_of[node] = best.0;
            again |= best.0 != own;
        }
        any |= again;
        if !again {
            break;
        }
    }
    any.then_some(group_of)
}

/// Each group as one node, with the ties of all its nodes.
fn joined(groups: &[Vec<usize>], graph: &Graph, group_of: &[usize]) -> (Vec<Vec<usize>>, Graph) {
    let mut index = BTreeMap::new();
    for &group in group_of {
        let next = index.len();
        index.entry(group).or_insert(next);
    }
    let mut new_groups = vec![Vec::new(); index.len()];
    let mut new_graph: Graph = vec![BTreeMap::new(); index.len()];
    for (node, ties) in graph.iter().enumerate() {
        let to = index[&group_of[node]];
        new_groups[to].extend(&groups[node]);
        for (&other, tie) in ties {
            *new_graph[to].entry(index[&group_of[other]]).or_default() += tie;
        }
    }
    (new_groups, new_graph)
}
