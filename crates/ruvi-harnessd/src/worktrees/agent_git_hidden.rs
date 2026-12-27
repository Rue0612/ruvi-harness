//! The env files of a version, whose text stays out of the git directory a
//! sandboxed worktree sees (decision 0067).
//!
//! The sandbox masks the same files in the worktree. Commits keep their real
//! ids, so git still names the text by its id: a replacement (`git replace`)
//! makes it show [`HIDDEN_VALUE`] there, in place of an error.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use ruvi_harness_sandbox::{HIDDEN_VALUE, is_secret_env_name};

use crate::git::{Git, GitError};

/// Lists the files of a version: `<mode> <type> <id>\t<path>`, NUL-delimited.
/// Replacements are off, as they are when git packs that version.
const LIST_FILES: &[&str] = &["--no-replace-objects", "ls-tree", "-r", "-z", "--full-tree"];
/// Git's mode of a link, whose text is only the path it points to.
const LINK_MODE: &str = "120000";
/// Git's type of a file's text.
const BLOB_TYPE: &str = "blob";
/// Writes a text as an object and prints its id.
const WRITE_OBJECT: &[&str] = &["hash-object", "-w", "--stdin"];
/// Prints a text's id.
const ID_OF: &[&str] = &["hash-object", "--stdin"];
/// Tells git's index not to compare a file with the one in the worktree.
const SKIP_WORKTREE: &[&str] = &["update-index", "-z", "--skip-worktree", "--stdin"];

/// The env files of one version.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct HiddenFiles {
    /// Ids of the texts to leave out.
    ids: BTreeSet<String>,
    /// The files, each path ending in a NUL.
    paths: String,
}

impl HiddenFiles {
    /// Those of the commit `tip` of `real`.
    pub(super) fn of(real: &Git, tip: &str) -> Result<Self, GitError> {
        let mut files = listed(&real.run_raw_bytes(&[LIST_FILES, &[tip]].concat())?);
        if !files.ids.is_empty() {
            // It has nothing to hide, and any other file can be empty.
            files.ids.remove(&real.run_with_input(ID_OF, "")?);
        }
        Ok(files)
    }

    /// Lines for `git pack-objects --revs` that leave the texts out.
    pub(super) fn exclusions(&self) -> String {
        self.ids.iter().fold(String::new(), |mut lines, id| {
            let _ = writeln!(lines, "^{id}");
            lines
        })
    }

    /// Makes `git` show [`HIDDEN_VALUE`] for each text.
    pub(super) fn replace_texts(&self, git: &Git) -> Result<(), GitError> {
        if self.ids.is_empty() {
            return Ok(());
        }
        let shown = git.run_with_input(WRITE_OBJECT, &format!("{HIDDEN_VALUE}\n"))?;
        let mut updates = String::new();
        // A replacement of the shown text by itself would never end.
        for id in self.ids.iter().filter(|id| **id != shown) {
            let _ = writeln!(updates, "update refs/replace/{id} {shown}");
        }
        git.run_with_input(&["update-ref", "--stdin"], &updates)?;
        Ok(())
    }

    /// Makes the index of `git` take the files as unchanged: what the sandbox
    /// shows in their place is not the agent's work.
    pub(super) fn skip_in_index(&self, git: &Git) -> Result<(), GitError> {
        if !self.paths.is_empty() {
            git.run_with_input(SKIP_WORKTREE, &self.paths)?;
        }
        Ok(())
    }
}

/// The env files in the output of [`LIST_FILES`]. A text that an ordinary
/// file has too is not left out: the agent reads it there.
fn listed(listing: &[u8]) -> HiddenFiles {
    let mut files = HiddenFiles::default();
    let mut ordinary = BTreeSet::new();
    for entry in listing.split(|byte| *byte == 0) {
        let Some(tab) = entry.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let (about, path) = (String::from_utf8_lossy(&entry[..tab]), &entry[tab + 1..]);
        let mut about = about.split(' ');
        let (Some(mode), Some(BLOB_TYPE), Some(id)) = (about.next(), about.next(), about.next())
        else {
            continue;
        };
        if !is_masked(path, mode == LINK_MODE) {
            ordinary.insert(id.to_owned());
            continue;
        }
        files.ids.insert(id.to_owned());
        // Git's input is text here. A file left out only shows as changed.
        if let Ok(path) = std::str::from_utf8(path) {
            files.paths.push_str(path);
            files.paths.push('\0');
        }
    }
    files.ids.retain(|id| !ordinary.contains(id));
    files
}

/// Whether the sandbox masks the file at `path`: by its own name, unless it
/// is a link, or by that of a directory it is in.
fn is_masked(path: &[u8], is_link: bool) -> bool {
    let secret = |name: &[u8]| std::str::from_utf8(name).is_ok_and(is_secret_env_name);
    let mut names = path.rsplit(|byte| *byte == b'/');
    let own = names.next().is_some_and(secret);
    (own && !is_link) || names.any(secret)
}

#[cfg(test)]
#[path = "agent_git_hidden_tests.rs"]
mod tests;
