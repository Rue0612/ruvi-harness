//! One project's memory: note files and the event log, kept in step
//! (`docs/memory-design.md` §3).
//!
//! The log orders and the files hold the text. A note's event is written
//! first and its file second, and a purge writes its tombstone first and
//! deletes second, so a crash at any point leaves nothing that counts by
//! mistake: opening again finishes a purge, and reports the rest.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::memory::anchor::{Anchor, SHA256_ALGO, tagged_sha256};
use crate::memory::events::{
    Event, EventKind, EventLog, EventLogError, Evidence, PurgeReason, WriterLock, replay,
};
use crate::memory::format::{FormatError, ensure_format};
use crate::memory::history::History;
use crate::memory::note::{
    NOTES_DIR, NoteError, NoteFrontmatter, purge_note, read_note, validate_note, write_note,
};
use crate::memory::provenance::{NoteStatus, Provenance};

/// First letter of a note's id; the rest is the `seq` that created it.
const NOTE_ID_PREFIX: char = 'n';

/// Failure opening or changing the memory.
#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    /// The directory is of another version, or its version can't be read.
    #[error(transparent)]
    Format(#[from] FormatError),
    /// The event log.
    #[error(transparent)]
    Log(#[from] EventLogError),
    /// A note file.
    #[error(transparent)]
    Note(#[from] NoteError),
    /// No such note.
    #[error("no note `{0}`")]
    Unknown(String),
    /// The observation a note names is not in the log.
    #[error("no observation {0}")]
    UnknownEvidence(u64),
}

/// What a new note says. Its id and its order come from the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewNote {
    /// The fact in one line.
    pub title: String,
    /// The fact.
    pub body: String,
    /// The task it was found in.
    pub task: Option<String>,
    /// Who wrote it, as the daemon saw it. Never from a request.
    pub provenance: Provenance,
    /// The code it is about.
    pub anchors: Vec<Anchor>,
    /// The observation it is about.
    pub evidence: Option<Evidence>,
}

/// How a command ended. Hashes only ([`command_key`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    /// The command.
    pub key: String,
    /// Whether it passed.
    pub pass: bool,
    /// The files it ran on.
    pub tree: String,
    /// The tests that failed, when they are known and few.
    pub failed: Vec<String>,
}

/// A note and what the log says of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredNote {
    /// What never changes.
    pub frontmatter: NoteFrontmatter,
    /// The fact.
    pub body: String,
    /// Unix milliseconds when it was written.
    pub created_at_ms: u64,
    /// The observation it is about.
    pub evidence: Option<Evidence>,
    /// Promoted, confirmed or quarantined.
    pub status: NoteStatus,
}

/// Something in the directory that does not fit the log. It is left out of
/// the memory and never guessed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A file that no event created.
    NotInLog(PathBuf),
    /// The log has the note, but its file is gone, damaged or another's.
    BadFile {
        /// The note.
        note_id: String,
        /// Why it can't be used.
        why: String,
    },
}

/// The open memory of one project. Only one can be open at a time.
#[derive(Debug)]
pub struct Memory {
    dir: PathBuf,
    log: EventLog,
    notes: BTreeMap<String, StoredNote>,
    observations: BTreeSet<u64>,
    quarantined: BTreeSet<String>,
    pub(super) history: History,
    problems: Vec<Problem>,
}

/// What the log alone says.
#[derive(Default)]
struct Replayed {
    created: BTreeMap<String, Created>,
    purged: BTreeSet<String>,
    observations: BTreeSet<u64>,
    quarantined: BTreeSet<String>,
    history: History,
}

struct Created {
    seq: u64,
    at_ms: u64,
    evidence: Option<Evidence>,
    promoted: bool,
    confirmed: bool,
}

impl Replayed {
    fn of(events: Vec<Event>) -> Self {
        let mut out = Self::default();
        for event in events {
            out.add(event);
        }
        out
    }

    fn add(&mut self, event: Event) {
        self.history.active(event.at_ms);
        match event.kind {
            EventKind::NoteCreated { note_id, evidence } => {
                let created = Created {
                    seq: event.seq,
                    at_ms: event.at_ms,
                    evidence,
                    promoted: false,
                    confirmed: false,
                };
                self.created.insert(note_id, created);
            }
            EventKind::Promoted { note_id } => {
                if let Some(note) = self.created.get_mut(&note_id) {
                    note.promoted = true;
                }
            }
            EventKind::Confirmed { note_id } => {
                if let Some(note) = self.created.get_mut(&note_id) {
                    note.confirmed = true;
                }
            }
            EventKind::Quarantined { agent_session } => {
                self.quarantined.insert(agent_session);
            }
            EventKind::Tombstone { target_seq, .. } => {
                let id = note_id(target_seq);
                self.created.remove(&id);
                self.purged.insert(id);
            }
            EventKind::Observation {
                key, pass, failed, ..
            } => {
                self.history.ran(&key, pass, &failed);
                self.observations.insert(event.seq);
            }
            // Whether a note is valid is asked of each tree, and its strength
            // is computed from these when it is ranked (§5).
            EventKind::Served { note_id, .. } => self.history.read(&note_id, event.at_ms),
            EventKind::Invalidated { .. } => {}
        }
    }
}

