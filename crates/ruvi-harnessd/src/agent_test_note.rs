//! The note the daemon writes by itself when a test that used to pass fails
//! with an agent's change (`docs/memory-design.md` §5). No model writes it.
//!
//! It says "failed with" and never "broke": code accepted before may be the
//! cause.
//!
//! Other tasks see this note without the user's yes, and what a test run
//! prints is under the agent's control. So the note names only files and
//! tests that are in the code the user accepted.

use std::collections::BTreeMap;
use std::fmt::{Debug, Write as _};
use std::sync::Arc;

use collective::cartography::symbol::{FileSymbols, SymbolKind};
use collective::memory::anchor::Anchor;
use collective::memory::events::Evidence;
use collective::memory::note::{MAX_ANCHORS, MAX_TITLE_CHARS};
use collective::memory::provenance::Provenance;
use collective::memory::store::NewNote;

use crate::cartography::TreeSymbols;

/// What the daemon saw, in the note's origin.
const WHAT: &str = "test run";
/// A change of more files than this says little of what broke a test.
pub const MAX_CHANGED_FILES: usize = 3;
/// Between the modules of a test's name.
const SEPARATOR: &str = "::";
/// Between the folders of a path.
const FOLDER: char = '/';

/// Between modules in the name of a file.
const IN_FILE_NAME: &str = "_";

/// The accepted code, and what the agent changed in it.
#[derive(Clone, Debug)]
pub struct AgentWork {
    /// The symbols of the accepted code.
    pub accepted: Arc<TreeSymbols>,
    /// Every path that differs from it.
    pub changed: Vec<String>,
}

/// Tells the [`AgentWork`] of one agent.
pub trait WorkSource: Send + Sync + Debug {
    /// As it is now.
    ///
    /// # Errors
    /// Why it can't be told.
    fn work(&self) -> Result<AgentWork, String>;
}

/// The note that `broken` tests failed with the files of `work`. `None` when
/// the change is too large, or holds nothing of the accepted code to name.
#[must_use]
pub fn broke(work: &AgentWork, broken: &[String], evidence: Evidence) -> Option<NewNote> {
    if work.changed.len() > MAX_CHANGED_FILES {
        return None;
    }
    let is_changed = |path: &str| work.changed.iter().any(|changed| changed == path);
    let accepted = &work.accepted.files;
    let files: Vec<&str> = accepted
        .keys()
        .map(String::as_str)
        .filter(|path| is_changed(path))
        .collect();
    let first = files.first()?;
    let tests: Vec<(String, Anchor)> = broken
        .iter()
        .filter_map(|test| find(accepted, test))
        // A test the agent edited itself breaks for no surprise.
        .filter(|(file, _)| !is_changed(file.path()))
        .filter_map(|(file, name)| {
            let anchor = file.anchor(&name, SymbolKind::Fn).ok()?;
            Some((format!("`{name}` in `{}`", file.path()), anchor))
        })
        .take(MAX_ANCHORS)
        .collect();
    let (test, _) = tests.first()?;
    let mut title = format!("{test} failed with a change in `{first}`");
    if title.chars().count() > MAX_TITLE_CHARS {
        title = format!("{test} failed after a change");
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return None;
    }
    let mut body = String::from("Changed:\n");
    for file in &files {
        let _ = writeln!(body, "- `{file}`");
    }
    body.push_str("\nTests that used to pass and failed:\n");
    for (test, _) in &tests {
        let _ = writeln!(body, "- {test}");
    }
    Some(NewNote {
        title,
        body,
        task: None,
        provenance: Provenance::Derived {
            what: WHAT.to_owned(),
        },
        anchors: tests.into_iter().map(|(_, anchor)| anchor).collect(),
        evidence: Some(evidence),
    })
}

/// The one function of `files` that `test`, as libtest prints it, can be, by
/// its file and its name there. A name that fits several is none: the harness
/// never guesses.
fn find<'a>(
    files: &'a BTreeMap<String, FileSymbols>,
    test: &str,
) -> Option<(&'a FileSymbols, String)> {
    let parts: Vec<&str> = test.split(SEPARATOR).collect();
    let name = parts.last()?;
    let mut fits: Vec<(usize, &FileSymbols, &str)> = Vec::new();
    for file in files.values() {
        for symbol in file.symbols() {
            let own: Vec<&str> = symbol.qualname.split(SEPARATOR).collect();
            if symbol.kind == SymbolKind::Fn && own.last() == Some(name) && parts.ends_with(&own) {
                let modules = &parts[..parts.len() - own.len()];
                fits.push((shared(file.path(), modules), file, &symbol.qualname));
            }
        }
    }
    let best = fits.iter().map(|(shared, ..)| *shared).max()?;
    let mut best = fits.into_iter().filter(|(shared, ..)| *shared == best);
    let (_, file, name) = best.next()?;
    best.next().is_none().then(|| (file, name.to_owned()))
}

/// How many of `modules` are folders or the file of `path`. A file may also
/// have several in its name, as `store_tests.rs` has `store::tests`.
fn shared(path: &str, modules: &[&str]) -> usize {
    let path = path.strip_suffix(".rs").unwrap_or(path);
    let folders: Vec<&str> = path.split(FOLDER).collect();
    if folders.last() == Some(&modules.join(IN_FILE_NAME).as_str()) {
        return modules.len();
    }
    modules
        .iter()
        .filter(|module| folders.contains(module))
        .count()
}

#[cfg(test)]
#[path = "agent_test_note_tests.rs"]
pub(crate) mod tests;
