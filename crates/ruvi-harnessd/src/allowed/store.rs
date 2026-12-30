//! The commands that the user allowed the agents of a project (decision
//! `0101`).
//!
//! `<data dir>/allowed/<project key>.json` holds those of one project. Only
//! the user changes them, and nothing is read from the repository. No sandbox
//! of an agent sees the file. It is a setting, not a record of work, so it
//! stays until the user removes it.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use ruvi_harness_sandbox::plain_file::read_small;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::change::{Change, TooMuch, between, fits};
use super::command::{CommandError, ExactCommand};
use super::files::{FileError, Named, look};
use crate::private_store::write_whole;
use crate::review::hex;
use crate::worktrees::project_key;

/// Directory under the data directory that holds the lists.
const ALLOWED_DIR: &str = "allowed";
/// How the file of a project ends.
const FILE_SUFFIX: &str = ".json";
/// Longest list of a project, in bytes on disk, with the text of the files
/// that its commands name.
pub const MAX_LIST_BYTES: usize = 4 * 1024 * 1024;

/// Why a command wasn't allowed, for the user.
#[derive(Debug, thiserror::Error)]
pub enum AllowError {
    /// Its text.
    #[error(transparent)]
    Command(#[from] CommandError),
    /// A file it names.
    #[error("`{path}` can't be in an allowed command: {why}")]
    File {
        /// The path in the project.
        path: String,
        /// What is wrong with it.
        why: FileError,
    },
    /// The program should be in the project and isn't.
    #[error("the project has no file `{0}` to run")]
    NoProgram(String),
    /// More than [`MAX_LIST_BYTES`].
    #[error("the allowed commands of this project take too much space; remove one first")]
    Full,
    /// The list can't be read or written.
    #[error("the allowed commands can't be changed: {0}")]
    Io(#[from] io::Error),
}

/// A command, and the files it names as they were when it was allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allowed {
    command: ExactCommand,
    files: BTreeMap<String, Named>,
    since: SystemTime,
}

/// [`Allowed`] on disk.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SavedCommand {
    command: String,
    files: BTreeMap<String, Named>,
    /// In seconds since 1970.
    since: u64,
}

/// The file of one project.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Saved {
    repo_root: PathBuf,
    commands: Vec<SavedCommand>,
}

impl Allowed {
    /// Allows `text` with its files as they are in `worktree`.
    ///
    /// # Errors
    /// Why it can't be allowed.
    pub fn new(text: &str, worktree: &Path, since: SystemTime) -> Result<Self, AllowError> {
        let command = ExactCommand::parse(text)?;
        let mut files = BTreeMap::new();
        for path in command.paths() {
            let named = look(worktree, path).map_err(|why| AllowError::File {
                path: path.clone(),
                why,
            })?;
            files.insert(path.clone(), named);
        }
        let runs = |path: &String| matches!(files.get(path), Some(Named::File(_)));
        if command.is_in_project() && !command.project_program().as_ref().is_some_and(runs) {
            return Err(AllowError::NoProgram(command.program().to_owned()));
        }
        Ok(Self {
            command,
            files,
            since,
        })
    }

    /// The command.
    #[must_use]
    pub const fn command(&self) -> &ExactCommand {
        &self.command
    }

    /// When the user allowed it.
    #[must_use]
    pub const fn since(&self) -> SystemTime {
        self.since
    }

    /// The named files that are not as they were when the user allowed the
    /// command. One that can't be read counts as changed.
    #[must_use]
    pub fn changed_in(&self, worktree: &Path) -> Vec<&str> {
        let same = |path: &str, was: &Named| look(worktree, path).is_ok_and(|now| now == *was);
        self.files
            .iter()
            .filter(|(path, was)| !same(path, was))
            .map(|(path, _)| path.as_str())
            .collect()
    }

