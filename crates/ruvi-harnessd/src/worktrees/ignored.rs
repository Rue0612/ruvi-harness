//! The files the user keeps out of Git in a place that is not in the project.
//! The daemon's git reads no global configuration, so without these rules a
//! file the user never commits would get into a copy.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::photo::read_or_empty;
use super::{WorktreeError, WorktreeStore};
use crate::clients::SERVICES_ENV;
use crate::computer;

/// The setting that names a file with more ignore rules.
pub(super) const EXCLUDES_FILE: &str = "core.excludesFile";
/// Where Ruvi puts the rules for every project for a service, which can't see
/// the user's home.
const SERVICE_IGNORE_ENV: &str = "RUVI_SERVICE_IGNORE";
/// The user's own ignore rules when their Git config names no other file,
/// under `$XDG_CONFIG_HOME` or `~/.config`.
const DEFAULT_IGNORE_FILE: &str = "git/ignore";

impl WorktreeStore {
    /// The text of [`WorktreeStore::ignore_file`].
    ///
    /// # Errors
    /// When nobody can tell the rules, or the file can't be read.
    pub fn ignore_rules(&self) -> Result<String, WorktreeError> {
        let file = self.ignore_file()?;
        Ok(file.map_or(Ok(String::new()), |file| read_or_empty(&file))?)
    }

    /// The file with more ignore rules: the one this project names, or the
    /// user's for every project. It may not exist, but not in a sandbox of
    /// Ruvi's: there, that means it can't be seen.
    pub(super) fn ignore_file(&self) -> Result<Option<PathBuf>, WorktreeError> {
        let service = std::env::var_os(SERVICES_ENV).is_some();
        let git = self.repo();
        if git.run(&["config", "--get", EXCLUDES_FILE]).is_ok() {
            let named = git.run(&["config", "--type=path", "--get", EXCLUDES_FILE])?;
            let file = self.repo_root.join(named);
            return if service { seen(file) } else { Ok(file) }.map(Some);
        }
        if service {
            return from_ruvi(std::env::var_os(SERVICE_IGNORE_ENV)).map(Some);
        }
        global_ignore_file()
    }
}

/// The file `named` by Ruvi with the rules for every project.
fn from_ruvi(named: Option<OsString>) -> Result<PathBuf, WorktreeError> {
    let named = named.ok_or(WorktreeError::NoIgnoreRules(None))?;
    seen(PathBuf::from(named))
}

fn seen(file: PathBuf) -> Result<PathBuf, WorktreeError> {
    if file.is_absolute() && file.is_file() {
        Ok(file)
    } else {
        Err(WorktreeError::NoIgnoreRules(Some(file)))
    }
}

/// The file with the user's rules for every project, from their home.
fn global_ignore_file() -> Result<Option<PathBuf>, WorktreeError> {
    let named = computer::program("git")?
        .args(["config", "--global", "--includes", "--type=path"])
        .args(["--get", EXCLUDES_FILE])
        .output()?;
    let named = String::from_utf8_lossy(&named.stdout).trim().to_owned();
    if !named.is_empty() {
        return Ok(Some(PathBuf::from(named)));
    }
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| Path::new(&home).join(".config")));
    Ok(config.map(|config| config.join(DEFAULT_IGNORE_FILE)))
}

#[cfg(test)]
#[path = "ignored_tests.rs"]
mod tests;
