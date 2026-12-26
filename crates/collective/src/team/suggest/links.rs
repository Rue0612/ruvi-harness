//! How strongly the modules of a project are tied.
//!
//! A module is a Rust file with its tests: `git.rs`, `git_tests.rs` and
//! `git/mod.rs` are one. Three signs tie two of them, and each sign has the
//! same say in total: uses, changes in the same commit, and near names.

use std::collections::{BTreeMap, BTreeSet};

use super::{Evidence, weight};
use crate::plan::Item;

/// The weight between two modules, the lower index first.
pub type Weights = BTreeMap<(usize, usize), f64>;

/// How a Rust file ends.
const RUST_SUFFIX: &str = ".rs";
/// Endings that don't make another module.
const SAME_MODULE: [&str; 6] = ["/mod", "/lib", "/main", "/tests", "_tests", "_test"];
/// Directories whose files try or measure the code of all the others.
const TRY_DIRS: [&str; 3] = ["tests", "benches", "examples"];
/// Between the parts of a path.
pub const SEPARATOR: char = '/';
/// Between the words of a file's name.
pub const WORD_SEPARATOR: char = '_';
/// A commit that changes more modules is a sweep, and ties nothing.
const MAX_COMMIT_MODULES: usize = 30;
/// Modules with near names, over which the name says too little. It also
/// limits the pairs.
const MAX_NEAR: usize = 200;
/// A module is busy when more than one in this many commits changes it...
const BUSY_ONE_IN: usize = 8;
/// ...and at least this many do.
const BUSY_COMMITS: usize = 8;

/// The modules of a project and what ties them.
pub struct Links {
    /// Each module, sorted.
    pub modules: Vec<String>,
    /// What ties them. A busy one has no ties.
    pub weights: Weights,
    /// Those that many commits change.
    pub busy: BTreeSet<usize>,
}

/// The module of the file `path`: none if it is not Rust, or only tries the
/// code of others.
pub fn unit_of(path: &str) -> Option<String> {
    let mut module = path.strip_suffix(RUST_SUFFIX)?;
    let mut dirs = module.split(SEPARATOR);
    dirs.next_back();
    if dirs.any(|dir| TRY_DIRS.contains(&dir)) {
        return None;
    }
    // `git/mod_tests.rs` has two of them.
    while let Some(rest) = SAME_MODULE.iter().find_map(|end| module.strip_suffix(end)) {
        module = rest;
    }
    Some(module.to_owned())
}

impl Links {
    pub fn new(files: &[Item], evidence: &Evidence<'_>) -> Self {
        let modules: BTreeSet<String> = files.iter().filter_map(|f| unit_of(f.path())).collect();
        let modules: Vec<String> = modules.into_iter().collect();
        let index = |path: &str| modules.binary_search(&unit_of(path)?).ok();

        let commits: Vec<BTreeSet<usize>> = evidence
            .history
            .iter()
            .map(|paths| paths.iter().filter_map(|path| index(path)).collect())
            .filter(|changed: &BTreeSet<usize>| (1..=MAX_COMMIT_MODULES).contains(&changed.len()))
            .collect();
        let busy = busy(&commits);

        let mut weights = Weights::new();
        for mut sign in [used(evidence, index), together(&commits), near(&modules)] {
            sign.retain(|(a, b), _| !busy.contains(a) && !busy.contains(b));
            let total: f64 = sign.values().sum();
            for (pair, tie) in sign {
                *weights.entry(pair).or_default() += tie / total;
            }
        }
        Self {
            modules,
            weights,
            busy,
        }
    }
}

/// The modules that many of `commits` change.
fn busy(commits: &[BTreeSet<usize>]) -> BTreeSet<usize> {
    let mut changes: BTreeMap<usize, usize> = BTreeMap::new();
    for &module in commits.iter().flatten() {
        *changes.entry(module).or_default() += 1;
    }
    changes.retain(|_, count| *count >= BUSY_COMMITS && *count * BUSY_ONE_IN > commits.len());
    changes.into_keys().collect()
}

/// Ties the modules that use each other. A thing that everybody uses says
/// less, and so does each further use of the same one.
fn used(evidence: &Evidence<'_>, index: impl Fn(&str) -> Option<usize>) -> Weights {
    let mut counts: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    let mut users: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (&(from, to), &count) in &evidence.uses {
        if let (Some(from), Some(to)) = (index(from), index(to))
            && from != to
        {
            *counts.entry((from, to)).or_default() += count;
            users.entry(to).or_default().insert(from);
        }
    }
    let mut weights = Weights::new();
    for ((from, to), count) in counts {
        let tie = (f64::from(count) / weight(users[&to].len())).sqrt();
        *weights.entry(ordered(from, to)).or_default() += tie;
    }
    weights
}

/// Ties the modules that the same commit changes.
fn together(commits: &[BTreeSet<usize>]) -> Weights {
    let mut weights = Weights::new();
    for commit in commits {
        tie_all(&commit.iter().copied().collect::<Vec<_>>(), &mut weights);
    }
    weights
}

/// Ties the modules of the same directory, and more those that also start
/// with the same word: `ui/chat.rs`, `ui/chat_card.rs` and `ui/chat/`.
fn near(modules: &[String]) -> Weights {
    let mut places: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (index, module) in modules.iter().enumerate() {
        let (dir, name) = module.rsplit_once(SEPARATOR).unwrap_or(("", module));
        let word = name.split(WORD_SEPARATOR).next().unwrap_or(name);
        places.entry((dir, "")).or_default().push(index);
        places.entry((dir, word)).or_default().push(index);
        // The module that a directory belongs to is in it too.
        places.entry((module, "")).or_default().push(index);
    }
    let mut weights = Weights::new();
    for near in places.values().filter(|near| near.len() <= MAX_NEAR) {
        tie_all(near, &mut weights);
    }
    weights
}

/// Ties each pair of `modules`, which are sorted. Each module gets 1 in all,
/// so many together say less about each pair.
fn tie_all(modules: &[usize], weights: &mut Weights) {
    let tie = 1.0 / weight(modules.len().saturating_sub(1).max(1));
    for (at, &a) in modules.iter().enumerate() {
        for &b in &modules[at + 1..] {
            *weights.entry(ordered(a, b)).or_default() += tie;
        }
    }
}

fn ordered(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}
