//! Append-only memory event log (`docs/memory-design.md` §3).
//!
//! State is derived by replaying events. Events carry ids and hashes, never
//! note text or command output, so purging a note never rewrites the log.
//! Only its size does, which drops old results of commands (decision `0142`).
//! Exactly one writer holds `writer.lock`; readers need no lock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::memory::trim;
use crate::private_fs::{create_private_dir, private_options};

/// Version written to, and the newest accepted from, every event line.
pub const EVENT_FORMAT_VERSION: u32 = 1;
/// Directory (inside the memory dir) holding the segment files.
pub const EVENTS_DIR: &str = "events";
/// Writer lock file name (inside the memory dir).
pub const LOCK_FILE: &str = "writer.lock";
/// A segment that reached this many bytes is closed before the next append.
pub const SEGMENT_SIZE_CAP_BYTES: u64 = 8 * 1024 * 1024;
/// A log that reached this many bytes loses old results before it goes on.
const LOG_SIZE_CAP_BYTES: u64 = 32 * 1024 * 1024;
/// How many bytes of results stay then. Less than the cap, so it does not
/// happen again at every segment.
const KEPT_RESULTS_BYTES: u64 = 16 * 1024 * 1024;
/// Segment file extension.
pub(super) const SEGMENT_EXT: &str = "jsonl";
/// Width of the zero-padded first sequence number in a segment file name.
const SEQ_NAME_WIDTH: usize = 20;

/// What happened. Ids and hashes only, never note text or command output.
///
/// `Tombstone` names its target as `target_seq` because the flattened
/// envelope already owns the `seq` key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    /// A note's file is about to be written. The surprise of its `evidence`
    /// decides promotion and first strength (§5).
    NoteCreated {
        note_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        evidence: Option<Evidence>,
    },
    /// A command was observed passing or failing on a tree. `failed` has the
    /// hashes of the tests that failed, when they are known and few.
    Observation {
        key: String,
        pass: bool,
        tree: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<String>,
    },
    /// A note was served to a task.
    Served { note_id: String, task_id: String },
    /// A note's anchors no longer match the tree.
    Invalidated { note_id: String, tree: String },
    /// A note moved from L1 to L2.
    Promoted { note_id: String },
    /// The user said yes to a note, for other tasks too.
    Confirmed { note_id: String },
    /// Every note of an agent session is quarantined.
    Quarantined { agent_session: String },
    /// The note that event `target_seq` created was purged.
    Tombstone {
        target_seq: u64,
        reason: PurgeReason,
        content_hash: String,
    },
}

/// The observation a note is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// Its `seq`.
    pub seq: u64,
    /// How surprising it was when it happened, in thousandths of a bit.
    pub millibits: u32,
}

/// Why a note was purged (§4 and §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PurgeReason {
    /// The user asked to forget it.
    Forgotten,
    /// The secret check stopped the agent that wrote it.
    Canary,
    /// Its repository was detached or is no longer trusted.
    Detached,
    /// It decayed, or went unused for too long.
    Decayed,
}

/// One log line. Not `deny_unknown_fields`: serde cannot combine it with
/// `flatten`; the tagged [`EventKind`] still rejects unknown kinds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// Format version, at most [`EVENT_FORMAT_VERSION`].
    pub v: u32,
    /// Strictly increasing sequence number, starting at 1.
    pub seq: u64,
    /// Unix time in milliseconds.
    pub at_ms: u64,
    /// The payload.
    #[serde(flatten)]
    pub kind: EventKind,
}

