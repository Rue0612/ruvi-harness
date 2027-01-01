//! Names that a module has through a `use` of its own: `ui::render` for
//! `pub use dialog::render` in module `ui` (design §4, Graph).
//!
//! Whether the `use` is `pub` isn't known, and doesn't matter: code that
//! compiles only writes a path through one it can see.

use std::collections::HashMap;

use super::ambient::join_strs;
use super::graph::{GraphFile, NodeId};
use super::index::{NameIndex, Sort};
use super::names::{path_key_into, qualname_segments};
use super::refs::{FileRefs, Import};

/// Most `use` items one name is followed through, in all: modules that
/// `use` each other never end by themselves.
const MAX_FOLLOWED: usize = 32;

/// One `use` of a module.
struct Reexport<'a> {
    file: u32,
    /// The module it is in, from the crate's name down.
    module: Vec<&'a str>,
    /// What it names; for a glob, the module whose names it brings.
    path: Vec<&'a str>,
}

/// The `use` items of every file, by the name they give.
#[derive(Default)]
pub(super) struct Reexports<'a> {
    named: HashMap<&'a str, Vec<Reexport<'a>>>,
    /// Globs give no name, so they go by the last segment of their module.
    globs: HashMap<&'a str, Vec<Reexport<'a>>>,
}

impl<'a> Reexports<'a> {
    pub(super) fn new(files: impl Iterator<Item = (u32, &'a GraphFile, &'a FileRefs)>) -> Self {
        let mut all = Self::default();
        for (file, graph_file, refs) in files {
            for import in &refs.imports {
                all.add(file, graph_file, import);
            }
        }
        all
    }

    fn add(&mut self, file: u32, graph_file: &'a GraphFile, import: &'a Import) {
        let place = graph_file.place();
        let own_crate = place.crate_name.as_deref();
        let mut module: Vec<&str> = own_crate.into_iter().collect();
        module.extend(place.module.iter().map(String::as_str));
        module.extend(qualname_segments(&import.scope));
        let mut path = Vec::new();
        path_key_into(&import.path, own_crate, &mut path);
        // A module's `use` of its own name, as in `use super::*`, says nothing.
        let (Some(&last), false) = (module.last(), path.is_empty()) else {
            return;
        };
        let (names, name) = if import.is_glob() {
            (&mut self.globs, last)
        } else {
            (&mut self.named, import.alias.as_str())
        };
        names
            .entry(name)
            .or_default()
            .push(Reexport { file, module, path });
    }

    /// What `key` names through the `use` items of its modules, when no
    /// symbol has that full name.
    pub(super) fn follow(&self, names: &NameIndex<'a>, key: &[&'a str], sort: Sort) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut waiting = vec![key.to_vec()];
        let mut followed = 0;
        while let Some(key) = waiting.pop() {
            for (reexport, rest) in self.of(&key) {
                followed += 1;
                if followed > MAX_FOLLOWED {
                    return Vec::new();
                }
                let mut full = Vec::new();
                join_strs(&reexport.path, rest, &mut full);
                let nodes = names.across(reexport.file, &full, sort);
                if nodes.is_empty() {
                    waiting.push(full);
                }
                found.extend(nodes);
            }
        }
        found
    }

    /// Each `use` that a prefix of `key` leads to, with the rest of `key`.
    fn of<'k>(&self, key: &'k [&'a str]) -> impl Iterator<Item = (&Reexport<'a>, &'k [&'a str])> {
        (1..key.len()).flat_map(move |at| {
            let (module, rest) = key.split_at(at);
            let named = self.named.get(rest[0]).into_iter().flatten();
            let globs = module.last().and_then(|last| self.globs.get(last));
            named
                .map(move |reexport| (reexport, &rest[1..]))
                .chain(globs.into_iter().flatten().map(move |glob| (glob, rest)))
                .filter(move |(reexport, _)| reexport.module.ends_with(module))
        })
    }
}
