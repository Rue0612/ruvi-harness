//! The messages of a chat that never go to the disk, for
//! `saved_chats_days = 0`. They end with the daemon.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::lock;
use crate::chats::messages::{Block, Page};
use crate::chats::{ChatKey, is_kept};

/// Most messages kept of one chat, the newest.
const MOST: usize = 500;
/// Most messages in one page.
const PAGE: usize = 50;
/// How long one is kept, in days.
const DAYS: u32 = 1;

/// The messages by chat, oldest first.
#[derive(Clone, Default)]
pub(crate) struct Unsaved(Arc<Mutex<HashMap<ChatKey, Vec<Block>>>>);

impl std::fmt::Debug for Unsaved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unsaved")
    }
}

impl Unsaved {
    /// Adds `new` to the chat, or changes what is there.
    pub(crate) fn save(&self, key: &ChatKey, new: Vec<Block>) {
        let mut chats = lock(&self.0);
        let blocks = chats.entry(key.clone()).or_default();
        for block in new {
            let is_it = |old: &&mut Block| (&old.writer, old.block) == (&block.writer, block.block);
            match blocks.iter_mut().find(is_it) {
                Some(old) => {
                    let at = old.at.or(block.at);
                    *old = Block { at, ..block };
                }
                None => blocks.push(block),
            }
        }
        let extra = blocks.len().saturating_sub(MOST);
        blocks.drain(..extra);
    }

    /// Every message of the chat.
    pub(crate) fn all(&self, key: &ChatKey) -> Vec<Block> {
        lock(&self.0).get(key).cloned().unwrap_or_default()
    }

    /// The messages from number `from` on, as many as fit in a page.
    pub(crate) fn read(&self, key: &ChatKey, from: usize) -> Page {
        let blocks = self.all(key);
        let end = from.saturating_add(PAGE).min(blocks.len());
        Page {
            next: (end < blocks.len()).then_some(end),
            blocks: blocks.get(from..end).unwrap_or_default().to_vec(),
        }
    }

    /// Forgets the chat.
    pub(crate) fn forget(&self, key: &ChatKey) {
        lock(&self.0).remove(key);
    }

    /// Forgets the messages that are old `now`.
    pub(crate) fn forget_old(&self, now: u64) {
        let mut chats = lock(&self.0);
        for blocks in chats.values_mut() {
            blocks.retain(|block| is_kept(block, DAYS, now));
        }
        chats.retain(|_, blocks| !blocks.is_empty());
    }
}

#[cfg(test)]
#[path = "unsaved_tests.rs"]
mod tests;
