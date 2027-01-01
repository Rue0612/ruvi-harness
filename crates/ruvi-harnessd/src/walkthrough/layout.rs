//! Budget, order, edges and the final `ui/flow/open` parameters.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use collective::cartography::graph::{Coverage, EdgeKind, NodeId, SymbolGraph};
use serde_json::{Value, json};

use crate::mutation::is_function;
use crate::proofs::PROOFS_TAG;

use super::change_line::{change_card, counted, summary_card, verb};
use super::hidden::HAS_HIDDEN;
use super::map_keys::actions;
use super::node_id::dir_node_id;
use super::runs::{self, HAS_RUNS};
use super::{
    Cohort, FLOW_TITLE, Item, MAX_FLOW_EDGES, MAX_FLOW_NODES, MAX_NODE_BODY_CHARS,
    MAX_NODE_TITLE_CHARS, SUMMARY_NODE_ID, SYMBOLS_FIELD, SameCode, Status, WalkthroughInput,
    add_line, clip, file_cohort, file_node_id, node_of, not_for_sure,
};

/// Whole-change facts for the summary node.
pub(crate) struct Facts<'a> {
    pub blast: usize,
    pub uncertain: usize,
    pub coverage: Coverage,
    pub held: &'a [(String, String)],
    /// Names the files that run on their own, or empty.
    pub runs: String,
}

/// How far the nodes were collapsed to fit the budget.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Symbols,
    Files,
    Directories,
}

/// One drawn edge, prerequisite first.
struct FlowEdge {
    from: usize,
    to: usize,
    label: &'static str,
}

/// The links between the nodes.
#[derive(Default)]
struct Links {
    /// The sure ones. Ruvi hangs a box from the first one that reaches it,
    /// so an unsure one here would look like a fact.
    edges: Vec<FlowEdge>,
    /// What an item may need, by name alone: its index, then theirs.
    unsure: BTreeMap<usize, Vec<usize>>,
}

pub(crate) fn flow(
    input: &WalkthroughInput<'_>,
    items: Vec<Item>,
    held: &BTreeMap<&str, &str>,
    facts: &Facts<'_>,
) -> Value {
    let total = items.len();
    let mutable = items
        .iter()
        .any(|item| item.status != Status::Removed && item.key.as_ref().is_some_and(is_function));
    // Room for the summary node.
    let room = MAX_FLOW_NODES - 1;
    let (mut items, level) = if items.len() <= room {
        (items, Level::Symbols)
    } else {
        let files = collapse(items, ToOwned::to_owned, false);
        if files.len() <= room {
            (files, Level::Files)
        } else {
            let mut dirs = collapse(files, |path| dir_of(path).to_owned(), true);
            // What doesn't fit is never a risk while something else is.
            dirs.sort_by_key(|dir| (!dir.risk, !dir.untested));
            dirs.truncate(room);
            (dirs, Level::Directories)
        }
    };
    let Links { mut edges, unsure } = if level == Level::Symbols {
        links(input, &items)
    } else {
        Links::default()
    };
    for (item, maybe) in unsure {
        let line = may_use(maybe.iter().map(|&i| &items[i]));
        add_line(&mut items[item].body, &line);
    }
    let order = order(&items, &edges);
    edges.sort_by_key(|e| items[e.from].cohort != items[e.to].cohort);
    let dropped = edges.len().saturating_sub(MAX_FLOW_EDGES);
    edges.truncate(MAX_FLOW_EDGES);
    let size = format!(
        "{} · {}",
        counted(total, "change"),
        counted(input.files.len(), "file")
    );
    let summary = summary(level, dropped, facts);
    let mut nodes = vec![json!({
        "id": SUMMARY_NODE_ID,
        "title": FLOW_TITLE,
        "body": clip(&summary, MAX_NODE_BODY_CHARS),
        "kind": "explain",
        "card": summary_card(&size, runs::count(input.files)),
        "target": { "kind": "none" },
    })];
    nodes.extend(order.iter().map(|&i| node_json(&items[i], held)));
    let edges: Vec<Value> = edges
        .iter()
        .map(|e| {
            let style = if items[e.to].risk { "risk" } else { "default" };
            json!({ "from": items[e.from].id, "to": items[e.to].id, "label": e.label, "style": style })
        })
        .collect();
    let symbols: serde_json::Map<String, Value> = items
        .iter()
        .filter_map(|item| {
            let key = item.key.as_ref()?;
            Some((
                item.id.clone(),
                json!({ "path": key.path, "qualname": key.qualname, "kind": key.kind }),
            ))
        })
        .collect();
    json!({
        "title": FLOW_TITLE,
        "nodes": nodes,
        "edges": edges,
        "active": SUMMARY_NODE_ID,
        "mode": "map",
        "actions": actions(mutable),
        "filters": [
            { "id": Status::Added.tag(), "label": "Added", "style": Status::Added.style() },
            { "id": Status::Changed.tag(), "label": "Changed", "style": Status::Changed.style() },
            { "id": Status::Removed.tag(), "label": "Removed", "style": Status::Removed.style() },
            { "id": RISK_TAG, "label": "Risks", "style": "risk" },
            { "id": PROOFS_TAG, "label": "Proofs", "style": "ok" },
        ],
        (SYMBOLS_FIELD): symbols,
    })
}

