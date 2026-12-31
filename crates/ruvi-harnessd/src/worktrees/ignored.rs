//! The files the user keeps out of Git in a place that is not in the project.
//! The daemon's git reads no global configuration, so without these rules a
//! file the user never commits would get into a copy.

use std::ffi::OsString;
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::plain_file;

use super::{WorktreeError, WorktreeStore};
use crate::computer;
use crate::git::run_in_time;
use crate::service_dirs::SERVICE_DATA_ENV;

/// The setting that names a file with more ignore rules.
pub(super) const EXCLUDES_FILE: &str = "core.excludesFile";
/// Where Ruvi puts the rules for every project for a service, which can't see
/// the user's home.
const SERVICE_IGNORE_ENV: &str = "RUVI_SERVICE_IGNORE";
/// The user's own ignore rules when their Git config names no other file,
/// under `$XDG_CONFIG_HOME` or `~/.config`.
const DEFAULT_IGNORE_FILE: &str = "git/ignore";
/// Where Git's configuration is not the project's.
const USER_SCOPES: &[&[u8]] = &[b"system", b"global"];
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
        let is_named = match git.run(&["config", "--get", EXCLUDES_FILE]) {
            Err(err) if err.is_late() => return Err(err.into()),
            found => found.is_ok(),
        };
        if is_named {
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
        global_ignore_file(&self.repo_root)
    }
}

/// What the file of rules at `path` says, byte for byte: a name need not be
/// text. Nothing when there is no such file. The project can put anything
/// there, also something that never ends.
pub(super) fn read_rules(path: &Path) -> io::Result<Vec<u8>> {
    let refused = |why| io::Error::other(format!("`{}` {why}", path.display()));
    let limit = usize::try_from(MAX_RULES).unwrap_or(usize::MAX);
    match plain_file::read_small(path, limit) {
        Ok(rules) => Ok(rules),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) if err.kind() == ErrorKind::FileTooLarge => Err(refused("is too large")),
        Err(err) if err.kind() == ErrorKind::InvalidInput => {
            if std::fs::metadata(path).is_ok_and(|found| is_null(&found)) {
                Ok(Vec::new())
            } else {
                Err(refused("is not a file"))
            }
        }
        Err(err) => Err(err),
    }
}

/// Whether it is `/dev/null`, a common way to say that there are no rules.
fn is_null(found: &Metadata) -> bool {
    found.file_type().is_char_device()
        && std::fs::metadata("/dev/null").is_ok_and(|null| null.rdev() == found.rdev())
}

/// The file `named` by Ruvi with the rules for every project.
fn from_ruvi(named: Option<OsString>) -> Result<PathBuf, WorktreeError> {
    let named = named.ok_or(WorktreeError::NoIgnoreRules(None))?;
    seen(PathBuf::from(named))
}

fn seen(file: PathBuf) -> Result<PathBuf, WorktreeError> {
    let there = |found: Metadata| found.is_file() || is_null(&found);
    if file.is_absolute() && file.metadata().is_ok_and(there) {
        Ok(file)
    } else {
        Err(WorktreeError::NoIgnoreRules(Some(file)))
    }
}

/// The file with the user's rules for every project, from their home.
/// Asked for in the project at `repo_root`, since their configuration can depend
/// on where it is.
fn global_ignore_file(repo_root: &Path) -> Result<Option<PathBuf>, WorktreeError> {
    let args = ["config", "--show-scope", "--includes", "--type=path", "-z"];
    let args = [&args[..], &["--get-all", EXCLUDES_FILE]].concat();
    let mut git = computer::program("git")?;
    git.arg("-C").arg(repo_root).args(&args);
    let listed = run_in_time(&mut git, &args, None)?;
    match listed.status.code() {
        Some(0) => {
            if let Some(named) = last_of_the_user(&listed.stdout) {
                return Ok(Some(named).filter(|file| !file.as_os_str().is_empty()));
            }
        }
        // It is set nowhere.
        Some(1) => {}
        _ => {
            let why = String::from_utf8_lossy(&listed.stderr).trim().to_owned();
            return Err(io::Error::other(format!("git config: {why}")).into());
        }
    }
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| Path::new(&home).join(".config")));
    Ok(config.map(|config| config.join(DEFAULT_IGNORE_FILE)))
}

/// The last value in `listed`, scopes and values in turn, that is not the
/// project's own.
fn last_of_the_user(listed: &[u8]) -> Option<PathBuf> {
    let parts: Vec<_> = listed.split(|byte| *byte == 0).collect();
    let (pairs, _) = parts.as_chunks::<2>();
    let mut last_first = pairs.iter().rev();
    let [_, named] = last_first.find(|[scope, _]| USER_SCOPES.contains(scope))?;
    Some(PathBuf::from(OsString::from_vec(named.to_vec())))
}

#[cfg(test)]
#[path = "ignored_tests.rs"]
mod tests;
