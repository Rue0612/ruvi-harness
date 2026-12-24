//! A review walkthrough at 0 tokens (`docs/walkthrough-design.md` §3): the
//! changed symbols and files of a turn, grouped into five cohorts, ordered
//! prerequisite first, as Ruvi `ui/flow/open` parameters.
//!
//! Review targets carry `file` but no `review`: the plugin opens the review
//! first and writes its id into every `review` target before opening the
//! flow.

mod access;
mod cohort;
mod hidden;
mod layout;
mod moves;
mod runs;
mod test_reach;

use self::access::new_access;
pub use self::cohort::{Cohort, UI_PATH_SEGMENTS, file_cohort, is_risk_path, symbol_cohort};
use self::moves::Moves;
pub use self::runs::{Runs, runs_by_path};
use self::test_reach::{NO_TEST_FOUND, TestReach};

use std::collections::{BTreeMap, BTreeSet};

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::blast::DEFAULT_BLAST_DEPTH;
use collective::cartography::graph::{EdgeKind, NodeId, SymbolGraph};
use collective::cartography::symbol::{LineSpan, SymbolKind};
use serde_json::Value;

use crate::review::HiddenLine;

/// Nodes Ruvi draws in one flow.
pub const MAX_FLOW_NODES: usize = 64;
/// Edges Ruvi draws in one flow.
pub const MAX_FLOW_EDGES: usize = 128;
/// Characters of a node title Ruvi keeps.
pub const MAX_NODE_TITLE_CHARS: usize = 80;
/// Characters of a node body Ruvi keeps.
pub const MAX_NODE_BODY_CHARS: usize = 512;
/// Callers in the base that make a changed symbol a risk.
pub const HIGH_FAN_IN: usize = 10;
/// Flows of at most this many nodes open as steps; larger ones as a map.
pub const STEP_MODE_MAX_NODES: usize = 8;
/// Title of the flow.
pub const FLOW_TITLE: &str = "Walkthrough";
/// Id of the summary node that opens the flow.
pub const SUMMARY_NODE_ID: &str = "summary";
/// Field of [`build_flow`]'s answer that maps a symbol node's id to its
/// symbol (`path`, `qualname`, `kind`); not part of `ui/flow/open`.
pub const SYMBOLS_FIELD: &str = "symbols";

/// How a file or symbol changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    /// New in the head.
    Added,
    /// In both, with a different content hash.
    Changed,
    /// Gone from the head.
    Removed,
}

impl Status {
    /// Filter tag and the word a body opens with.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Changed => "changed",
            Self::Removed => "removed",
        }
    }
}

/// One changed file of the turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// Path from the repository root.
    pub path: String,
    /// How it changed.
    pub status: Status,
    /// Its lines that bring in invisible characters.
    pub hidden: Vec<HiddenLine>,
    /// Whether cargo runs it while it builds, by the head's manifests.
    pub build_code: bool,
    /// Whether it names its interpreter on the first line (`#!`).
    pub script: bool,
}

/// Id of the node that runs mutation testing.
pub const MUTATE_NODE_ID: &str = "mutate";
/// Id of its action, as `ui/flow/action` names it.
pub const MUTATE_ACTION_ID: &str = "mutate";
/// Key of its action.
const MUTATE_KEY: &str = "t";

/// What a walkthrough is built from.
pub struct WalkthroughInput<'a> {
    /// The symbol graph of the base tree.
    pub base: &'a SymbolGraph,
    /// The symbol graph of the head tree.
    pub head: &'a SymbolGraph,
    /// Every changed file, in git's order.
    pub files: &'a [ChangedFile],
    /// Files not in the review, and why (left for `git merge`).
    pub held: &'a [(String, String)],
}

/// One flow node before layout.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub id: String,
    pub path: String,
    pub title: String,
    pub body: String,
    pub status: Status,
    pub cohort: Cohort,
    pub risk: bool,
    pub cosmetic: bool,
    /// Whether it brings in invisible characters.
    pub hidden: bool,
    /// When it runs once accepted.
    pub runs: Option<Runs>,
    pub line: u32,
    /// The graph node it stands for: in the head, or in the base when
    /// removed.
    pub node: Option<NodeId>,
    /// The symbol it stands for.
    pub key: Option<SymbolKey>,
    /// Statuses of the changes a collapsed node holds besides `status`.
    pub also: BTreeSet<Status>,
}