/// Most names that [`may_use`] writes.
const MAX_MAYBE_NAMES: usize = 3;

/// Says what a symbol may use, when the code doesn't say which.
fn may_use<'a>(maybe: impl ExactSizeIterator<Item = &'a Item>) -> String {
    let more = maybe.len().saturating_sub(MAX_MAYBE_NAMES);
    let names = maybe.take(MAX_MAYBE_NAMES).map(|item| {
        let name = item.key.as_ref().map_or(&item.title, |key| &key.qualname);
        name.as_str()
    });
    let mut names = names.collect::<Vec<_>>().join(" or ");
    if more > 0 {
        names = format!("{names} or {more} more");
    }
    format!("May use {names}: only the name says so.")
}

/// Filter tag of risk nodes.
const RISK_TAG: &str = "risk";

/// Where `item` is in the review. Ruvi finds its changes by its lines
/// (0-based there), so that each node asks about its own.
fn review_target(item: &Item) -> Value {
    let mut target = json!({ "kind": "review", "file": item.path });
    if let Some(lines) = item.lines {
        target["line"] = json!(lines.start.saturating_sub(1));
        target["endLine"] = json!(lines.end.saturating_sub(1));
        if item.status == Status::Removed {
            target["side"] = json!("old");
        }
    }
    target
}

