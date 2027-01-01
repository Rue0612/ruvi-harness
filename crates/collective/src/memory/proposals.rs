//! The notes that an agent proposes, from the moment they wait to your yes or
//! no, and what is no note because the code map tells it already
//! (`docs/memory-design.md` §5).

use sha2::{Digest, Sha256};

use crate::cartography::symbol::FileSymbols;
use crate::memory::anchor::{Anchor, SHA256_ALGO, TaggedHash, tagged_sha256};
use crate::memory::events::PurgeReason;
use crate::memory::provenance::Provenance;
use crate::memory::search::words;
use crate::memory::store::{Memory, MemoryError, NewNote, StoredNote};

/// An agent that searches the map reads about this many answers.
const FIRST_RESULTS: usize = 5;

impl Memory {
    /// The notes of agents of `task` that wait for the user, oldest first.
    #[must_use]
    pub fn waiting(&self, task: &str) -> Vec<&StoredNote> {
        let mut waiting: Vec<&StoredNote> = self
            .notes()
            .filter(|note| {
                let front = &note.frontmatter;
                matches!(front.provenance, Provenance::Agent { .. })
                    && front.task.as_deref() == Some(task)
                    && !note.status.user_confirmed
                    && !note.status.quarantined
            })
            .collect();
        waiting.sort_by_key(|note| note.frontmatter.created_seq);
        waiting
    }

    /// The ids of every note of agents of `task`, oldest first.
    #[must_use]
    pub fn written_in(&self, task: &str) -> Vec<String> {
        let its = self.notes().map(|note| &note.frontmatter).filter(|front| {
            matches!(front.provenance, Provenance::Agent { .. })
                && front.task.as_deref() == Some(task)
        });
        let mut its: Vec<_> = its.map(|front| (front.created_seq, &front.id)).collect();
        its.sort_unstable();
        its.into_iter().map(|(_, id)| id.clone()).collect()
    }

    /// The user's yes to note `id` of `task`, which waits: it reaches every
    /// task from now on. With `edited`, what the user made of it takes its
    /// place. It stays the agent's note: the user read it, and that is all
    /// the yes says.
    ///
    /// # Errors
    /// No such note waits, `edited` breaks a limit, or the memory can't be
    /// written. What was done before stays done.
    pub fn keep(
        &mut self,
        at_ms: u64,
        task: &str,
        id: &str,
        edited: Option<EditedNote>,
    ) -> Result<(), MemoryError> {
        self.waits(task, id)?;
        if let Some(edited) = edited {
            return self.replace(at_ms, id, edited).map(|_| ());
        }
        self.confirm(at_ms, id)?;
        self.promote(at_ms, id)
    }

    /// Puts what the user made of note `id`, one of [`Self::kept`], in its
    /// place, and returns the new id. Only a note of an agent that isn't
    /// quarantined changes: the harness's own says what a test run showed.
    ///
    /// # Errors
    /// No such note is kept, `edited` breaks a limit, or the memory can't be
    /// written. What was done before stays done.
    pub fn change(
        &mut self,
        at_ms: u64,
        id: &str,
        edited: EditedNote,
    ) -> Result<String, MemoryError> {
        let changes = |note: &StoredNote| {
            let of_agent = matches!(note.frontmatter.provenance, Provenance::Agent { .. });
            note.status.promoted && !note.status.quarantined && of_agent
        };
        if !self.note(id).is_some_and(changes) {
            return Err(MemoryError::Unknown(id.to_owned()));
        }
        self.replace(at_ms, id, edited)
    }

    /// Note `id` as the user left it, with their yes, under a new id.
    fn replace(&mut self, at_ms: u64, id: &str, edited: EditedNote) -> Result<String, MemoryError> {
        let old = self
            .note(id)
            .ok_or_else(|| MemoryError::Unknown(id.to_owned()))?;
        let new = NewNote {
            title: edited.title,
            body: edited.body,
            task: old.frontmatter.task.clone(),
            provenance: old.frontmatter.provenance.clone(),
            anchors: edited.anchors,
            evidence: old.evidence,
        };
        let new = self.add(at_ms, new)?;
        // The old one goes last, so a failure never leaves neither.
        self.confirm(at_ms, &new)?;
        self.promote(at_ms, &new)?;
        self.purge(at_ms, id, PurgeReason::Forgotten)?;
        Ok(new)
    }

