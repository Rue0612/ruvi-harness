//! A review walkthrough at 0 tokens (`docs/walkthrough-design.md` §3): the
//! changed symbols and files of a turn, grouped into five cohorts, ordered
//! prerequisite first, as Ruvi `ui/flow/open` parameters.
//!
//! Review targets carry `file` but no `review`: the plugin opens the review
//! first and writes its id into every `review` target before opening the
//! flow.

pub(crate) mod access;
mod change_line;
pub(crate) mod cohort;
mod deleted;
mod hidden;
mod layout;
mod map_keys;
mod moves;
mod node_id;
mod runs;
pub(crate) mod test_reach;

use self::access::new_access;
pub(crate) use self::change_line::card;
use self::change_line::{counted, verb};
pub use self::cohort::{Cohort, UI_PATH_SEGMENTS, file_cohort, is_risk_path, symbol_cohort};
pub use self::map_keys::{FIND_ACTION_ID, FIND_HINT, MUTATE_ACTION_ID, MUTATE_HINT};
use self::moves::Moves;
pub(crate) use self::node_id::names_file;
pub use self::node_id::{MAX_NODE_ID_CHARS, file_node_id, symbol_node_id};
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
    /// Filter tag.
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
    /// The other end of a rename that changed nothing in the text: where the
    /// text of a new file was, or where that of a removed one is now.
    pub same_text: Option<String>,
}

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

/// A change that leaves the code as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SameCode {
    /// Only comments or formatting changed.
    Cosmetic,
    /// It was, or is now, in another place.
    Moved,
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
    /// Whether no test was found that reaches it.
    pub untested: bool,
    /// Why its code is the same as before, when it is.
    pub same: Option<SameCode>,
    /// Whether it brings in invisible characters.
    pub hidden: bool,
    /// When it runs once accepted.
    pub runs: Option<Runs>,
    /// The lines of the symbol, in the head, or in the base when removed.
    pub lines: Option<LineSpan>,
    /// The graph node it stands for: in the head, or in the base when
    /// removed.
    pub node: Option<NodeId>,
    /// The symbol it stands for.
    pub key: Option<SymbolKey>,
    /// Statuses of the changes a collapsed node holds besides `status`.
    pub also: BTreeSet<Status>,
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
    let diff = input.base.symbol_diff(input.head);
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
    // The card of a file that goes is about all of it.
    let going = |file: &&ChangedFile| file.status == Status::Removed;
    let going = input.files.iter().filter(going);
    let going: BTreeSet<&str> = going.map(|file| file.path.as_str()).collect();
    let mut items = Vec::new();
    for (keys, status) in [
        (&diff.added_symbols, Status::Added),
        (&diff.changed_symbols, Status::Changed),
        (&diff.removed_symbols, Status::Removed),
    ] {
        for key in keys {
            if going.contains(key.path.as_str()) {
                continue;
            }
            items.push(symbol_item(input, &turn, key, status));
        }
    }
    let with_symbols: BTreeSet<&str> = turn.changed.iter().map(|k| k.path.as_str()).collect();
    for file in input.files {
        if file.status == Status::Removed {
            items.push(deleted::item(input, &turn, file));
        } else if !with_symbols.contains(file.path.as_str()) {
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
        uncertain: blast.uncertain.len(),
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

/// Says how many of `users` only may use `node`: no link of theirs is sure.
fn unsure(graph: &SymbolGraph, node: NodeId, users: &BTreeSet<NodeId>) -> String {
    let sure: BTreeSet<NodeId> = graph
        .incoming(node)
        .filter(|edge| edge.kind != EdgeKind::Contains && !edge.ambiguous)
        .map(|edge| edge.from)
        .collect();
    not_for_sure(users.difference(&sure).count())
}

/// The end of a sentence that counts symbols, `unsure` of them by name alone.
fn not_for_sure(unsure: usize) -> String {
    match unsure {
        0 => String::new(),
        unsure => format!(", {unsure} not for sure"),
    }
}

/// What the nodes of one turn are judged by.
struct Turn<'a> {
    /// Every added, changed or removed symbol.
    changed: BTreeSet<&'a SymbolKey>,
    moves: Moves<'a>,
    reach: TestReach<'a>,
}

/// How many of `users`, which called the symbol that is now `new` before and
/// did not change, don't call it there, through a `pub use` for example.
fn lost_callers(input: &WalkthroughInput<'_>, new: &SymbolKey, users: &[NodeId]) -> usize {
    let now: BTreeSet<SymbolKey> = node_of(input.head, new)
        .map(|node| callers(input.head, node))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|node| input.head.key(node))
        .collect();
    users
        .iter()
        .filter(|node| {
            input
                .base
                .key(**node)
                .is_some_and(|key| !now.contains(&key))
        })
        .count()
}

