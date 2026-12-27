//! The files the user keeps out of Git in a place that is not in the project.
//! The daemon's git reads no global configuration, so without these rules a
//! file the user never commits would get into a copy.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, ErrorKind, Read as _};
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use super::{WorktreeError, WorktreeStore};
use crate::computer;
use crate::service_dirs::SERVICE_DATA_ENV;

/// The setting that names a file with more ignore rules.
pub(super) const EXCLUDES_FILE: &str = "core.excludesFile";
/// Where Ruvi puts the rules for every project for a service, which can't see
/// the user's home.
const SERVICE_IGNORE_ENV: &str = "RUVI_SERVICE_IGNORE";
/// The user's own ignore rules when their Git config names no other file,
/// under `$XDG_CONFIG_HOME` or `~/.config`.
const DEFAULT_IGNORE_FILE: &str = "git/ignore";
/// The largest file with rules that is read.
const MAX_RULES: u64 = 4 << 20;

/// Whether the daemon runs in a sandbox of Ruvi's, as the service of a project.
pub(super) fn in_a_sandbox() -> bool {
    std::env::var_os(SERVICE_DATA_ENV).is_some()
}

impl WorktreeStore {
    /// The rules of the file that this project names, or of the user's for
    /// every project.
    ///
    /// # Errors
    /// When nobody can tell the rules, or the file can't be read.
    pub fn ignore_rules(&self) -> Result<Vec<u8>, WorktreeError> {
        let file = self.ignore_file()?;
        Ok(file.map_or(Ok(Vec::new()), |file| read_rules(&file))?)
    }

    /// The file with more ignore rules: the one this project names, or the
    /// user's for every project. It may not exist, but not in a sandbox of
    /// Ruvi's: there, that means it can't be seen.
    pub(super) fn ignore_file(&self) -> Result<Option<PathBuf>, WorktreeError> {
        let service = in_a_sandbox();
        let git = self.repo();
        if git.run(&["config", "--get", EXCLUDES_FILE]).is_ok() {
            let named = git.run(&["config", "--type=path", "--get", EXCLUDES_FILE])?;
            if named.is_empty() {
                // For git too, that is no file.
                return Ok(None);
            }
            let file = self.repo_root.join(named);
            return if service { seen(file) } else { Ok(file) }.map(Some);
        }
        if service {
            return from_ruvi(std::env::var_os(SERVICE_IGNORE_ENV)).map(Some);
        }
        global_ignore_file()
    }
}

/// What the file of rules at `path` says, byte for byte: a name need not be
/// text. Nothing when there is no such file. The project can put anything
/// there, also something that never ends.
pub(super) fn read_rules(path: &Path) -> io::Result<Vec<u8>> {
    let refused = |why| io::Error::other(format!("`{}` {why}", path.display()));
    // Without this, opening a pipe waits for somebody to write in it.
    let nonblock = rustix::fs::OFlags::NONBLOCK.bits().cast_signed();
    let opened = File::options().read(true).custom_flags(nonblock).open(path);
    let file = match opened {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        opened => opened?,
    };
    if !file.metadata()?.is_file() {
        return Err(refused("is not a file"));
    }
    let mut rules = Vec::new();
    file.take(MAX_RULES + 1).read_to_end(&mut rules)?;
    if rules.len() as u64 > MAX_RULES {
        return Err(refused("is too large"));
    }
    Ok(rules)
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
    let named = named.stdout.strip_suffix(b"\n").unwrap_or_default();
    if !named.is_empty() {
        let named = OsString::from_vec(named.to_vec());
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