/// The id of a symbol's node, so later updates (such as test proofs) can
/// replace that node.
#[must_use]
pub fn symbol_node_id(key: &SymbolKey) -> String {
    format!("sym:{}:{}:{}", key.path, key.qualname, key.kind)
}

/// The title of a symbol's node: its qualname and line range.
#[must_use]
pub fn symbol_title(qualname: &str, lines: Option<LineSpan>) -> String {
    match lines {
        Some(l) => format!("{qualname} · L{}–{}", l.start, l.end),
        None => qualname.to_owned(),
    }
}

/// The walkthrough as `ui/flow/open` parameters.
#[must_use]
pub fn build_flow(input: &WalkthroughInput<'_>) -> Value {
    let diff = input.base.arch_diff(input.head);
    let changed_keys: BTreeSet<&SymbolKey> = diff
        .added_symbols
        .iter()
        .chain(&diff.changed_symbols)
        .chain(&diff.removed_symbols)
        .collect();
    let turn = Turn {
        changed: changed_keys,
        moves: Moves::new(&diff),
        reach: TestReach::new(input.head),
    };
    let mut items = Vec::new();
    for (keys, status) in [
        (&diff.added_symbols, Status::Added),
        (&diff.changed_symbols, Status::Changed),
        (&diff.removed_symbols, Status::Removed),
    ] {
        for key in keys {
            items.push(symbol_item(input, &turn, key, status));
        }
    }
    let with_symbols: BTreeSet<&str> = turn.changed.iter().map(|k| k.path.as_str()).collect();
    for file in input.files {
        if !with_symbols.contains(file.path.as_str()) {
            items.push(file_item(input, file));
        }
    }
    runs::mark(input.files, &mut items);
    hidden::mark(input, &mut items);
    let held: BTreeMap<&str, &str> = input
        .held
        .iter()
        .map(|(path, why)| (path.as_str(), why.as_str()))
        .collect();
    let changed_nodes: Vec<NodeId> = diff
        .changed_symbols
        .iter()
        .chain(&diff.removed_symbols)
        .filter_map(|key| node_of(input.base, key))
        .collect();
    let blast = input.base.blast_radius(&changed_nodes, DEFAULT_BLAST_DEPTH);
    let facts = layout::Facts {
        blast: blast.affected.len(),
        uncertain: blast.uncertain,
        coverage: input.head.coverage(),
        held: input.held,
        runs: runs::summary(input.files),
    };
    layout::flow(input, items, &held, &facts)
}

/// The node of `key` in `graph`.
pub(crate) fn node_of(graph: &SymbolGraph, key: &SymbolKey) -> Option<NodeId> {
    graph
        .find(&key.path, &key.qualname)
        .into_iter()
        .find(|node| graph.symbol(*node).is_some_and(|(_, s)| s.kind == key.kind))
}

/// Distinct dependents of `node` in `graph`, not counting nesting.
fn callers(graph: &SymbolGraph, node: NodeId) -> BTreeSet<NodeId> {
    graph
        .incoming(node)
        .filter(|edge| edge.kind != EdgeKind::Contains)
        .map(|edge| edge.from)
        .collect()
}

/// What the nodes of one turn are judged by.
struct Turn<'a> {
    /// Every added, changed or removed symbol.
    changed: BTreeSet<&'a SymbolKey>,
    moves: Moves<'a>,
    reach: TestReach<'a>,
}

/// The body and risk of a symbol that is now `new`. `users` called it before
/// and did not change; they are fine when they call `new` now, through a
/// `pub use` for example.
fn moved_away(input: &WalkthroughInput<'_>, new: &SymbolKey, users: &[NodeId]) -> (String, bool) {
    let now: BTreeSet<SymbolKey> = node_of(input.head, new)
        .map(|node| callers(input.head, node))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|node| input.head.key(node))
        .collect();
    let lost = users
        .iter()
        .filter(|node| {
            input
                .base
                .key(**node)
                .is_some_and(|key| !now.contains(&key))
        })
        .count();
    let callers = if users.is_empty() {
        "Nothing outside this change used it.".to_owned()
    } else if lost == 0 {
        "Every caller outside this change finds it there.".to_owned()
    } else {
        format!("{lost} callers outside this change don't find it there.")
    };
    (format!("Moved to {}. {callers}", new.path), lost > 0)
}