/// The body and risk of a symbol that is now `new`, and that `users` outside
/// the change called before.
fn moved_away(input: &WalkthroughInput<'_>, new: &SymbolKey, users: &[NodeId]) -> (String, bool) {
    let lost = lost_callers(input, new, users);
    let callers = if users.is_empty() {
        "Nothing outside this change used it.".to_owned()
    } else if lost == 0 {
        "Every caller outside this change finds it there.".to_owned()
    } else {
        format!(
            "{} outside this change {} find it there.",
            counted(lost, "caller"),
            verb(lost, "doesn't", "don't")
        )
    };
    (format!("Moved to {}.\n{callers}", new.path), lost > 0)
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
    let (mut facts, risk) = match (status, node) {
        (Status::Added, Some(node)) => {
            let users = callers(graph, node);
            let unsure = unsure(graph, node, &users);
            let users = counted(users.len(), "symbol");
            (format!("Used by {users}{unsure}."), false)
        }
        (Status::Changed, _) => match node_of(input.base, key) {
            Some(old) => changed_facts(input, old, in_change),
            None => (String::new(), false),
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
                let facts = if users.is_empty() {
                    "Nothing outside this change used it.".to_owned()
                } else {
                    format!(
                        "{} outside this change still {} it.",
                        counted(users.len(), "caller"),
                        verb(users.len(), "names", "name")
                    )
                };
                (facts, test || !users.is_empty())
            }
        }
        (_, None) => (String::new(), false),
    };
    let mut risk = risk || is_risk_path(&key.path);
    let mut untested = false;
    if status != Status::Removed {
        if let Some(old) = turn.moves.from(key) {
            facts = format!("Moved from {}, with the same code.", old.path);
        } else if let Some(node) = node {
            let signals = signals(input, turn, key, node, cohort);
            risk |= signals.risk;
            untested = signals.untested;
            add_line(&mut facts, &signals.text);
        }
    }
    let title = symbol_title(&key.qualname, lines);
    Item {
        id: symbol_node_id(key),
        path: key.path.clone(),
        title,
        body: facts,
        status,
        cohort,
        risk,
        untested,
        same: turn
            .moves
            .from(key)
            .or_else(|| turn.moves.to(key))
            .map(|_| SameCode::Moved),
        hidden: false,
        runs: None,
        lines,
        node,
        key: Some(key.clone()),
        also: BTreeSet::new(),
    }
}

/// What the code of a new or changed symbol shows by itself.
struct Signals {
    /// One line for each.
    text: String,
    /// Whether one of them is a risk. Test code may touch files and
    /// processes, so there it is only a fact.
    risk: bool,
    untested: bool,
}

fn signals(
    input: &WalkthroughInput<'_>,
    turn: &Turn<'_>,
    key: &SymbolKey,
    node: NodeId,
    cohort: Cohort,
) -> Signals {
    let reached = turn.reach.note(key, node);
    let access = new_access(input.head, node, input.base, node_of(input.base, key));
    let mut text = reached.unwrap_or_default().to_owned();
    add_line(&mut text, access.as_deref().unwrap_or_default());
    Signals {
        text,
        risk: access.is_some() && cohort != Cohort::TestsDocs,
        untested: reached == Some(NO_TEST_FOUND),
    }
}

/// Who depends on a changed symbol, `old` in the base, and whether so many
/// do that it is a risk.
fn changed_facts(
    input: &WalkthroughInput<'_>,
    old: NodeId,
    in_change: impl Fn(&NodeId) -> bool,
) -> (String, bool) {
    let users = callers(input.base, old);
    let outside: BTreeSet<NodeId> = users.iter().copied().filter(|n| !in_change(n)).collect();
    let mut facts = if outside.is_empty() {
        String::new()
    } else {
        let unsure = unsure(input.base, old, &outside);
        let outside = counted(outside.len(), "caller");
        format!("{outside} outside this change{unsure}.")
    };
    let blast = input.base.blast_radius(&[old], DEFAULT_BLAST_DEPTH);
    // Direct callers are said above, so only what is behind them is new.
    if blast.affected.len() > users.len() || !blast.uncertain.is_empty() {
        let reach = counted(blast.affected.len(), "symbol");
        let unsure = not_for_sure(blast.uncertain.len());
        add_line(&mut facts, &format!("Can affect {reach}{unsure}."));
    }
    (facts, users.len() >= HIGH_FAN_IN)
}

/// Adds `line` to `text` as a line of its own, unless it is empty.
pub(crate) fn add_line(text: &mut String, line: &str) {
    if !text.is_empty() && !line.is_empty() {
        text.push('\n');
    }
    text.push_str(line);
}

fn file_item(input: &WalkthroughInput<'_>, file: &ChangedFile) -> Item {
    let indexed = |g: &SymbolGraph| g.files().iter().any(|f| f.path == file.path);
    let cosmetic = file.status == Status::Changed && indexed(input.base) && indexed(input.head);
    let body = if cosmetic {
        "Comments or formatting only.".to_owned()
    } else if let Some(old) = &file.same_text {
        format!("Moved from {old}, with the same text.")
    } else {
        String::new()
    };
    let moved = file.same_text.as_ref().map(|_| SameCode::Moved);
    Item {
        id: file_node_id(&file.path),
        path: file.path.clone(),
        title: file.path.clone(),
        body,
        status: file.status,
        cohort: file_cohort(&file.path),
        risk: is_risk_path(&file.path),
        untested: false,
        same: cosmetic.then_some(SameCode::Cosmetic).or(moved),
        hidden: false,
        runs: None,
        lines: None,
        node: None,
        key: None,
        also: BTreeSet::new(),
    }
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