/// The key of a command's observations: a hash of its `args`, so the log
/// never holds what was typed.
#[must_use]
pub fn command_key(args: &[String]) -> String {
    let mut hasher = Sha256::new();
    for arg in args {
        hasher.update(arg.as_bytes());
        // Never part of an argument, so no two lists hash the same.
        hasher.update(b"\0");
    }
    tagged_sha256(SHA256_ALGO, &hasher.finalize())
        .as_str()
        .to_owned()
}

fn note_id(seq: u64) -> String {
    format!("{NOTE_ID_PREFIX}{seq}")
}

impl Memory {
    /// Opens the memory in `dir`, creating it if needed, and finishes any
    /// purge that a crash cut short.
    ///
    /// # Errors
    /// Another writer has it, it is of a newer version, or it is damaged.
    pub fn open(dir: &Path) -> Result<Self, MemoryError> {
        let lock = WriterLock::take(dir)?;
        ensure_format(dir)?;
        let log = EventLog::open_locked(dir, lock)?;
        let replayed = Replayed::of(replay(dir)?);
        let mut memory = Self {
            dir: dir.to_path_buf(),
            log,
            notes: BTreeMap::new(),
            observations: replayed.observations,
            quarantined: replayed.quarantined,
            history: replayed.history,
            problems: Vec::new(),
        };
        memory.sweep_files(&replayed.created, &replayed.purged)?;
        for (id, created) in replayed.created {
            memory.load(id, &created);
        }
        Ok(memory)
    }

