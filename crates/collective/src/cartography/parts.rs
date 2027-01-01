//! The parts of each program and what changed in them, for the code map
//! (design §4, Parts).
//!
//! A part is what the top of a program's module tree already names: a file or
//! a directory of `src/`. Files that share the first word of their name are
//! one part (`agent_mcp.rs` and `agent_stop.rs` are `agent`), as people
//! split a file that grew. Tests are left out: they use everything.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::graph::{EdgeKind, NodeId, SymbolGraph};
use super::names::{MODULE_ROOT_STEMS, qualname_segments};
use super::symbol::{LineSpan, SymbolKind};

/// The directory that holds a program's module tree.
const SOURCE_DIR: &str = "src/";
/// Between the words of a file's name.
const WORD_SEPARATOR: char = '_';
/// Ends a Rust file's name.
const RUST_EXTENSION: &str = ".rs";
/// Names of modules, and first or last words of file names, that hold tests.
const TEST_NAMES: [&str; 2] = ["tests", "test"];
/// The file that speaks for a directory.
const DIRECTORY_FILE: &str = "/mod.rs";

/// What happened to a symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// It is new.
    Added,
    /// Its code is different.
    Changed,
    /// It is gone.
    Removed,
}

/// One symbol that changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedSymbol {
    /// Its file.
    pub path: String,
    /// Its full name in the file.
    pub qualname: String,
    /// Its kind.
    pub kind: SymbolKind,
    /// What happened.
    pub change: Change,
    /// Its lines, now or before it was removed.
    pub lines: LineSpan,
    /// The parts that use it, its own left out.
    pub users: BTreeSet<String>,
    /// What it uses among the changes of its own part, by place in
    /// [`Part::changed`].
    pub uses: BTreeSet<usize>,
}

/// One part of a program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    /// Its files, sorted.
    pub files: Vec<String>,
    /// What changed in it, in the order of the files.
    pub changed: Vec<ChangedSymbol>,
    /// The parts of the same program it uses.
    pub needs: BTreeSet<String>,
    /// The parts of the same program that use it.
    pub users: BTreeSet<String>,
    /// Those of `needs` that it didn't use before.
    pub new_needs: BTreeSet<String>,
}

impl Part {
    /// The file whose comment says what part `name` is for: the one with its
    /// name, else its first.
    #[must_use]
    pub fn main_file(&self, name: &str) -> Option<&str> {
        let ends = [
            format!("/{name}{DIRECTORY_FILE}"),
            format!("/{name}{RUST_EXTENSION}"),
        ];
        let named = |end: &String| self.files.iter().find(|file| file.ends_with(end));
        let main = ends.iter().find_map(named).or(self.files.first());
        main.map(String::as_str)
    }
}

/// The parts of one program, by name.
pub type Parts = BTreeMap<String, Part>;

/// The programs of `head` with their parts, by directory (empty for one at
/// the root). `base` is the code to compare with; without one, nothing
/// changed.
#[must_use]
pub fn programs(head: &SymbolGraph, base: Option<&SymbolGraph>) -> BTreeMap<String, Parts> {
    let places = Places::of(head);
    let mut programs: BTreeMap<String, Parts> = BTreeMap::new();
    for (index, file) in head.files().iter().enumerate() {
        if let Some((program, part)) = places.of_file(index) {
            let parts = programs.entry(program.to_owned()).or_default();
            let files = &mut parts.entry(part.to_owned()).or_default().files;
            files.push(file.path.clone());
        }
    }
    for (program, from, to) in links(head, &places) {
        let Some(parts) = programs.get_mut(&program) else {
            continue;
        };
        if let Some(part) = parts.get_mut(&from) {
            part.needs.insert(to.clone());
        }
        if let Some(part) = parts.get_mut(&to) {
            part.users.insert(from);
        }
    }
    if let Some(base) = base {
        compare(&mut programs, (base, &Places::of(base)), (head, &places));
    }
    programs
}

/// Fills in what changed from `base` to `head`.
fn compare(
    programs: &mut BTreeMap<String, Parts>,
    (base, base_places): (&SymbolGraph, &Places),
    (head, head_places): (&SymbolGraph, &Places),
) {
    let old_links = links(base, base_places);
    for (program, parts) in programs.iter_mut() {
        for (name, part) in parts.iter_mut() {
            let is_new =
                |to: &&String| !old_links.contains(&(program.clone(), name.clone(), (*to).clone()));
            part.new_needs = part.needs.iter().filter(is_new).cloned().collect();
        }
    }
    let diff = base.symbol_diff(head);
    let all = [
        (&diff.added_symbols, Change::Added, head, head_places),
        (&diff.changed_symbols, Change::Changed, head, head_places),
        (&diff.removed_symbols, Change::Removed, base, base_places),
    ];
    for (keys, change, graph, places) in all {
        for key in keys {
            // Its members are symbols of their own.
            if matches!(key.kind, SymbolKind::Mod | SymbolKind::Impl) || is_test(&key.qualname) {
                continue;
            }
            let found = graph.find(&key.path, &key.qualname);
            let same_kind = |node: &&NodeId| {
                let symbol = graph.symbol(**node);
                symbol.is_some_and(|(_, symbol)| symbol.kind == key.kind)
            };
            let Some(&node) = found.iter().find(same_kind) else {
                continue;
            };
            let (Some((program, name)), Some((_, symbol))) =
                (places.of_node(node), graph.symbol(node))
            else {
                continue;
            };
            let parts = programs.entry(program.to_owned()).or_default();
            let users = graph
                .incoming(node)
                .filter(|edge| edge.kind != EdgeKind::Contains && !edge.ambiguous)
                .filter_map(|edge| places.of_node(edge.from))
                .filter(|&(_, user)| user != name)
                .map(|(_, user)| user.to_owned())
                .collect();
            let part = parts.entry(name.to_owned()).or_default();
            part.changed.push(ChangedSymbol {
                path: key.path.clone(),
                qualname: key.qualname.clone(),
                kind: key.kind,
                change,
                lines: symbol.lines,
                users,
                uses: BTreeSet::new(),
            });
        }
    }
    for part in programs.values_mut().flat_map(BTreeMap::values_mut) {
        let changed = &mut part.changed;
        changed.sort_by(|a, b| (&a.path, a.lines.start).cmp(&(&b.path, b.lines.start)));
        link_changes(changed, head);
    }
}

