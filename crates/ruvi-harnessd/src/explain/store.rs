//! The explanation cache on disk (`docs/walkthrough-design.md` §6):
//! `<data-dir>/repos/<repo_id>/explanations/<key>.toml`, one immutable file
//! per answer, the least recently used removed past
//! [`MAX_CACHED_EXPLANATIONS`].

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use collective::private_fs::process_tag;
use serde::{Deserialize, Serialize};

use crate::worktrees::closed::delete;

/// Answers kept per repository; the least recently used go first.
pub const MAX_CACHED_EXPLANATIONS: usize = 2048;
/// Directory of per-repository data under the daemon's data dir.
pub(crate) const REPOS_DIR: &str = "repos";
/// Directory of the answers inside a repository's data.
const EXPLANATIONS_DIR: &str = "explanations";
/// Extension of an answer file.
const ENTRY_EXTENSION: &str = "toml";
/// Length of a key: hex SHA-256.
const KEY_HEX_LEN: usize = 64;

/// Distinguishes the temporary files of concurrent writes.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// One cached answer and where it came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredExplanation {
    /// The checked answer.
    pub text: String,
    /// Provenance: the agent that answered.
    pub agent_id: String,
    /// Provenance: its session.
    pub session_id: String,
}

/// The answers of one repository.
#[derive(Clone, Debug)]
pub struct ExplanationStore {
    dir: PathBuf,
}

/// Removes the answers of every repository under `data_dir` that nobody used
/// for `unused`. What can't be read or removed waits for the next time.
pub fn forget_unused(data_dir: &Path, unused: Duration) {
    let Some(oldest) = SystemTime::now().checked_sub(unused) else {
        return;
    };
    let repos = fs::read_dir(data_dir.join(REPOS_DIR)).into_iter().flatten();
    let answers = repos
        .filter_map(Result::ok)
        .filter_map(|repo| fs::read_dir(repo.path().join(EXPLANATIONS_DIR)).ok())
        .flatten()
        .filter_map(Result::ok);
    for answer in answers {
        let used = answer.metadata().and_then(|meta| meta.modified());
        if used.is_ok_and(|used| used < oldest) {
            let _ = fs::remove_file(answer.path());
        }
    }
}

impl ExplanationStore {
    /// The store of repository `repo_id` under `data_dir`; nothing is created
    /// until the first answer.
    #[must_use]
    pub fn new(data_dir: &Path, repo_id: &str) -> Self {
        Self {
            dir: data_dir
                .join(REPOS_DIR)
                .join(repo_id)
                .join(EXPLANATIONS_DIR),
        }
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        let valid = key.len() == KEY_HEX_LEN
            && key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        valid.then(|| self.dir.join(format!("{key}.{ENTRY_EXTENSION}")))
    }

    /// The answer stored under `key`, marked as just used.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<StoredExplanation> {
        let path = self.path(key)?;
        let entry = toml::from_str(&fs::read_to_string(&path).ok()?).ok()?;
        // Recency is the file time; a failure only makes eviction less exact.
        if let Ok(file) = fs::File::options().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(entry)
    }

    /// Stores `entry` under `key`, then removes the least recently used
    /// answers past [`MAX_CACHED_EXPLANATIONS`].
    ///
    /// # Errors
    /// When `key` is not a cache key, or the file cannot be written.
    pub fn put(&self, key: &str, entry: &StoredExplanation) -> io::Result<()> {
        let path = self
            .path(key)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a cache key"))?;
        fs::create_dir_all(&self.dir)?;
        let text = toml::to_string(entry).map_err(io::Error::other)?;
        let temp = self.dir.join(format!(
            ".{key}.{}.{}",
            process_tag(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &path)?;
        self.evict(MAX_CACHED_EXPLANATIONS)
    }

    /// Removes the least recently used answers until at most `keep` remain.
    pub(crate) fn evict(&self, keep: usize) -> io::Result<()> {
        let mut entries: Vec<(SystemTime, PathBuf)> = fs::read_dir(&self.dir)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == ENTRY_EXTENSION))
            .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
            .collect();
        if entries.len() <= keep {
            return Ok(());
        }
        entries.sort();
        let excess = entries.len() - keep;
        for (_, path) in entries.into_iter().take(excess) {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Removes every answer, as when the repository's memory is purged.
    ///
    /// # Errors
    /// When the directory exists but cannot be removed.
    pub fn purge(&self) -> io::Result<()> {
        match delete(&self.dir) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}