    /// Deletes files of purged notes, and reports those of no note.
    fn sweep_files(
        &mut self,
        created: &BTreeMap<String, Created>,
        purged: &BTreeSet<String>,
    ) -> Result<(), MemoryError> {
        let entries = match fs::read_dir(self.dir.join(NOTES_DIR)) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(NoteError::Io(err).into()),
        };
        for entry in entries {
            let path = entry.map_err(NoteError::Io)?.path();
            let id = path.file_stem().and_then(|stem| stem.to_str());
            match id {
                Some(id) if purged.contains(id) => fs::remove_file(&path).map_err(NoteError::Io)?,
                Some(id) if created.contains_key(id) => {}
                _ => self.problems.push(Problem::NotInLog(path)),
            }
        }
        self.problems.sort_by_key(|problem| match problem {
            Problem::NotInLog(path) => path.clone(),
            Problem::BadFile { note_id, .. } => PathBuf::from(note_id),
        });
        Ok(())
    }

    fn load(&mut self, id: String, created: &Created) {
        let read = read_note(&self.dir, &id).and_then(|(frontmatter, body)| {
            validate_note(&frontmatter, &body)?;
            Ok((frontmatter, body))
        });
        let why = match read {
            Ok((frontmatter, _))
                if frontmatter.id != id || frontmatter.created_seq != created.seq =>
            {
                "it says it is another note".to_owned()
            }
            Ok((frontmatter, body)) => {
                let status = NoteStatus {
                    promoted: created.promoted,
                    user_confirmed: created.confirmed,
                    quarantined: self.is_quarantined(&frontmatter.provenance),
                };
                let note = StoredNote {
                    frontmatter,
                    body,
                    created_at_ms: created.at_ms,
                    evidence: created.evidence,
                    status,
                };
                self.notes.insert(id, note);
                return;
            }
            Err(err) => err.to_string(),
        };
        self.problems.push(Problem::BadFile { note_id: id, why });
    }

    fn is_quarantined(&self, provenance: &Provenance) -> bool {
        matches!(provenance, Provenance::Agent { session_id, .. }
            if self.quarantined.contains(session_id))
    }

    /// Every note, by id. Which of them an agent may see is decided by
    /// [`crate::memory::provenance::may_serve`] and by their anchors.
    pub fn notes(&self) -> impl Iterator<Item = &StoredNote> {
        self.notes.values()
    }

    /// One note.
    #[must_use]
    pub fn note(&self, id: &str) -> Option<&StoredNote> {
        self.notes.get(id)
    }

    /// What did not fit the log when the memory was opened.
    #[must_use]
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// Records how a command ended on a tree, and returns its `seq`, for a
    /// note's evidence. Ask [`Self::surprise_of_failure`] before.
    ///
    /// # Errors
    /// The log can't be written.
    pub fn observe(&mut self, at_ms: u64, seen: Observed) -> Result<u64, MemoryError> {
        let Observed {
            key,
            pass,
            tree,
            failed,
        } = seen;
        self.history.ran(&key, pass, &failed);
        let kind = EventKind::Observation {
            key,
            pass,
            tree,
            failed,
        };
        let seq = self.log.append(at_ms, kind)?;
        self.history.active(at_ms);
        self.observations.insert(seq);
        Ok(seq)
    }

    /// Writes a note and returns its id. The caller has already refused a
    /// text with a secret (§4).
    ///
    /// # Errors
    /// The note breaks a limit, names an observation that isn't there, or
    /// can't be written.
    pub fn add(&mut self, at_ms: u64, new: NewNote) -> Result<String, MemoryError> {
        if let Some(Evidence { seq, .. }) = new.evidence
            && !self.observations.contains(&seq)
        {
            return Err(MemoryError::UnknownEvidence(seq));
        }
        let seq = self.log.next_seq();
        let id = note_id(seq);
        let frontmatter = NoteFrontmatter {
            id: id.clone(),
            created_seq: seq,
            title: new.title,
            task: new.task,
            provenance: new.provenance,
            anchors: new.anchors,
        };
        validate_note(&frontmatter, &new.body)?;
        self.log.append(
            at_ms,
            EventKind::NoteCreated {
                note_id: id.clone(),
                evidence: new.evidence,
            },
        )?;
        write_note(&self.dir, &frontmatter, &new.body)?;
        let status = NoteStatus {
            quarantined: self.is_quarantined(&frontmatter.provenance),
            ..NoteStatus::default()
        };
        let note = StoredNote {
            frontmatter,
            body: new.body,
            created_at_ms: at_ms,
            evidence: new.evidence,
            status,
        };
        self.notes.insert(id.clone(), note);
        Ok(id)
    }

    /// Records the user's yes to a note.
    ///
    /// # Errors
    /// No such note, or the log can't be written.
    pub fn confirm(&mut self, at_ms: u64, id: &str) -> Result<(), MemoryError> {
        self.mark(at_ms, id, |note_id| EventKind::Confirmed { note_id })?
            .user_confirmed = true;
        Ok(())
    }

    /// Records that a note passed promotion. The caller has checked
    /// [`crate::memory::provenance::may_promote`].
    ///
    /// # Errors
    /// No such note, or the log can't be written.
    pub fn promote(&mut self, at_ms: u64, id: &str) -> Result<(), MemoryError> {
        self.mark(at_ms, id, |note_id| EventKind::Promoted { note_id })?
            .promoted = true;
        Ok(())
    }

    pub(super) fn mark(
        &mut self,
        at_ms: u64,
        id: &str,
        event: impl FnOnce(String) -> EventKind,
    ) -> Result<&mut NoteStatus, MemoryError> {
        let note = self
            .notes
            .get_mut(id)
            .ok_or_else(|| MemoryError::Unknown(id.to_owned()))?;
        self.log.append(at_ms, event(id.to_owned()))?;
        Ok(&mut note.status)
    }

    /// Stops serving every note of an agent's session, those it writes later
    /// included.
    ///
    /// # Errors
    /// The log can't be written. The notes are quarantined here even so.
    pub fn quarantine(&mut self, at_ms: u64, session_id: &str) -> Result<(), MemoryError> {
        self.quarantined.insert(session_id.to_owned());
        for note in self.notes.values_mut() {
            if matches!(&note.frontmatter.provenance, Provenance::Agent { session_id: own, .. }
                if own == session_id)
            {
                note.status.quarantined = true;
            }
        }
        let agent_session = session_id.to_owned();
        self.log
            .append(at_ms, EventKind::Quarantined { agent_session })?;
        Ok(())
    }

    /// Deletes a note for good. The log keeps the reason and a hash.
    ///
    /// # Errors
    /// No such note, the log can't be written, or the file can't be deleted.
    /// The file is deleted even when the log fails.
    pub fn purge(&mut self, at_ms: u64, id: &str, reason: PurgeReason) -> Result<(), MemoryError> {
        let note = self
            .notes
            .remove(id)
            .ok_or_else(|| MemoryError::Unknown(id.to_owned()))?;
        let hash = tagged_sha256(SHA256_ALGO, &Sha256::digest(note.body.as_bytes()));
        let logged = self.log.append(
            at_ms,
            EventKind::Tombstone {
                target_seq: note.frontmatter.created_seq,
                reason,
                content_hash: hash.as_str().to_owned(),
            },
        );
        purge_note(&self.dir, id)?;
        logged?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
