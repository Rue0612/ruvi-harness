//! Chats kept on disk, so one can go on after its agent ended (harness
//! decision `0024`).
//!
//! `<data dir>/chats/<project key>/<agent id>/` holds one chat: what it is
//! ([`Chat`]), what its tab showed ([`messages`]) and the agent's own memory,
//! which is mounted in the agent's home while it runs. Only the user can read
//! it, and no sandbox but that agent's sees any of it.
//!
//! One [`Hold`] exists for each chat: the running agent has it, or whoever
//! continues or deletes the chat. So nothing is deleted under an agent, and
//! no two agents share a memory.

use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use collective::private_fs::{PRIVATE_DIR_MODE, private_options};
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use serde::{Deserialize, Serialize};

use crate::worktrees::{is_agent_id, project_key};

mod handover;
pub mod messages;

/// Directory under the data directory that holds every project's chats.
pub const CHATS_DIR: &str = "chats";
/// Default days a chat is kept after its last use.
pub const DEFAULT_SAVED_CHATS_DAYS: u32 = 30;
/// What the chat is, inside its directory.
const CHAT_FILE: &str = "chat.json";
/// A new [`CHAT_FILE`], before it takes the place of the old one.
const NEW_CHAT_FILE: &str = "chat.json.new";
/// The agent's memory, inside the chat's directory.
const MEMORY_DIR: &str = "memory";
/// One day.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Why a chat could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    /// No chat has this id.
    #[error("no saved chat `{0}`")]
    NotFound(String),
    /// Its agent runs, or it is being continued or deleted.
    #[error("`{0}` is in use; stop its agent first with `:Harness stop {0}`")]
    InUse(String),
    /// Its files could not be read or written.
    #[error("cannot use the saved chat: {0}")]
    Io(#[from] io::Error),
    /// Its description is not valid.
    #[error("the saved chat is damaged: {0}")]
    Json(#[from] serde_json::Error),
}

/// A chat, as `chat.json` keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    /// The agent's id, which is also the chat's.
    pub id: String,
    /// The agent's name in the config.
    pub backend: String,
    /// The provider's session, to go on with.
    pub session_id: String,
    /// The first message, on one line. A chat without one has nothing to
    /// keep.
    #[serde(default)]
    pub title: Option<String>,
    /// When it was used last, in seconds of Unix time.
    pub last_used: u64,
    /// Its worktree was made again and the agent was not told yet.
    #[serde(default)]
    pub remade: bool,
    /// The commit the user's reviews of the agent's work got to: the next
    /// review starts there.
    #[serde(default)]
    pub reviewed: Option<String>,
    /// They also got to the test that judged the work.
    #[serde(default)]
    pub reviewed_test: bool,
    /// The AI model the agent runs, or `None` for the one it uses by itself.
    #[serde(default)]
    pub model: Option<String>,
    /// Another agent took over and was not told the conversation yet.
    #[serde(default)]
    pub unread: bool,
    /// Which of its memories the agent has: one that takes over starts with
    /// a new one.
    #[serde(default)]
    pub memory: u32,
}

impl Chat {
    /// Whether the provider has a session to go on with: it had a turn.
    #[must_use]
    pub const fn has_session(&self) -> bool {
        self.title.is_some() && !self.unread
    }
}

/// Now, in seconds of Unix time.
#[must_use]
pub fn now() -> u64 {
    seconds(SystemTime::now())
}

fn seconds(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// Names one chat: its project and its agent's id.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ChatKey {
    project: String,
    id: String,
}

impl ChatKey {
    /// The chat of agent `id` on `repo_root`. The id comes from a client, so
    /// anything that is not one has no chat.
    pub fn new(repo_root: &Path, id: &str) -> Result<Self, ChatError> {
        if !is_agent_id(id) {
            return Err(ChatError::NotFound(id.to_owned()));
        }
        Ok(Self {
            project: project_key(repo_root),
            id: id.to_owned(),
        })
    }

    /// The agent's id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// The only right to use a chat's memory and to delete it. Dropping it gives
/// it back.
#[derive(Debug)]
pub struct Hold {
    key: ChatKey,
    held: Arc<Mutex<BTreeSet<ChatKey>>>,
}

impl Hold {
    /// The chat.
    #[must_use]
    pub const fn key(&self) -> &ChatKey {
        &self.key
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        lock(&self.held).remove(&self.key);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every saved chat.
#[derive(Clone, Debug)]
pub struct Chats {
    root: PathBuf,
    held: Arc<Mutex<BTreeSet<ChatKey>>>,
    /// One change of the files at a time.
    files: Arc<Mutex<()>>,
}

impl Chats {
    /// The chats under `data_dir`.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            root: data_dir.join(CHATS_DIR),
            held: Arc::default(),
            files: Arc::default(),
        }
    }

    fn dir(&self, key: &ChatKey) -> PathBuf {
        self.root.join(&key.project).join(&key.id)
    }

    /// Where memory `number` of the chat's agents is kept.
    #[must_use]
    pub fn memory_dir(&self, key: &ChatKey, number: u32) -> PathBuf {
        self.dir(key).join(memory_name(number))
    }

    /// Deletes every memory of the chat but `kept`, the one its agent has.
    pub fn forget_other_memories(&self, key: &ChatKey, kept: u32) -> io::Result<()> {
        let (dir, kept) = (self.dir(key), memory_name(kept));
        for name in names(&dir)? {
            if name.starts_with(MEMORY_DIR) && name != kept {
                remove_tree(&dir.join(name))?;
            }
        }
        Ok(())
    }

