//! Scoped symbol name and file-import indexes used during symbol graph builds.

use std::collections::{HashMap, HashSet};

use super::graph::{GraphFile, MAX_CANDIDATES, NodeId};
use super::names::{
    FilePlace, SELF_KEYWORD, SUPER_KEYWORD, in_scope, path_key_into, qualname_segments,
};
use super::refs::{Import, RefKind, SymbolRef};
use super::symbol::SymbolKind;

/// Every non-module symbol's full name, partitioned into three tiers keyed by
/// last segment: per-file, per-crate, and global.
pub(super) struct NameIndex<'a> {
    segments: Vec<&'a str>,
    entries: Vec<NameEntry>,
    by_file: Vec<HashMap<&'a str, Vec<u32>>>,
    file_crate: Vec<usize>,
    beside: Vec<bool>,
    by_crate: Vec<HashMap<&'a str, Vec<u32>>>,
    by_last: HashMap<&'a str, Vec<u32>>,
    modules: HashSet<&'a str>,
}

#[derive(Clone, Copy)]
struct NameEntry {
    node: NodeId,
    start: usize,
    len: usize,
    kind: SymbolKind,
}

/// Which symbols a name may mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sort {
    /// Any: a path says enough by itself.
    Any,
    /// Something called with no value before it, as `save()`.
    Function,
    /// Something called on a value, as `.save()`.
    Method,
    /// A type or a trait, without the `impl` blocks of its name.
    Type,
}

impl Sort {
    /// Which symbols `reference` may name.
    pub(super) fn of(reference: &SymbolRef) -> Self {
        if reference.is_method_call() {
            Self::Method
        } else if reference.kind == RefKind::Calls && reference.path.len() == 1 {
            Self::Function
        } else {
            Self::Any
        }
    }

    fn has(self, kind: SymbolKind) -> bool {
        match self {
            Self::Any => true,
            Self::Function => kind != SymbolKind::Method,
            Self::Method => kind == SymbolKind::Method,
            Self::Type => is_type(kind) && kind != SymbolKind::Impl,
        }
    }
}

fn is_type(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::Struct
            | SymbolKind::Enum
            | SymbolKind::Union
            | SymbolKind::Trait
            | SymbolKind::Type
            | SymbolKind::Impl
    )
}

impl<'a> NameIndex<'a> {
    pub(super) fn new(files: impl Iterator<Item = &'a GraphFile>) -> Self {
        let mut segments = Vec::new();
        let mut entries = Vec::new();
        let mut by_file = Vec::new();
        let mut file_crate = Vec::new();
        let mut beside = Vec::new();
        let mut crate_ids: HashMap<Option<&'a str>, usize> = HashMap::new();
        let mut by_crate: Vec<HashMap<&'a str, Vec<u32>>> = Vec::new();
        let mut modules = HashSet::new();
        let mut by_last: HashMap<&'a str, Vec<u32>> = HashMap::new();

        for (file_index, file) in files.enumerate() {
            let crate_key = file.place().crate_name.as_deref();
            let crate_id = *crate_ids.entry(crate_key).or_insert_with(|| {
                let id = by_crate.len();
                by_crate.push(HashMap::new());
                id
            });
            file_crate.push(crate_id);
            modules.extend(crate_key);
            modules.extend(file.place().module.iter().map(String::as_str));
            beside.push(file.place().beside);
            let mut file_bucket: HashMap<&'a str, Vec<u32>> =
                HashMap::with_capacity(file.symbols.len());
            let crate_bucket = &mut by_crate[crate_id];

            for (symbol_index, symbol) in file.symbols.iter().enumerate() {
                // Nothing calls a module or uses it as a type, and its name
                // is often a method's too (`text.parse()`).
                if symbol.kind == SymbolKind::Mod {
                    modules.extend(qualname_segments(&symbol.qualname).last());
                    continue;
                }
                let start = segments.len();
                if let Some(crate_name) = crate_key {
                    segments.push(crate_name);
                }
                segments.extend(file.place().module.iter().map(String::as_str));
                segments.extend(qualname_segments(&symbol.qualname));
                let len = segments.len() - start;
                let Some(&last) = segments.last().filter(|_| len > 0) else {
                    continue;
                };
                let entry_index = node_part(entries.len());
                entries.push(NameEntry {
                    node: NodeId {
                        file: node_part(file_index),
                        symbol: node_part(symbol_index),
                    },
                    start,
                    len,
                    kind: symbol.kind,
                });
                file_bucket.entry(last).or_default().push(entry_index);
                crate_bucket.entry(last).or_default().push(entry_index);
                by_last.entry(last).or_default().push(entry_index);
            }
            by_file.push(file_bucket);
        }

        Self {
            segments,
            entries,
            by_file,
            file_crate,
            beside,
            by_crate,
            by_last,
            modules,
        }
    }

