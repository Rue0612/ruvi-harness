//! The list of the project's decisions, for the timeline (decision `0129`).
//!
//! It is read from the user's own copy of the project each time a client asks
//! and kept nowhere. Only names and titles leave here, never the text of a
//! file. Anyone who can write to the repository chose them, so no link is
//! followed and everything has a limit.

use std::cmp::Reverse;
use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;

use collective::roadmap::{DECISIONS_DIR, Decision, decision_number};
use rustix::fs::Dir;
use serde_json::{Value, json};

use super::ReadParams;
use crate::allowed::files::{self, FileError};
use crate::hidden_chars::show_hidden;
use crate::supervisor::{INVALID_PARAMS, RpcResult, Supervisor, parse_params};

/// Most decisions of one answer, the newest ones.
const MAX_LISTED: usize = 500;
/// Most names that the directory may have, of any kind.
const MAX_NAMES: usize = 10_000;
/// How much of each file is read, to find its title.
const MAX_START_BYTES: u64 = 1024;

/// Why the decisions can't be listed.
#[derive(Debug, thiserror::Error)]
enum ListError {
    #[error(transparent)]
    File(#[from] FileError),
    #[error("it has more than {MAX_NAMES} files")]
    TooMany,
}

impl From<io::Error> for ListError {
    fn from(err: io::Error) -> Self {
        Self::File(err.into())
    }
}

impl Supervisor {
    /// The decisions of a project, the newest first. None is not an error.
    pub(super) fn handle_roadmap_decisions(&self, params: Value) -> RpcResult {
        let req: ReadParams = parse_params(params)?;
        let root = self.repo_root_of(&req.repo_path)?;
        list(&root).map_err(|why| {
            let why = format!("`{DECISIONS_DIR}` can't be read: {why}");
            (INVALID_PARAMS, why)
        })
    }
}

/// Each decision in the project at `root`, and how many more there are.
fn list(root: &Path) -> Result<Value, ListError> {
    let mut found = Vec::new();
    let mut more = 0;
    if let Some(dir) = files::directory(root, DECISIONS_DIR)? {
        let names = names(&dir)?;
        more = names.len().saturating_sub(MAX_LISTED);
        for name in names.iter().take(MAX_LISTED) {
            found.extend(decision(&dir, name)?);
        }
    }
    Ok(json!({ "decisions": found, "more": more }))
}

/// The names of the decisions in `dir`, the highest number first.
fn names(dir: &OwnedFd) -> Result<Vec<String>, ListError> {
    let mut names = Vec::new();
    for (seen, entry) in Dir::read_from(dir)
        .map_err(io::Error::from)?
        // `.` and `..` are not files.
        .filter(|entry| !matches!(entry, Ok(it) if [c".", c".."].contains(&it.file_name())))
        .enumerate()
    {
        if seen == MAX_NAMES {
            return Err(ListError::TooMany);
        }
        let entry = entry.map_err(io::Error::from)?;
        let name = entry.file_name().to_str().ok();
        names.extend(
            name.filter(|name| decision_number(name).is_some())
                .map(str::to_owned),
        );
    }
    names.sort_by_cached_key(|name| {
        let number = decision_number(name).and_then(|number| number.parse::<u32>().ok());
        Reverse((number, name.clone()))
    });
    Ok(names)
}

/// The decision in the file `name`, or `None` when that is no plain file.
fn decision(dir: &OwnedFd, name: &str) -> Result<Option<Value>, ListError> {
    let start = match files::start(dir, name, MAX_START_BYTES) {
        Ok(Some(start)) => start,
        Ok(None) | Err(FileError::Link | FileError::NotPlain) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    Ok(Decision::from_file(name, &start).map(|decision| {
        json!({
            "number": decision.number,
            "title": show_hidden(&decision.title),
            "path": format!("{DECISIONS_DIR}/{name}"),
        })
    }))
}

#[cfg(test)]
#[path = "supervisor_roadmap_decisions_tests.rs"]
mod tests;
