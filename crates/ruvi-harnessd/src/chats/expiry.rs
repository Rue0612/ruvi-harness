//! Each message of the project's chat expires alone (decision `0110`): that
//! chat goes on for years, so its last use says nothing about its old
//! messages.

use super::messages::Block;
use super::{ChatError, ChatKey, Chats, DAY, lock, names};
use crate::project_chat::PROJECT_CHAT;

impl Chats {
    /// The chat of every project that has one on disk.
    pub(crate) fn project_chats(&self) -> Vec<ChatKey> {
        let key = |project| ChatKey {
            project,
            id: PROJECT_CHAT.to_owned(),
        };
        let projects = names(&self.root).unwrap_or_default().into_iter();
        let there = projects.map(key).filter(|key| self.dir(key).is_dir());
        there.collect()
    }

    /// Every message of the chat, oldest first.
    ///
    /// # Errors
    /// When there is no chat, or it can't be read.
    pub(crate) fn all_blocks(&self, key: &ChatKey) -> Result<Vec<Block>, ChatError> {
        let (mut blocks, mut from) = (Vec::new(), Some(0));
        while let Some(start) = from {
            let page = self.read(key, start)?;
            blocks.extend(page.blocks);
            from = page.next;
        }
        Ok(blocks)
    }

    /// Deletes the messages of the chat that came more than `days` before
    /// `now`.
    ///
    /// # Errors
    /// When the chat can't be read or written.
    pub(crate) fn forget_old(&self, key: &ChatKey, days: u32, now: u64) -> Result<(), ChatError> {
        let is_kept = |block: &Block| is_kept(block, days, now);
        if self.all_blocks(key)?.iter().all(is_kept) {
            return Ok(());
        }
        let chat_lock = self.chat_lock(key);
        let _files = lock(&chat_lock);
        self.compact_locked(key, is_kept)
    }
}

/// Whether `block` came within `days` before `now`. One without a time is
/// kept: it can only be of another chat.
pub(crate) fn is_kept(block: &Block, days: u32, now: u64) -> bool {
    let age = |at: u64| now.saturating_sub(at);
    block
        .at
        .is_none_or(|at| age(at) < DAY.saturating_mul(days).as_secs())
}

#[cfg(test)]
#[path = "expiry_tests.rs"]
mod tests;
