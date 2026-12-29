//! The turns of a chat whose blocks no Ruvi saved yet (decision 0077).
//!
//! One that ended is a file in the chat's directory, with the same rights
//! and gone with the chat, so the daemon may end before a Ruvi comes. The
//! Ruvi that shows it saves its blocks, and then the turn goes.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex};

use collective::private_fs::private_options;
use ruvi_harness_sandbox::private_fs::ensure_private_dir;
use serde_json::Value;

use super::fs_ops::names;
use super::{ChatError, ChatKey, Chats, lock};
use crate::kept_turn::KeptTurn;

/// Most turns that ended kept for one chat. The oldest go first.
pub const MAX_KEPT_TURNS: usize = 4;
/// Directory inside the chat's, one file for each turn.
const TURNS_DIR: &str = "turns";
/// After a turn's key.
const TURN_SUFFIX: &str = ".json";
/// After that, until the file is whole.
const NEW_SUFFIX: &str = ".new";

/// By chat, the oldest turn first. A chat that is missing was not read yet.
#[derive(Clone, Debug, Default)]
pub(super) struct KeptTurns(Arc<Mutex<HashMap<ChatKey, Vec<Arc<KeptTurn>>>>>);

impl KeptTurns {
    pub(super) fn remove(&self, key: &ChatKey) {
        lock(&self.0).remove(key);
    }
}

impl Chats {
    /// The chat's turns, read from the disk the first time.
    fn with_turns<T>(&self, key: &ChatKey, of: impl FnOnce(&mut Vec<Arc<KeptTurn>>) -> T) -> T {
        let mut chats = lock(&self.turns.0);
        let read = || read_turns(&self.dir(key).join(TURNS_DIR));
        of(chats.entry(key.clone()).or_insert_with(read))
    }

    /// A turn in `mode` starts in the chat.
    pub(crate) fn keep_turn(&self, key: &ChatKey, mode: &str) -> Arc<KeptTurn> {
        self.with_turns(key, |turns| {
            let mut lost = 0;
            while turns.len() >= MAX_KEPT_TURNS
                && let Some(oldest) = turns.iter().position(|turn| turn.has_ended())
            {
                let oldest = turns.remove(oldest);
                lost += oldest.lost + 1;
                self.delete_turn(key, oldest.key());
            }
            let turn = Arc::new(KeptTurn::new(mode, lost));
            turns.push(Arc::clone(&turn));
            turn
        })
    }

    /// `turn` ended with `end`. Without `on_disk` it is known only until the
    /// daemon ends. One of a chat that is gone is not written.
    pub(crate) fn end_turn(&self, key: &ChatKey, turn: &KeptTurn, end: Value, on_disk: bool) {
        if on_disk && let Err(err) = self.write_turn(key, turn, &end) {
            eprintln!(
                "ruvi-harnessd: the last turn of chat `{}` is not kept: {err}",
                key.id()
            );
        }
        // After the file, so that whoever hears of the end can delete it.
        turn.end(end);
    }

    fn write_turn(&self, key: &ChatKey, turn: &KeptTurn, end: &Value) -> Result<(), ChatError> {
        let chat_lock = self.chat_lock(key);
        let _files = lock(&chat_lock);
        match self.load(key) {
            Err(ChatError::NotFound(_)) => return Ok(()),
            chat => chat?,
        };
        let dir = self.dir(key).join(TURNS_DIR);
        ensure_private_dir(&dir)?;
        let name = format!("{}{TURN_SUFFIX}", turn.key());
        let new = dir.join(format!("{name}{NEW_SUFFIX}"));
        let written = write_whole(&new, &turn.ended(end)?);
        if let Err(err) = written.and_then(|()| fs::rename(&new, dir.join(name))) {
            // What a full disk left half written.
            let _ = fs::remove_file(&new);
            return Err(err.into());
        }
        Ok(())
    }

    /// The chat's turns that no Ruvi saved, the oldest first.
    pub(crate) fn kept_turns(&self, key: &ChatKey) -> Vec<Arc<KeptTurn>> {
        self.with_turns(key, |turns| turns.clone())
    }

    /// A Ruvi saved the blocks of turn `name`, so nothing of it is kept.
    pub(crate) fn turn_saved(&self, key: &ChatKey, name: &str) {
        self.with_turns(key, |turns| {
            // The name comes from a client: only one of a turn is a file.
            if let Some(at) = turns.iter().position(|turn| turn.key() == name) {
                turns.remove(at);
                self.delete_turn(key, name);
            }
        });
    }

    fn delete_turn(&self, key: &ChatKey, name: &str) {
        let file = self.dir(key).join(TURNS_DIR);
        let file = file.join(format!("{name}{TURN_SUFFIX}"));
        match fs::remove_file(file) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                eprintln!(
                    "ruvi-harnessd: a turn of chat `{}` is not deleted: {err}",
                    key.id()
                );
            }
            _ => {}
        }
    }
}

pub(super) fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = private_options();
    let mut file = options.create(true).write(true).truncate(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// The turns in `dir`, the oldest first. One that can't be read must not
/// hide the others.
fn read_turns(dir: &Path) -> Vec<Arc<KeptTurn>> {
    let mut files = names(dir).unwrap_or_default();
    files.sort();
    let read = |file: String| {
        let key = file.strip_suffix(TURN_SUFFIX)?.to_owned();
        let bytes = fs::read(dir.join(&file)).ok()?;
        let turn = KeptTurn::read(key, &bytes);
        let told = |err: &_| eprintln!("ruvi-harnessd: kept turn `{file}`: {err}");
        turn.inspect_err(told).ok().map(Arc::new)
    };
    files.into_iter().filter_map(read).collect()
}