    /// Nodes in `file` whose full name ends with `key`.
    pub(super) fn matching_in_file<'q>(
        &'q self,
        file: u32,
        key: &'q [&'q str],
        sort: Sort,
    ) -> impl Iterator<Item = NodeId> + 'q {
        let bucket = key
            .last()
            .and_then(|last| self.by_file.get(file as usize)?.get(last));
        self.matching_bucket(bucket, key, sort)
    }

    /// Nodes whose full name ends with `key`: those of `file`'s crate, else
    /// those anywhere in the tree. None when there are too many, and none of
    /// `tests/` for the code of a crate.
    pub(super) fn across(&self, file: u32, key: &[&str], sort: Sort) -> Vec<NodeId> {
        let apart = |file: u32| self.beside.get(file as usize).copied().unwrap_or_default();
        let seen = |node: &NodeId| apart(file) || !apart(node.file);
        match collect_bounded(self.matching_in_crate(file, key, sort).filter(seen)) {
            TierMatch::Bounded(nodes) => nodes,
            TierMatch::TooMany => Vec::new(),
            TierMatch::Empty => match collect_bounded(self.matching_global(key, sort).filter(seen))
            {
                TierMatch::Bounded(nodes) => nodes,
                TierMatch::Empty | TierMatch::TooMany => Vec::new(),
            },
        }
    }

    /// Nodes in `file`'s crate whose full name ends with `key`.
    pub(super) fn matching_in_crate<'q>(
        &'q self,
        file: u32,
        key: &'q [&'q str],
        sort: Sort,
    ) -> impl Iterator<Item = NodeId> + 'q {
        let bucket = key.last().and_then(|last| {
            let crate_id = *self.file_crate.get(file as usize)?;
            self.by_crate.get(crate_id)?.get(last)
        });
        self.matching_bucket(bucket, key, sort)
    }

    /// Nodes anywhere in the tree whose full name ends with `key`.
    pub(super) fn matching_global<'q>(
        &'q self,
        key: &'q [&'q str],
        sort: Sort,
    ) -> impl Iterator<Item = NodeId> + 'q {
        let bucket = key.last().and_then(|last| self.by_last.get(last));
        self.matching_bucket(bucket, key, sort)
    }

    fn matching_bucket<'q>(
        &'q self,
        bucket: Option<&'q Vec<u32>>,
        key: &'q [&'q str],
        sort: Sort,
    ) -> impl Iterator<Item = NodeId> + 'q {
        bucket
            .into_iter()
            .flatten()
            .map(|&index| self.entries[index as usize])
            .filter(move |entry| {
                sort.has(entry.kind)
                    && !key.is_empty()
                    && self.segments[entry.start..entry.start + entry.len].ends_with(key)
            })
            .map(|entry| entry.node)
    }

    /// Whether a crate or a module of the tree is called `name`.
    pub(super) fn is_module(&self, name: &str) -> bool {
        self.modules.contains(name)
    }

    /// Whether `nodes` are one item and nothing else but `impl` blocks: a
    /// type and its own blocks share a name, which still says one type.
    pub(super) fn is_one_type(&self, nodes: &[NodeId]) -> bool {
        let mut items = nodes
            .iter()
            .filter(|&&node| self.kind(node) != Some(SymbolKind::Impl));
        items.next().is_some() && items.next().is_none()
    }

    /// Whether `node` is a type or one of its `impl` blocks.
    pub(super) fn is_type(&self, node: NodeId) -> bool {
        self.kind(node).is_some_and(is_type)
    }

    pub(super) fn kind(&self, node: NodeId) -> Option<SymbolKind> {
        // The entries were added in node order.
        let entry = self.entries.binary_search_by_key(&node, |entry| entry.node);
        entry.ok().map(|at| self.entries[at].kind)
    }
}