fn symbol_item(
    input: &WalkthroughInput<'_>,
    turn: &Turn<'_>,
    key: &SymbolKey,
    status: Status,
) -> Item {
    let graph = if status == Status::Removed {
        input.base
    } else {
        input.head
    };
    let node = node_of(graph, key);
    let lines = node.and_then(|n| graph.symbol(n)).map(|(_, s)| s.lines);
    let in_change = |n: &NodeId| graph.key(*n).is_some_and(|k| turn.changed.contains(&k));
    let cohort = symbol_cohort(&key.path, &key.qualname, key.kind);
    let (body, risk) = match (status, node) {
        (Status::Added, Some(node)) => {
            let users = callers(graph, node).len();
            (format!("Added. Used by {users} symbols."), false)
        }
        (Status::Changed, _) => match node_of(input.base, key) {
            Some(old) => {
                let users = callers(input.base, old);
                let inside = users.iter().filter(|n| in_change(n)).count();
                let blast = input.base.blast_radius(&[old], DEFAULT_BLAST_DEPTH);
                (
                    format!(
                        "Changed. {} callers, {inside} of them in this change. {} symbols depend on it ({} uncertain).",
                        users.len(),
                        blast.affected.len(),
                        blast.uncertain
                    ),
                    users.len() >= HIGH_FAN_IN,
                )
            }
            None => ("Changed.".to_owned(), false),
        },
        (Status::Removed, Some(node)) => {
            let users: Vec<NodeId> = callers(graph, node)
                .into_iter()
                .filter(|n| !in_change(n))
                .collect();
            if let Some(new) = turn.moves.to(key) {
                moved_away(input, new, &users)
            } else {
                let test = cohort == Cohort::TestsDocs
                    && matches!(key.kind, SymbolKind::Fn | SymbolKind::Method);
                let body = if users.is_empty() {
                    "Removed. Nothing outside this change used it.".to_owned()
                } else {
                    format!(
                        "Removed. {} callers outside this change still name it.",
                        users.len()
                    )
                };
                (body, test || !users.is_empty())
            }
        }
        (_, None) => (format!("{}.", capitalized(status.tag())), false),
    };
    let mut risk = risk || is_risk_path(&key.path);
    let body = match status {
        Status::Removed => body,
        Status::Added | Status::Changed => match (turn.moves.from(key), node) {
            (Some(old), _) => format!("Moved from {}, with the same code.", old.path),
            (None, Some(node)) => {
                let (signals, risky) = signals(input, turn, key, node, cohort);
                risk |= risky;
                format!("{body}{signals}")
            }
            (None, None) => body,
        },
    };
    let title = symbol_title(&key.qualname, lines);
    Item {
        id: symbol_node_id(key),
        path: key.path.clone(),
        title,
        body,
        status,
        cohort,
        risk,
        cosmetic: false,
        hidden: false,
        runs: None,
        line: lines.map_or(0, |l| l.start),
        node,
        key: Some(key.clone()),
        also: BTreeSet::new(),
    }
}

/// The sentences to add to the body of a new or changed symbol, each after a
/// space, and whether one of them is a risk. Test code may touch files and
/// processes, so there it is only a fact.
fn signals(
    input: &WalkthroughInput<'_>,
    turn: &Turn<'_>,
    key: &SymbolKey,
    node: NodeId,
    cohort: Cohort,
) -> (String, bool) {
    let untested = turn.reach.note(key, node);
    let access = new_access(input.head, node, input.base, node_of(input.base, key));
    let risk = untested == Some(NO_TEST_FOUND) || (access.is_some() && cohort != Cohort::TestsDocs);
    let text = untested
        .into_iter()
        .chain(access.as_deref())
        .fold(String::new(), |text, sentence| text + " " + sentence);
    (text, risk)
}

fn file_node_id(path: &str) -> String {
    format!("file:{path}")
}

fn file_item(input: &WalkthroughInput<'_>, file: &ChangedFile) -> Item {
    let indexed = |g: &SymbolGraph| g.files().iter().any(|f| f.path == file.path);
    let cosmetic = file.status == Status::Changed && indexed(input.base) && indexed(input.head);
    let body = if cosmetic {
        "Comments or formatting only.".to_owned()
    } else {
        format!("{} file.", capitalized(file.status.tag()))
    };
    Item {
        id: file_node_id(&file.path),
        path: file.path.clone(),
        title: file.path.clone(),
        body,
        status: file.status,
        cohort: file_cohort(&file.path),
        risk: is_risk_path(&file.path),
        cosmetic,
        hidden: false,
        runs: None,
        line: 0,
        node: None,
        key: None,
        also: BTreeSet::new(),
    }
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// `text` cut to `max` characters, ending in `…` when cut.
#[must_use]
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests;
