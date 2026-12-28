//! The code of a chat that the user accepted and that went to a pull request
//! instead of their files (decision 0095).
//!
//! It is a file in the chat's directory, with the same rights and gone with
//! the chat.

use std::fs;
use std::io;

use serde::{Deserialize, Serialize};

use super::turns::write_whole;
use super::{ChatError, ChatKey, Chats, lock};
use crate::agent_accepted::AcceptedFile;

/// The file, inside the chat's directory.
const SENT_FILE: &str = "pull_request.json";
/// A new one, before it takes the place of the old one.
const NEW_SENT_FILE: &str = "pull_request.json.new";

/// Accepted code that is in a pull request and not in the user's files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentCode {
    /// Its branch, on the project's remote.
    pub branch: String,
    /// The last commit that was sent.
    pub commit: String,
    /// Ruvi's proof that it made the branch for this harness.
    pub ticket: String,
    /// Each file as the user has it, and as they accepted it.
    pub files: Vec<AcceptedFile>,
}

impl SentCode {
    /// The file at `path`, when the pull request changed it.
    #[must_use]
    pub fn file(&self, path: &str) -> Option<&AcceptedFile> {
        self.files.iter().find(|file| file.path == path)
    }
}

impl Chats {
    /// The code of the chat that its pull request has, if any.
    pub fn sent(&self, key: &ChatKey) -> Result<Option<SentCode>, ChatError> {
        match fs::read(self.dir(key).join(SENT_FILE)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Keeps `sent` in the place of what was there. One without files is
    /// nothing to keep.
    pub fn keep_sent(&self, key: &ChatKey, sent: &SentCode) -> Result<(), ChatError> {
        let chat_lock = self.chat_lock(key);
        let _files = lock(&chat_lock);
        // A chat that is gone must not come back.
        self.load(key)?;
        let dir = self.dir(key);
        if sent.files.is_empty() {
            return match fs::remove_file(dir.join(SENT_FILE)) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err.into()),
                _ => Ok(()),
            };
        }
        let new = dir.join(NEW_SENT_FILE);
        write_whole(&new, &serde_json::to_vec(sent)?)?;
        fs::rename(new, dir.join(SENT_FILE))?;
        Ok(())
    }
}