/// Outcome of scanning one tier up to [`MAX_CANDIDATES`] + 1 matches.
enum TierMatch {
    Empty,
    Bounded(Vec<NodeId>),
    TooMany,
}

fn collect_bounded(iter: impl Iterator<Item = NodeId>) -> TierMatch {
    let mut nodes = Vec::new();
    for node in iter {
        if nodes.len() == MAX_CANDIDATES {
            return TierMatch::TooMany;
        }
        nodes.push(node);
    }
    if nodes.is_empty() {
        TierMatch::Empty
    } else {
        TierMatch::Bounded(nodes)
    }
}

/// Precomputed normalized import paths for one file, stored in one flat buffer.
pub(super) struct ExpandedImports<'a> {
    segments: Vec<&'a str>,
    ranges: Vec<(usize, usize)>,
    /// The paths from `self` or `super`, from the crate's name down. A file
    /// that `#[path]` puts in another module has a wrong one, so one that
    /// finds nothing doesn't count.
    whole: HashMap<usize, Vec<&'a str>>,
}

impl<'a> ExpandedImports<'a> {
    pub(super) fn new(imports: &'a [Import], place: &'a FilePlace) -> Self {
        let mut segments = Vec::new();
        let mut ranges = Vec::with_capacity(imports.len());
        let mut buf = Vec::new();
        let mut whole = HashMap::new();
        for (index, import) in imports.iter().enumerate() {
            if let Some(path) = whole_path(import, place) {
                whole.insert(index, path);
            }
            path_key_into(&import.path, place.crate_name.as_deref(), &mut buf);
            let start = segments.len();
            segments.extend_from_slice(&buf);
            ranges.push((start, segments.len()));
        }
        Self {
            segments,
            ranges,
            whole,
        }
    }

    fn get(&self, index: usize) -> Option<&[&'a str]> {
        let &(start, end) = self.ranges.get(index)?;
        Some(&self.segments[start..end])
    }
}

/// What `import` names, from the crate's name down, when it says so by `self`
/// or `super`.
fn whole_path<'a>(import: &'a Import, place: &'a FilePlace) -> Option<Vec<&'a str>> {
    let steps = import.path.iter().map(String::as_str);
    let up = |step: &&str| [SELF_KEYWORD, SUPER_KEYWORD].contains(step);
    let count = steps.clone().take_while(up).count();
    if count == 0 {
        return None;
    }
    let mut module: Vec<&str> = place.module.iter().map(String::as_str).collect();
    module.extend(qualname_segments(&import.scope));
    for step in steps.clone().take(count) {
        if step == SUPER_KEYWORD {
            module.pop()?;
        }
    }
    let mut whole = vec![place.crate_name.as_deref()?];
    whole.extend(module);
    whole.extend(steps.skip(count));
    Some(whole)
}

/// Visible named aliases (first match in declaration order) and glob imports
/// for one effective source scope.
#[derive(Default)]
pub(super) struct ScopeImports<'a> {
    named: HashMap<&'a str, usize>,
    globs: Vec<usize>,
}

/// Per-file import visibility index, caching resolved [`ScopeImports`] by the
/// set of matching inline module scopes.
pub(super) struct ImportScopes<'a> {
    imports: &'a [Import],
    non_empty_scopes: Vec<&'a str>,
    root: ScopeImports<'a>,
    scoped: HashMap<Vec<usize>, ScopeImports<'a>>,
    scope_buf: Vec<usize>,
}