/// Failure reading or writing the event log.
#[derive(Debug, thiserror::Error)]
pub enum EventLogError {
    /// Filesystem failure.
    #[error("event log I/O error: {0}")]
    Io(#[from] io::Error),
    /// Another writer holds the lock.
    #[error("event log is locked by another writer")]
    Locked,
    /// A line that is not a torn tail failed validation.
    #[error("corrupt event log {file}:{line}: {reason}")]
    Corrupt {
        file: PathBuf,
        line: usize,
        reason: String,
    },
}

/// How large the log gets.
#[derive(Clone, Copy, Debug)]
struct Sizes {
    segment: u64,
    log: u64,
    results: u64,
}

const SIZES: Sizes = Sizes {
    segment: SEGMENT_SIZE_CAP_BYTES,
    log: LOG_SIZE_CAP_BYTES,
    results: KEPT_RESULTS_BYTES,
};

/// Exclusive writer handle on the event log.
#[derive(Debug)]
pub struct EventLog {
    dir: PathBuf,
    sizes: Sizes,
    next_seq: u64,
    active: Option<(File, u64)>,
    _lock: WriterLock,
}

/// The right to write in one memory directory, held until it is dropped.
#[derive(Debug)]
pub(crate) struct WriterLock(#[expect(dead_code, reason = "held for its lock")] File);

impl WriterLock {
    /// Takes the lock without waiting, creating the directory if needed.
    pub(crate) fn take(memory_dir: &Path) -> Result<Self, EventLogError> {
        create_private_dir(memory_dir)?;
        let lock = private_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(memory_dir.join(LOCK_FILE))?;
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => EventLogError::Locked,
            fs::TryLockError::Error(io) => EventLogError::Io(io),
        })?;
        Ok(Self(lock))
    }
}

impl EventLog {
    /// Opens the log for writing, creating `events/` and locking `writer.lock`.
    ///
    /// # Errors
    /// [`EventLogError::Locked`] if another writer exists; corruption or I/O
    /// errors from replaying existing segments.
    pub fn open(memory_dir: &Path) -> Result<Self, EventLogError> {
        Self::open_locked(memory_dir, WriterLock::take(memory_dir)?)
    }

    /// Like [`Self::open`], for a caller that already is the writer.
    pub(crate) fn open_locked(memory_dir: &Path, lock: WriterLock) -> Result<Self, EventLogError> {
        Self::open_with(memory_dir, SIZES, lock)
    }

    fn open_with(memory_dir: &Path, sizes: Sizes, lock: WriterLock) -> Result<Self, EventLogError> {
        let dir = memory_dir.join(EVENTS_DIR);
        create_private_dir(&dir)?;
        let scan = scan(&dir)?;
        let active = match scan.last_segment {
            Some((path, valid_len)) => {
                let file = OpenOptions::new().append(true).open(&path)?;
                if file.metadata()?.len() != valid_len {
                    file.set_len(valid_len)?; // drop the torn tail
                    file.sync_data()?;
                }
                Some((file, valid_len))
            }
            None => None,
        };
        Ok(Self {
            dir,
            sizes,
            next_seq: scan.last_seq + 1,
            active,
            _lock: lock,
        })
    }

    /// The sequence number the next event gets.
    #[must_use]
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Appends one event, assigning and returning its sequence number.
    ///
    /// # Errors
    /// I/O failures; the event is durable (`sync_data`) when this returns `Ok`.
    pub fn append(&mut self, at_ms: u64, kind: EventKind) -> Result<u64, EventLogError> {
        let mut seqs = self.append_batch(at_ms, [kind])?;
        Ok(seqs.remove(0))
    }

    /// Appends `kinds` at `at_ms`, assigning and returning their sequence
    /// numbers in order. Rotates segments as needed and invokes `sync_data`
    /// once per touched segment.
    ///
    /// # Errors
    /// I/O failures; every event is durable (`sync_data`) when this returns `Ok`.
    pub fn append_batch(
        &mut self,
        at_ms: u64,
        kinds: impl IntoIterator<Item = EventKind>,
    ) -> Result<Vec<u64>, EventLogError> {
        let mut seqs = Vec::new();
        let mut buf = Vec::new();
        let mut pending_count = 0u64;
        for kind in kinds {
            let seq = self.next_seq + pending_count;
            let fits_active = self
                .active
                .as_ref()
                .is_some_and(|(_, len)| *len + (buf.len() as u64) < self.sizes.segment);
            if !fits_active {
                self.flush_batch(&mut buf, &mut pending_count)?;
                self.open_segment(seq)?;
            }
            let event = Event {
                v: EVENT_FORMAT_VERSION,
                seq,
                at_ms,
                kind,
            };
            serde_json::to_writer(&mut buf, &event).map_err(io::Error::from)?;
            buf.push(b'\n');
            pending_count += 1;
            seqs.push(seq);
        }
        self.flush_batch(&mut buf, &mut pending_count)?;
        Ok(seqs)
    }