fn node_json(item: &Item, held: &BTreeMap<&str, &str>) -> Value {
    let kind = if item.risk {
        "risk"
    } else if item.same == Some(SameCode::Cosmetic) {
        "tip"
    } else {
        "explain"
    };
    let mut body = item.body.clone();
    let why_held = held.get(item.path.as_str());
    let target = match why_held {
        Some(why) => {
            add_line(&mut body, &format!("Not in the review: {why}."));
            json!({ "kind": "none" })
        }
        None => review_target(item),
    };
    let mut tags: Vec<&str> = std::iter::once(item.status)
        .chain(item.also.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(Status::tag)
        .collect();
    if item.risk || item.untested {
        tags.push(RISK_TAG);
    }
    json!({
        "id": item.id,
        "title": clip(&item.title, MAX_NODE_TITLE_CHARS),
        "body": clip(&body, MAX_NODE_BODY_CHARS),
        "kind": kind,
        "target": target,
        "card": change_card(item, why_held.is_none()),
        "group": item.cohort.label(),
        "tags": tags,
    })
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(".", |(dir, _)| dir)
}

/// One node per `group_of(path)`, in first-seen order.
fn collapse(items: Vec<Item>, group_of: impl Fn(&str) -> String, dirs: bool) -> Vec<Item> {
    let mut groups: Vec<(String, Vec<Item>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for item in items {
        let group = group_of(&item.path);
        let index = *at.entry(group.clone()).or_insert_with(|| {
            groups.push((group, Vec::new()));
            groups.len() - 1
        });
        groups[index].1.push(item);
    }
    groups
        .into_iter()
        .map(|(group, members)| merged(group, &members, dirs))
        .collect()
}

fn merged(group: String, members: &[Item], dirs: bool) -> Item {
    let statuses: BTreeSet<Status> = members
        .iter()
        .flat_map(|m| std::iter::once(m.status).chain(m.also.iter().copied()))
        .collect();
    let count = |s: Status| members.iter().filter(|m| m.status == s).count();
    let what = if dirs { "files or symbols" } else { "symbols" };
    let hidden = members.iter().any(|m| m.hidden);
    let runs = members.iter().find_map(|m| m.runs);
    let body = format!(
        "{}{}{} added, {} changed, {} removed {what}.",
        if hidden { HAS_HIDDEN } else { "" },
        runs.map_or("", |runs| if dirs { HAS_RUNS } else { runs.sentence() }),
        count(Status::Added),
        count(Status::Changed),
        count(Status::Removed)
    );
    let mut statuses = statuses.into_iter();
    let status = statuses.next().unwrap_or(Status::Changed);
    Item {
        id: if dirs {
            dir_node_id(&group)
        } else {
            file_node_id(&group)
        },
        title: if dirs {
            format!("{group}/")
        } else {
            group.clone()
        },
        cohort: file_cohort(&group),
        risk: members.iter().any(|m| m.risk),
        untested: members.iter().any(|m| m.untested),
        same: members
            .first()
            .and_then(|first| first.same)
            .filter(|same| members.iter().all(|m| m.same == Some(*same))),
        hidden,
        runs,
        body,
        status,
        also: statuses.collect(),
        path: group,
        lines: None,
        node: None,
        key: None,
    }
}

/// Edges between shown symbols, prerequisite first, without duplicates.
fn links(input: &WalkthroughInput<'_>, items: &[Item]) -> Links {
    let mut head: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut base: BTreeMap<NodeId, usize> = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        match (item.status, item.node) {
            (Status::Removed, Some(node)) => {
                base.insert(node, i);
            }
            (_, Some(node)) => {
                head.insert(node, i);
                if let Some(old) = item.key.as_ref().and_then(|k| node_of(input.base, k)) {
                    base.insert(old, i);
                }
            }
            _ => {}
        }
    }
    let removed = |i: usize| items[i].status == Status::Removed;
    let mut seen = BTreeSet::new();
    let mut out = Links::default();
    let mut take = |graph: &SymbolGraph, map: &BTreeMap<NodeId, usize>, need_removed: bool| {
        let mut matched = Vec::new();
        for (&from, &dependent) in map {
            for (edge_index, edge) in graph.outgoing_indexed(from) {
                let Some(&prerequisite) = map.get(&edge.to) else {
                    continue;
                };
                if dependent == prerequisite || edge.kind == EdgeKind::Contains {
                    continue;
                }
                if need_removed && !removed(dependent) && !removed(prerequisite) {
                    continue;
                }
                let rank = (edge.ambiguous, edge_index);
                matched.push((rank, prerequisite, dependent, edge.kind));
            }
        }
        // Sure ones first: one between two symbols settles it.
        matched.sort_unstable_by_key(|&(rank, ..)| rank);
        for ((unsure, _), prerequisite, dependent, kind) in matched {
            if !seen.insert((prerequisite, dependent)) {
                continue;
            }
            if unsure {
                let maybe = out.unsure.entry(dependent).or_default();
                maybe.push(prerequisite);
                continue;
            }
            let label = match kind {
                EdgeKind::Implements => "implemented by",
                _ if items[dependent].cohort == Cohort::TestsDocs => "verified by",
                _ => "used by",
            };
            out.edges.push(FlowEdge {
                from: prerequisite,
                to: dependent,
                label,
            });
        }
    };
    take(input.head, &head, false);
    take(input.base, &base, true);
    out
}

/// Item indexes by cohort, prerequisites first inside a cohort; ties and
/// cycles by path, then line.
fn order(items: &[Item], edges: &[FlowEdge]) -> Vec<usize> {
    let mut blockers = vec![0usize; items.len()];
    let mut next: Vec<Vec<usize>> = vec![Vec::new(); items.len()];
    for e in edges {
        if items[e.from].cohort == items[e.to].cohort {
            blockers[e.to] += 1;
            next[e.from].push(e.to);
        }
    }
    let rank = |i: usize| {
        (
            items[i].cohort,
            items[i].path.clone(),
            items[i].lines.map(|l| l.start),
            i,
        )
    };
    let mut left: BTreeSet<_> = (0..items.len()).map(rank).collect();
    let mut ready: BTreeSet<_> = (0..items.len())
        .filter(|&i| blockers[i] == 0)
        .map(rank)
        .collect();
    let mut out = Vec::with_capacity(items.len());
    while let Some(first) = left.first().cloned() {
        // Take the first ready item of the lowest cohort still left; a
        // cycle leaves none ready, so its first item goes anyway.
        let pick = ready
            .iter()
            .find(|r| r.0 == first.0)
            .cloned()
            .unwrap_or(first);
        ready.remove(&pick);
        left.remove(&pick);
        let i = pick.3;
        out.push(i);
        for &j in &next[i] {
            blockers[j] = blockers[j].saturating_sub(1);
            if blockers[j] == 0 && left.contains(&rank(j)) {
                ready.insert(rank(j));
            }
        }
    }
    out
}

/// The facts of the whole change, one per line, the most important first.
fn summary(level: Level, dropped: usize, facts: &Facts<'_>) -> String {
    let mut text = facts.runs.trim_end().to_owned();
    if !facts.held.is_empty() {
        let held: Vec<String> = facts
            .held
            .iter()
            .map(|(path, why)| format!("{path} ({why})"))
            .collect();
        add_line(
            &mut text,
            &format!("Not in the review: {}.", held.join(", ")),
        );
    }
    if facts.blast > 0 {
        let sure = not_for_sure(facts.uncertain);
        let outside = format!(
            "{} outside the change {} on it{sure}.",
            counted(facts.blast, "symbol"),
            verb(facts.blast, "depends", "depend"),
        );
        add_line(&mut text, &outside);
    }
    match level {
        Level::Symbols => {}
        Level::Files => add_line(&mut text, "Shown as one node per file."),
        Level::Directories => add_line(&mut text, "Shown as one node per directory."),
    }
    if dropped > 0 {
        add_line(
            &mut text,
            &format!("{} not shown.", counted(dropped, "link")),
        );
    }
    let c = facts.coverage;
    let unsure = c.ambiguous + c.unresolved;
    if unsure > 0 {
        let names = counted(c.resolved + unsure, "name");
        let map = format!(
            "The map could follow {} of {names} in the code.",
            c.resolved
        );
        add_line(&mut text, &map);
    }
    text
}