/// Fills in which of `changed` use each other in `head`. A guess is never
/// shown as a link.
fn link_changes(changed: &mut [ChangedSymbol], head: &SymbolGraph) {
    let mut places: HashMap<NodeId, usize> = HashMap::new();
    for (at, symbol) in changed.iter().enumerate() {
        if symbol.change != Change::Removed {
            let nodes = head.find(&symbol.path, &symbol.qualname);
            places.extend(nodes.into_iter().map(|node| (node, at)));
        }
    }
    for (&node, &at) in &places {
        let sure = head
            .outgoing(node)
            .filter(|edge| edge.kind != EdgeKind::Contains && !edge.ambiguous);
        let to = sure.filter_map(|edge| places.get(&edge.to).copied());
        changed[at].uses.extend(to.filter(|&to| to != at));
    }
}

/// Each sure link between two parts of one program: the program, the part
/// that uses and the part it uses. A guess is never shown as a link.
fn links(graph: &SymbolGraph, places: &Places) -> BTreeSet<(String, String, String)> {
    let between = |from: NodeId, to: NodeId| {
        let (from, to) = (places.of_node(from)?, places.of_node(to)?);
        (from.0 == to.0 && from.1 != to.1)
            .then(|| (from.0.to_owned(), from.1.to_owned(), to.1.to_owned()))
    };
    graph
        .edges()
        .iter()
        .filter(|edge| edge.kind != EdgeKind::Contains && !edge.ambiguous)
        .filter(|edge| {
            let symbol = graph.symbol(edge.from);
            symbol.is_some_and(|(_, symbol)| !is_test(&symbol.qualname))
        })
        .filter_map(|edge| between(edge.from, edge.to))
        .collect()
}

/// The program and the part of each file of a graph.
struct Places(Vec<Option<(String, String)>>);

impl Places {
    fn of(graph: &SymbolGraph) -> Self {
        let modules: Vec<Option<(&str, &str)>> =
            graph.files().iter().map(|f| module(&f.path)).collect();
        // How many modules of a program start with each word.
        let mut words: HashMap<(&str, &str), BTreeSet<&str>> = HashMap::new();
        for &(program, module) in modules.iter().flatten() {
            let of_word = words.entry((program, first_word(module))).or_default();
            of_word.insert(module);
        }
        let place = |(program, module): (&str, &str)| {
            let word = first_word(module);
            let shared = words.get(&(program, word)).is_some_and(|of| of.len() > 1);
            let part = if shared { word } else { module };
            (program.to_owned(), part.to_owned())
        };
        Self(modules.into_iter().map(|found| found.map(place)).collect())
    }

    fn of_file(&self, index: usize) -> Option<(&str, &str)> {
        let (program, part) = self.0.get(index)?.as_ref()?;
        Some((program, part))
    }

    fn of_node(&self, node: NodeId) -> Option<(&str, &str)> {
        self.of_file(usize::try_from(node.file).ok()?)
    }
}

/// The program's directory and the top module that `path` is in, unless it
/// is a test or the root of the program, which only joins the parts.
fn module(path: &str) -> Option<(&str, &str)> {
    let at = match path.strip_prefix(SOURCE_DIR) {
        Some(_) => 0,
        None => path.find(&format!("/{SOURCE_DIR}"))? + 1,
    };
    let inside = path[at + SOURCE_DIR.len()..].strip_suffix(RUST_EXTENSION)?;
    let is_test_file = inside.split('/').any(|name| {
        let last = name.rsplit(WORD_SEPARATOR).next().unwrap_or(name);
        [first_word(name), last]
            .iter()
            .any(|word| TEST_NAMES.contains(word))
    });
    let top = inside.split('/').next()?;
    let is_root = !inside.contains('/') && MODULE_ROOT_STEMS.contains(&top);
    (!is_test_file && !is_root).then_some((path[..at].trim_end_matches('/'), top))
}

fn first_word(module: &str) -> &str {
    module.split(WORD_SEPARATOR).next().unwrap_or(module)
}

/// Whether `qualname` is inside a module of tests.
fn is_test(qualname: &str) -> bool {
    qualname_segments(qualname).any(|name| TEST_NAMES.contains(&name))
}