    fn flush_batch(
        &mut self,
        buf: &mut Vec<u8>,
        pending_count: &mut u64,
    ) -> Result<(), EventLogError> {
        if buf.is_empty() {
            return Ok(());
        }
        if let Some((file, len)) = self.active.as_mut() {
            file.write_all(buf)?;
            file.sync_data()?;
            *len += buf.len() as u64;
        }
        self.next_seq += *pending_count;
        buf.clear();
        *pending_count = 0;
        Ok(())
    }

    fn open_segment(&mut self, first_seq: u64) -> Result<(), EventLogError> {
        // Closed first: what follows may put another file in its place.
        self.active = None;
        if trim::size(&self.dir)? >= self.sizes.log {
            trim::trim(&self.dir, self.sizes.results)?;
        }
        let path = self
            .dir
            .join(format!("{first_seq:0SEQ_NAME_WIDTH$}.{SEGMENT_EXT}"));
        let file = private_options().append(true).create_new(true).open(path)?;
        self.active = Some((file, 0));
        Ok(())
    }
}

/// Reads every event without locking. A torn tail of the last segment is
/// dropped; any other bad line is an error naming file and line.
///
/// # Errors
/// [`EventLogError::Corrupt`] or I/O failures.
pub fn replay(memory_dir: &Path) -> Result<Vec<Event>, EventLogError> {
    Ok(scan(&memory_dir.join(EVENTS_DIR))?.events)
}

struct Scan {
    events: Vec<Event>,
    last_seq: u64,
    /// Path of the newest segment and the byte length of its valid prefix.
    last_segment: Option<(PathBuf, u64)>,
}

/// The segment files in `dir`, the oldest first.
pub(super) fn segments(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let path = entry?.path();
                if path.extension().is_some_and(|e| e == SEGMENT_EXT) {
                    paths.push(path);
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    paths.sort();
    Ok(paths)
}

fn scan(dir: &Path) -> Result<Scan, EventLogError> {
    let paths = segments(dir)?;
    let mut out = Scan {
        events: Vec::new(),
        last_seq: 0,
        last_segment: None,
    };
    let count = paths.len();
    for (i, path) in paths.into_iter().enumerate() {
        let valid_len = scan_segment(&path, i + 1 == count, &mut out)?;
        out.last_segment = Some((path, valid_len));
    }
    Ok(out)
}

/// Returns the byte length of the valid prefix of one segment.
fn scan_segment(path: &Path, is_last: bool, out: &mut Scan) -> Result<u64, EventLogError> {
    let bytes = fs::read(path)?;
    let corrupt = |line: usize, reason: String| EventLogError::Corrupt {
        file: path.to_path_buf(),
        line,
        reason,
    };
    let mut offset = 0usize;
    for (idx, raw) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        let line = idx + 1;
        let terminated = raw.ends_with(b"\n");
        let parsed = serde_json::from_slice::<Event>(raw);
        let torn = is_last && offset + raw.len() == bytes.len() && (!terminated || parsed.is_err());
        if torn {
            break;
        }
        let event = parsed.map_err(|e| corrupt(line, e.to_string()))?;
        if !terminated {
            return Err(corrupt(line, "missing trailing newline".into()));
        }
        if event.v > EVENT_FORMAT_VERSION {
            return Err(corrupt(
                line,
                format!(
                    "format version {} is newer than supported {EVENT_FORMAT_VERSION}",
                    event.v
                ),
            ));
        }
        if event.seq <= out.last_seq {
            return Err(corrupt(
                line,
                format!("seq {} does not follow {}", event.seq, out.last_seq),
            ));
        }
        out.last_seq = event.seq;
        out.events.push(event);
        offset += raw.len();
    }
    Ok(offset as u64)
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
