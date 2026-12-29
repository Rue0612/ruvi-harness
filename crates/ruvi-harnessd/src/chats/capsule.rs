//! The state of the work in a chat (decision 0106), written by code after
//! each turn.
//!
//! It is a file in the chat's directory, with the same rights and gone with
//! the chat.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use collective::capsule::TaskCapsule;

use super::turns::write_whole;
use super::{ChatError, ChatKey, Chats, lock};

/// The capsule, inside the chat's directory.
const CAPSULE_FILE: &str = "capsule.json";
/// A new [`CAPSULE_FILE`], before it takes the place of the old one.
const NEW_CAPSULE_FILE: &str = "capsule.json.new";

/// By chat. One that is missing was not read yet, or has none.
#[derive(Clone, Debug, Default)]
pub(super) struct Capsules(Arc<Mutex<HashMap<ChatKey, TaskCapsule>>>);

impl Capsules {
    pub(super) fn remove(&self, key: &ChatKey) {
        lock(&self.0).remove(key);
    }
}

impl Chats {
    /// The state of the work in the chat, once a turn started in it. One that can't
    /// be read counts as none, so the next turn starts another.
    #[must_use]
    pub fn capsule(&self, key: &ChatKey) -> Option<TaskCapsule> {
        let known = lock(&self.capsules.0).get(key).cloned();
        known.or_else(|| {
            let read = read_capsule(&self.dir(key).join(CAPSULE_FILE));
            read.unwrap_or_else(|err| {
                eprintln!("ruvi-harnessd: capsule of chat `{}`: {err}", key.id());
                None
            })
        })
    }

    /// Changes the chat's capsule, a new one for `goal` when it has none.
    /// Without `on_disk` it is known only until the daemon ends. A chat that
    /// is gone gets none.
    ///
    /// # Errors
    /// When it can't be written.
    pub(crate) fn change_capsule(
        &self,
        key: &ChatKey,
        goal: &str,
        on_disk: bool,
        change: impl FnOnce(&mut TaskCapsule),
    ) -> Result<(), ChatError> {
        let chat_lock = self.chat_lock(key);
        let _files = lock(&chat_lock);
        match self.load(key) {
            Err(ChatError::NotFound(_)) => return Ok(()),
            chat => chat?,
        };
        let mut capsule = match self.capsule(key) {
            Some(capsule) => capsule,
            None => TaskCapsule::new(new_task_id(key), goal).map_err(io::Error::other)?,
        };
        change(&mut capsule);
        let written = if on_disk {
            write_capsule(&self.dir(key), &capsule)
        } else {
            Ok(())
        };
        // Also when the disk is full: the daemon goes on with it.
        lock(&self.capsules.0).insert(key.clone(), capsule);
        written
    }
}

/// Unlike the chat's id, no later chat gets it: what a task leaves behind, such
/// as a note, would belong to another one.
fn new_task_id(key: &ChatKey) -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    format!(
        "{}-{}",
        key.id(),
        since.map_or(0, |since| since.as_millis())
    )
}

fn read_capsule(file: &Path) -> Result<Option<TaskCapsule>, ChatError> {
    let bytes = match fs::read(file) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        bytes => bytes?,
    };
    let capsule: TaskCapsule = serde_json::from_slice(&bytes)?;
    capsule.validate().map_err(io::Error::other)?;
    Ok(Some(capsule))
}

fn write_capsule(dir: &Path, capsule: &TaskCapsule) -> Result<(), ChatError> {
    let new = dir.join(NEW_CAPSULE_FILE);
    let written = write_whole(&new, &serde_json::to_vec(capsule)?);
    if let Err(err) = written.and_then(|()| fs::rename(&new, dir.join(CAPSULE_FILE))) {
        // What a full disk left half written.
        let _ = fs::remove_file(&new);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "capsule_tests.rs"]
mod tests;