impl<'a> ImportScopes<'a> {
    pub(super) fn new(imports: &'a [Import]) -> Self {
        let mut non_empty_scopes = Vec::new();
        let mut seen_scopes: HashSet<&'a str> = HashSet::new();
        let mut root = ScopeImports::default();

        for (index, import) in imports.iter().enumerate() {
            if import.scope.is_empty() {
                if import.is_glob() {
                    root.globs.push(index);
                } else {
                    root.named.entry(import.alias.as_str()).or_insert(index);
                }
            } else if seen_scopes.insert(import.scope.as_str()) {
                non_empty_scopes.push(import.scope.as_str());
            }
        }

        Self {
            imports,
            non_empty_scopes,
            root,
            scoped: HashMap::new(),
            scope_buf: Vec::new(),
        }
    }

    /// Returns a view of the imports visible from `qualname`, backed by the
    /// file's pre-expanded `paths`.
    pub(super) fn view_for<'s, 'p>(
        &'s mut self,
        qualname: &str,
        paths: &'p ExpandedImports<'a>,
    ) -> ScopeView<'s, 'p, 'a> {
        let scope = self.for_scope(qualname);
        ScopeView { scope, paths }
    }

    fn for_scope(&mut self, qualname: &str) -> &ScopeImports<'a> {
        if self.non_empty_scopes.is_empty() {
            return &self.root;
        }
        self.scope_buf.clear();
        for (index, scope) in self.non_empty_scopes.iter().enumerate() {
            if in_scope(qualname, scope) {
                self.scope_buf.push(index);
            }
        }
        if self.scope_buf.is_empty() {
            return &self.root;
        }
        if !self.scoped.contains_key(&self.scope_buf) {
            let built = build_scope_imports(self.imports, qualname);
            self.scoped.insert(self.scope_buf.clone(), built);
        }
        &self.scoped[&self.scope_buf]
    }
}

/// Borrowed view of one source symbol's visible imports.
#[derive(Clone, Copy)]
pub(super) struct ScopeView<'s, 'p, 'a> {
    scope: &'s ScopeImports<'a>,
    paths: &'p ExpandedImports<'a>,
}

impl<'s, 'p, 'a> ScopeView<'s, 'p, 'a> {
    pub(super) fn named(self, alias: &str) -> Option<&'p [&'a str]> {
        let &index = self.scope.named.get(alias)?;
        self.paths.get(index)
    }

    /// Like [`Self::named`], from the crate's name down.
    pub(super) fn named_whole(self, alias: &str) -> Option<&'p [&'a str]> {
        let index = self.scope.named.get(alias)?;
        self.paths.whole.get(index).map(Vec::as_slice)
    }

    /// The globs of `self` or `super`, from the crate's name down.
    pub(super) fn whole_globs(self) -> impl Iterator<Item = &'p [&'a str]> + use<'s, 'p, 'a> {
        let paths = self.paths;
        let globs = self.scope.globs.iter();
        globs.filter_map(move |index| paths.whole.get(index).map(Vec::as_slice))
    }

    pub(super) fn has_globs(self) -> bool {
        !self.scope.globs.is_empty()
    }

    pub(super) fn globs(self) -> impl Iterator<Item = &'p [&'a str]> + use<'s, 'p, 'a> {
        let paths = self.paths;
        self.scope
            .globs
            .iter()
            .filter_map(move |&index| paths.get(index))
    }
}

fn build_scope_imports<'a>(imports: &'a [Import], qualname: &str) -> ScopeImports<'a> {
    let mut scope = ScopeImports::default();
    for (index, import) in imports.iter().enumerate() {
        if !in_scope(qualname, &import.scope) {
            continue;
        }
        if import.is_glob() {
            scope.globs.push(index);
        } else {
            scope.named.entry(import.alias.as_str()).or_insert(index);
        }
    }
    scope
}

fn node_part(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}