    /// Takes the chat, unless someone has it.
    pub fn hold(&self, key: &ChatKey) -> Result<Hold, ChatError> {
        if !lock(&self.held).insert(key.clone()) {
            return Err(ChatError::InUse(key.id.clone()));
        }
        Ok(Hold {
            key: key.clone(),
            held: Arc::clone(&self.held),
        })
    }

    /// The chat.
    pub fn load(&self, key: &ChatKey) -> Result<Chat, ChatError> {
        match fs::read(self.dir(key).join(CHAT_FILE)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                Err(ChatError::NotFound(key.id.clone()))
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Keeps `chat` in the place of what was there.
    pub fn store(&self, hold: &Hold, chat: &Chat) -> Result<(), ChatError> {
        let _files = lock(&self.files);
        self.write(&hold.key, chat)
    }

    /// Changes the chat.
    pub fn change(&self, key: &ChatKey, change: impl FnOnce(&mut Chat)) -> Result<(), ChatError> {
        let _files = lock(&self.files);
        let mut chat = self.load(key)?;
        change(&mut chat);
        self.write(key, &chat)
    }

    /// Writes [`CHAT_FILE`] whole or not at all. The caller has the files.
    fn write(&self, key: &ChatKey, chat: &Chat) -> Result<(), ChatError> {
        ensure_private_dir(&self.root)?;
        ensure_private_dir(&self.root.join(&key.project))?;
        let dir = self.dir(key);
        ensure_private_dir(&dir)?;
        let new = dir.join(NEW_CHAT_FILE);
        let mut file = private_options()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&new)?;
        file.write_all(&serde_json::to_vec(chat)?)?;
        file.sync_all()?;
        fs::rename(new, dir.join(CHAT_FILE))?;
        Ok(())
    }

    /// The chats of `repo_root` that have something to show, the one used
    /// last first.
    pub fn list(&self, repo_root: &Path) -> Result<Vec<Chat>, ChatError> {
        let project = project_key(repo_root);
        let ids = names(&self.root.join(&project))?;
        let key = |id| ChatKey {
            project: project.clone(),
            id,
        };
        // One that is damaged must not hide the others.
        let mut chats: Vec<Chat> = ids
            .into_iter()
            .filter_map(|id| self.load(&key(id)).ok())
            .filter(|chat| chat.title.is_some())
            .collect();
        chats.sort_by(|a, b| (b.last_used, &a.id).cmp(&(a.last_used, &b.id)));
        Ok(chats)
    }

    /// Deletes the chat, the agent's memory included, now.
    pub fn delete(&self, hold: &Hold) -> Result<(), ChatError> {
        let _files = lock(&self.files);
        let dir = self.dir(&hold.key);
        // What it is goes last: a chat only half deleted is still listed, so
        // the user can delete the rest.
        for name in names(&dir)?.iter().filter(|name| *name != CHAT_FILE) {
            remove_tree(&dir.join(name))?;
        }
        remove_tree(&dir)?;
        Ok(())
    }

    /// Deletes the chat when nobody has it and it has no message or was not
    /// used for `days`.
    pub fn tidy(&self, key: &ChatKey, days: u32) -> Result<(), ChatError> {
        let Ok(hold) = self.hold(key) else {
            return Ok(());
        };
        let last_used = match self.load(key) {
            Ok(chat) => chat.title.and(Some(chat.last_used)),
            // What a start that stopped halfway left.
            Err(ChatError::NotFound(_)) => None,
            // Nobody can list a damaged one, but its time still counts.
            Err(ChatError::Json(_)) => {
                let changed = fs::metadata(self.dir(key).join(CHAT_FILE))?.modified()?;
                Some(seconds(changed))
            }
            Err(err) => return Err(err),
        };
        let kept = last_used.is_some_and(|used| {
            Duration::from_secs(now().saturating_sub(used)) < DAY.saturating_mul(days)
        });
        if kept { Ok(()) } else { self.delete(&hold) }
    }

    /// Does [`Self::tidy`] on every chat of every project.
    pub fn tidy_all(&self, days: u32) -> Result<(), ChatError> {
        for project in names(&self.root)? {
            for id in names(&self.root.join(&project))? {
                let project = project.clone();
                let key = ChatKey { project, id };
                if let Err(err) = self.tidy(&key, days) {
                    eprintln!("ruvi-harnessd: chat `{}` is not deleted: {err}", key.id);
                }
            }
        }
        Ok(())
    }
}

/// The first one has no number, as before an agent could take over.
fn memory_name(number: u32) -> String {
    match number {
        0 => MEMORY_DIR.to_owned(),
        _ => format!("{MEMORY_DIR}-{number}"),
    }
}

/// The names in `dir`; none when it doesn't exist.
fn names(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let name = |entry: io::Result<fs::DirEntry>| entry.ok()?.file_name().into_string().ok();
    Ok(entries.filter_map(name).collect())
}

/// Deletes `path` and all in it, without following links. An agent wrote part
/// of it, and may have taken away the user's own rights on a directory.
fn remove_tree(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    if fs::remove_dir_all(path).is_ok() {
        return Ok(());
    }
    open_up(path)?;
    fs::remove_dir_all(path)
}

/// Gives the user every right on `dir` and the directories in it.
fn open_up(dir: &Path) -> io::Result<()> {
    fs::set_permissions(dir, Permissions::from_mode(PRIVATE_DIR_MODE))?;
    for entry in fs::read_dir(dir)?.flatten() {
        // Of the entry itself, never of what a link names.
        if entry.file_type()?.is_dir() {
            open_up(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