    /// How each file it names is other than `old` says of its path. One that
    /// `old` can't read counts too.
    ///
    /// # Errors
    /// When that is too much for the user to read.
    pub fn changes_from<'a>(
        &self,
        old: impl Fn(&str) -> Option<Cow<'a, Named>>,
    ) -> Result<Vec<Change>, TooMuch> {
        let changes = self.files.iter().filter_map(|(path, now)| {
            let was = old(path);
            (was.as_deref() != Some(now)).then(|| between(path, was.as_deref(), now))
        });
        let changes: Vec<Change> = changes.collect();
        fits(&changes).then_some(changes).ok_or(TooMuch)
    }

    /// What stood at `path`, one that it names, when the user allowed it.
    #[must_use]
    pub fn named(&self, path: &str) -> Option<&Named> {
        self.files.get(path)
    }

    /// The path and the text of each file it names, as the user allowed them.
    #[must_use]
    pub fn texts(&self) -> Vec<(&str, &str)> {
        let texts = self.files.iter().filter_map(|(path, named)| match named {
            Named::File(text) => Some((path.as_str(), text.as_str())),
            Named::Missing | Named::Directory => None,
        });
        texts.collect()
    }

    /// Changes with the command and with any of its files, so an answer is
    /// about what the user was shown.
    #[must_use]
    pub fn seen(&self) -> String {
        let whole = json!([self.command.text(), self.files]);
        hex(&Sha256::digest(whole.to_string().as_bytes()))
    }

    fn save(&self) -> SavedCommand {
        let since = self.since.duration_since(SystemTime::UNIX_EPOCH);
        SavedCommand {
            command: self.command.text().to_owned(),
            files: self.files.clone(),
            since: since.unwrap_or_default().as_secs(),
        }
    }

    /// Checks what is on disk as if the user wrote it now.
    fn load(saved: SavedCommand) -> io::Result<Self> {
        let command = ExactCommand::parse(&saved.command)
            .map_err(|err| io::Error::new(ErrorKind::InvalidData, err))?;
        if !command.paths().iter().eq(saved.files.keys()) {
            return Err(invalid("a command and its files do not fit"));
        }
        let since = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(saved.since));
        Ok(Self {
            command,
            files: saved.files,
            since: since.ok_or_else(|| invalid("a time is out of range"))?,
        })
    }
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, why)
}

/// The allowed commands of every project.
#[derive(Clone, Debug)]
pub struct AllowedCommands {
    dir: PathBuf,
    /// Held while a list changes.
    changing: Arc<Mutex<()>>,
}

impl AllowedCommands {
    /// Those under `data_dir`.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join(ALLOWED_DIR),
            changing: Arc::default(),
        }
    }

    /// Those of the project at `root`, the oldest first.
    ///
    /// # Errors
    /// When the list can't be read or is damaged. Nothing is allowed then.
    pub fn list(&self, root: &Path) -> io::Result<Vec<Allowed>> {
        let path = self.dir.join(name_of(root));
        read(&path, root).map_err(|err| {
            let mut why = format!("`{}` can't be read: {err}", path.display());
            if matches!(
                err.kind(),
                ErrorKind::InvalidData | ErrorKind::UnexpectedEof
            ) {
                why.push_str("; delete it to start it again");
            }
            io::Error::new(err.kind(), why)
        })
    }

    /// Allows `text` in the project at `root`, with the files it names as
    /// they are in `worktree`, where the user saw them. In place of the same
    /// command, if it is there.
    ///
    /// # Errors
    /// Why it isn't allowed. The list stays as it was.
    pub fn allow(
        &self,
        root: &Path,
        text: &str,
        worktree: &Path,
        now: SystemTime,
    ) -> Result<(), AllowError> {
        self.keep(root, Allowed::new(text, worktree, now)?)
    }

    /// Like [`Self::allow`], for a command that was looked at before.
    ///
    /// # Errors
    /// When the list can't be changed. It stays as it was.
    pub fn keep(&self, root: &Path, new: Allowed) -> Result<(), AllowError> {
        self.change(root, |list| {
            list.retain(|old| !old.command.is_same(&new.command));
            list.push(new);
        })
    }

    /// Takes the command with exactly this text back, when it is there.
    ///
    /// # Errors
    /// When the list can't be changed. The command stays then.
    pub fn remove(&self, root: &Path, text: &str) -> Result<(), AllowError> {
        self.change(root, |list| list.retain(|old| old.command.text() != text))
    }

    fn change(
        &self,
        root: &Path,
        change: impl FnOnce(&mut Vec<Allowed>),
    ) -> Result<(), AllowError> {
        // It holds nothing, so a panic leaves it usable.
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut list = self.list(root)?;
        change(&mut list);
        let saved = Saved {
            repo_root: root.to_path_buf(),
            commands: list.iter().map(Allowed::save).collect(),
        };
        let bytes = serde_json::to_vec(&saved).map_err(io::Error::from)?;
        if bytes.len() > MAX_LIST_BYTES {
            return Err(AllowError::Full);
        }
        write_whole(&self.dir, &name_of(root), &bytes)?;
        Ok(())
    }
}

fn read(path: &Path, root: &Path) -> io::Result<Vec<Allowed>> {
    let bytes = match read_small(path, MAX_LIST_BYTES) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        bytes => bytes?,
    };
    let saved: Saved = serde_json::from_slice(&bytes)?;
    if saved.repo_root != root {
        return Err(invalid("it is of another project"));
    }
    saved.commands.into_iter().map(Allowed::load).collect()
}

fn name_of(root: &Path) -> String {
    format!("{}{FILE_SUFFIX}", project_key(root))
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