    /// The user's no to note `id` of `task`, which waits: it is deleted.
    ///
    /// # Errors
    /// No such note waits, or the memory can't be written.
    pub fn leave_out(&mut self, at_ms: u64, task: &str, id: &str) -> Result<(), MemoryError> {
        self.waits(task, id)?;
        self.purge(at_ms, id, PurgeReason::Forgotten)
    }

    /// The notes that other tasks may get, and the quarantined ones, newest
    /// first. The rest still wait for an answer in their own task.
    #[must_use]
    pub fn kept(&self) -> Vec<&StoredNote> {
        let of_all = |note: &&StoredNote| note.status.promoted || note.status.quarantined;
        let mut kept: Vec<&StoredNote> = self.notes().filter(of_all).collect();
        kept.sort_by_key(|note| std::cmp::Reverse(note.frontmatter.created_seq));
        kept
    }

    /// Deletes note `id`, one of [`Self::kept`], because the user says so.
    ///
    /// # Errors
    /// No such note is kept, or the memory can't be written.
    pub fn forget(&mut self, at_ms: u64, id: &str) -> Result<(), MemoryError> {
        let kept = self.kept();
        let note = kept.iter().find(|note| note.frontmatter.id == id);
        let reason = match note {
            Some(note) if note.status.quarantined => PurgeReason::Canary,
            Some(_) => PurgeReason::Forgotten,
            None => return Err(MemoryError::Unknown(id.to_owned())),
        };
        self.purge(at_ms, id, reason)
    }

    fn waits(&self, task: &str, id: &str) -> Result<&StoredNote, MemoryError> {
        let mut waiting = self.waiting(task).into_iter();
        waiting
            .find(|note| note.frontmatter.id == id)
            .ok_or_else(|| MemoryError::Unknown(id.to_owned()))
    }
}

/// What the user made of a note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditedNote {
    /// The title.
    pub title: String,
    /// The text.
    pub body: String,
    /// The places it is about.
    pub anchors: Vec<Anchor>,
}

/// The anchor of the file at `path` with this `text`. Its hash is the one Git
/// gives a file in a SHA-256 repository.
#[must_use]
pub fn file_anchor(path: &str, text: &str) -> Anchor {
    Anchor::File {
        path: path.to_owned(),
        blob: file_hash(text),
    }
}

/// The hash that [`file_anchor`] keeps.
#[must_use]
pub fn file_hash(text: &str) -> TaggedHash {
    let mut hasher = Sha256::new();
    hasher.update(format!("blob {}\0", text.len()).as_bytes());
    hasher.update(text.as_bytes());
    tagged_sha256(SHA256_ALGO, &hasher.finalize())
}

/// Whether a search of the names in `files` for the words of `title` leads to
/// `place`, so a note about it tells nothing new. The place's own name in the
/// title doesn't count: who searches doesn't know it yet.
#[must_use]
pub fn map_finds(files: &[FileSymbols], title: &str, place: &Anchor) -> bool {
    let (path, own) = match place {
        Anchor::File { path, .. } => (path, stem(path)),
        Anchor::Symbol { path, qualname, .. } => (path, qualname.as_str()),
        Anchor::Repo {} => return false,
    };
    let mut asked = words(title);
    let told = words(own).into_iter().chain(words(stem(path)));
    for word in told {
        asked.remove(&word);
    }
    if asked.is_empty() {
        // The title says no more than the name.
        return true;
    }
    let points = |file: &FileSymbols| {
        let mut has = words(file.path());
        for symbol in file.symbols() {
            has.extend(words(&symbol.qualname));
        }
        asked.intersection(&has).count()
    };
    // The map holds Rust only: another file is found by its path alone.
    let place = files
        .iter()
        .find(|file| file.path() == path)
        .map_or_else(|| asked.intersection(&words(path)).count(), points);
    if place == 0 {
        return false;
    }
    let before = files
        .iter()
        .filter(|file| file.path() != path)
        .filter(|file| points(file) >= place)
        .count();
    before < FIRST_RESULTS
}

/// The name of the file at `path`, without its folders and its ending.
fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

#[cfg(test)]
#[path = "proposals_tests.rs"]
mod tests;
