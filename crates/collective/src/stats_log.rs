//! Append-only per-task flight recorder log (`docs/flight-recorder-design.md`).
//!
//! One JSON object per line in `<data-dir>/stats/<task_id>.jsonl`. Records hold
//! counts, byte sizes and names only: never command output, file contents,
//! tool arguments or tool results. The daemon is the single writer (an
//! exclusive lock on the file); readers need no lock.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{TaskStats, TokenSource, TurnUsage, WastedCall, WastedReason};
use crate::capsule::{CapsuleError, validate_task_id};
use crate::private_fs::{create_private_dir, private_options};

/// Version written to, and the newest accepted from, every line.
pub const STATS_FORMAT_VERSION: u32 = 1;
/// Directory (inside the data dir) holding one log per task.
pub const STATS_DIR: &str = "stats";
/// Extension of a task's log file.
const STATS_EXT: &str = "jsonl";
/// A task's log never grows past this many bytes, `truncated` line included.
pub const STATS_FILE_CAP_BYTES: u64 = 4 * 1024 * 1024;
/// Agent ids and tool names are cut to this many characters.
pub const MAX_NAME_CHARS: usize = 128;
/// Bytes per token used for the wasted-call estimate. No provider reports
/// per-call tokens, so the cost of a wasted call is always an estimate.
pub const BYTES_PER_TOKEN_ESTIMATE: u64 = 4;

/// What the daemon put into an agent's context.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectedKind {
    /// A block pushed into the agent's first prompt.
    PushBlock,
    /// The result of a tool the daemon served.
    ToolResult,
    /// A slice returned by `output_read`.
    OutputRead,
}

/// One line of the log, without its version field.
///
/// Turn numbers order the records; only `start` carries a time, for humans,
/// so the benchmark compares records without timestamps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum StatsRecord {
    /// A daemon session started writing this log.
    Start {
        /// Unix time in milliseconds.
        at_ms: u64,
    },
    /// Token counts of one turn.
    Turn {
        /// Agent id.
        agent: String,
        /// Turn number within the agent's session.
        turn: u64,
        /// Uncached input tokens.
        input: u64,
        /// Input tokens served from the prompt cache.
        cache_read: u64,
        /// Input tokens written to the prompt cache.
        cache_write: u64,
        /// Output tokens.
        output: u64,
        /// Where the counts came from.
        source: TokenSource,
    },
    /// Bytes the daemon put into the agent's context.
    Injected {
        /// Agent id.
        agent: String,
        /// Turn number.
        turn: u64,
        /// Bytes injected.
        bytes: u64,
        /// What was injected.
        what: InjectedKind,
    },
    /// A tool call that produced no value.
    Wasted {
        /// Agent id.
        agent: String,
        /// Turn number.
        turn: u64,
        /// Tool name.
        tool: String,
        /// Why the call was wasted.
        reason: WastedReason,
        /// Bytes of arguments plus result as the agent received them.
        bytes: u64,
        /// SHA-256 of the canonical arguments, for repeats.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        args_sha256: Option<String>,
        /// SHA-256 of the result, for repeats.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_sha256: Option<String>,
    },
    /// A test or check run that finished and reported failures.
    FailedTest {
        /// Agent id.
        agent: String,
        /// Turn number.
        turn: u64,
        /// Tool name.
        tool: String,
        /// Bytes of arguments plus result as the agent received them.
        bytes: u64,
    },
    /// The size cap was reached; nothing follows this line.
    Truncated,
}

impl StatsRecord {
    /// Strips control characters from agent ids and tool names and cuts them
    /// to [`MAX_NAME_CHARS`].
    #[must_use]
    pub fn sanitized(self) -> Self {
        match self {
            Self::Turn {
                agent,
                turn,
                input,
                cache_read,
                cache_write,
                output,
                source,
            } => Self::Turn {
                agent: clean_name(&agent),
                turn,
                input,
                cache_read,
                cache_write,
                output,
                source,
            },
            Self::Injected {
                agent,
                turn,
                bytes,
                what,
            } => Self::Injected {
                agent: clean_name(&agent),
                turn,
                bytes,
                what,
            },
            Self::Wasted {
                agent,
                turn,
                tool,
                reason,
                bytes,
                args_sha256,
                result_sha256,
            } => Self::Wasted {
                agent: clean_name(&agent),
                turn,
                tool: clean_name(&tool),
                reason,
                bytes,
                args_sha256: args_sha256.as_deref().map(clean_name),
                result_sha256: result_sha256.as_deref().map(clean_name),
            },
            Self::FailedTest {
                agent,
                turn,
                tool,
                bytes,
            } => Self::FailedTest {
                agent: clean_name(&agent),
                turn,
                tool: clean_name(&tool),
                bytes,
            },
            other @ (Self::Start { .. } | Self::Truncated) => other,
        }
    }
}

/// Token estimate for `bytes` of context, rounded up.
#[must_use]
pub fn estimate_tokens(bytes: u64) -> u64 {
    bytes.div_ceil(BYTES_PER_TOKEN_ESTIMATE)
}

fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect()
}

/// One log line: the version plus the record.
#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    #[serde(flatten)]
    record: StatsRecord,
}

/// Reads only the version, so a newer line is recognised before its fields.
#[derive(Deserialize)]
struct VersionProbe {
    v: u32,
}

/// Failure reading or writing a task's stats log.
#[derive(Debug, thiserror::Error)]
pub enum StatsLogError {
    /// The task id is not a safe file name.
    #[error(transparent)]
    InvalidTaskId(#[from] CapsuleError),
    /// Filesystem failure.
    #[error("stats log I/O error: {0}")]
    Io(#[from] io::Error),
    /// Another writer holds the log.
    #[error("stats log is locked by another writer")]
    Locked,
    /// The log was written by a newer daemon; it stays read-only here.
    #[error(
        "stats log format version {found} is newer than supported {STATS_FORMAT_VERSION}; it is read-only for this daemon"
    )]
    NewerVersion {
        /// The version found on disk.
        found: u32,
    },
    /// A line that is not a torn tail failed validation.
    #[error("corrupt stats log {file}:{line}: {reason}")]
    Corrupt {
        /// The log file.
        file: PathBuf,
        /// One-based line number.
        line: usize,
        /// What was wrong.
        reason: String,
    },
}

/// What [`StatsLog::append`] did with a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appended {
    /// The record was written.
    Written,
    /// The record would have passed the cap: the `truncated` line was
    /// written instead and the log stopped.
    Truncated,
    /// The log had already stopped; nothing was written.
    Dropped,
}

/// Exclusive writer on one task's log.
#[derive(Debug)]
pub struct StatsLog {
    file: File,
    len: u64,
    cap: u64,
    stopped: bool,
}

/// Path of a task's log.
///
/// # Errors
/// [`StatsLogError::InvalidTaskId`] for an unsafe task id.
pub fn stats_path(data_dir: &Path, task_id: &str) -> Result<PathBuf, StatsLogError> {
    validate_task_id(task_id)?;
    Ok(data_dir
        .join(STATS_DIR)
        .join(format!("{task_id}.{STATS_EXT}")))
}

impl StatsLog {
    /// Opens (creating if needed) and locks a task's log, dropping a torn tail.
    ///
    /// # Errors
    /// [`StatsLogError::Locked`] if another writer exists,
    /// [`StatsLogError::NewerVersion`] if a newer daemon wrote it, corruption
    /// or I/O errors.
    pub fn open(data_dir: &Path, task_id: &str) -> Result<Self, StatsLogError> {
        Self::open_with_cap(data_dir, task_id, STATS_FILE_CAP_BYTES)
    }

    fn open_with_cap(data_dir: &Path, task_id: &str, cap: u64) -> Result<Self, StatsLogError> {
        let path = stats_path(data_dir, task_id)?;
        create_private_dir(&data_dir.join(STATS_DIR))?;
        let file = private_options()
            .read(true)
            .append(true)
            .create(true)
            .open(&path)?;
        file.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => StatsLogError::Locked,
            fs::TryLockError::Error(io) => StatsLogError::Io(io),
        })?;
        let scan = scan(&path, &fs::read(&path)?)?;
        if file.metadata()?.len() != scan.valid_len {
            file.set_len(scan.valid_len)?; // drop the torn tail
            file.sync_data()?;
        }
        Ok(Self {
            file,
            len: scan.valid_len,
            cap,
            stopped: scan.truncated,
        })
    }

    /// Appends one record (sanitized). Past the cap, writes one `truncated`
    /// line instead and stops, so a runaway agent cannot fill the disk.
    ///
    /// # Errors
    /// I/O failures; the line is durable (`sync_data`) when this returns `Ok`.
    pub fn append(&mut self, record: StatsRecord) -> Result<Appended, StatsLogError> {
        if self.stopped {
            return Ok(Appended::Dropped);
        }
        let line = encode(&record.sanitized())?;
        let marker = encode(&StatsRecord::Truncated)?;
        let fits = self.len + line.len() as u64 + marker.len() as u64 <= self.cap;
        let (bytes, outcome) = if fits {
            (line, Appended::Written)
        } else {
            (marker, Appended::Truncated)
        };
        self.file.write_all(&bytes)?;
        self.file.sync_data()?;
        self.len += bytes.len() as u64;
        if outcome == Appended::Truncated {
            self.stopped = true;
        }
        Ok(outcome)
    }
}

impl Drop for StatsLog {
    /// Closing the file is not enough: a program being started holds a copy of
    /// it for a moment, and the lock would last as long as that copy.
    fn drop(&mut self) {
        // On failure the lock still ends with the last copy of the file.
        let _ = self.file.unlock();
    }
}

fn encode(record: &StatsRecord) -> io::Result<Vec<u8>> {
    let line = Line {
        v: STATS_FORMAT_VERSION,
        record: record.clone(),
    };
    let mut bytes = serde_json::to_vec(&line)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Totals rebuilt from a task's log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatsReplay {
    /// Turn and wasted-call totals; wasted tokens are estimates.
    pub stats: TaskStats,
    /// Bytes the daemon injected into agents' contexts.
    pub injected_bytes: u64,
    /// How often an agent read the rest of an output with `output_read`.
    pub output_reads: u64,
    /// Whether the log stopped at its size cap.
    pub truncated: bool,
}

/// Rebuilds a task's totals without locking. A missing log is empty; a torn
/// last line is ignored.
///
/// # Errors
/// [`StatsLogError::NewerVersion`], [`StatsLogError::Corrupt`] or I/O errors.
pub fn replay(data_dir: &Path, task_id: &str) -> Result<StatsReplay, StatsLogError> {
    let path = stats_path(data_dir, task_id)?;
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(StatsReplay::default()),
        Err(e) => return Err(e.into()),
    };
    let scan = scan(&path, &bytes)?;
    let mut out = StatsReplay {
        truncated: scan.truncated,
        ..StatsReplay::default()
    };
    for record in scan.records {
        fold(&mut out, record);
    }
    Ok(out)
}

fn fold(out: &mut StatsReplay, record: StatsRecord) {
    match record {
        StatsRecord::Turn {
            input,
            cache_read,
            cache_write,
            output,
            source,
            ..
        } => out.stats.record_turn(TurnUsage {
            input,
            cache_read,
            cache_write,
            output,
            source,
        }),
        StatsRecord::Injected { bytes, what, .. } => {
            out.injected_bytes = out.injected_bytes.saturating_add(bytes);
            if what == InjectedKind::OutputRead {
                out.output_reads = out.output_reads.saturating_add(1);
            }
        }
        StatsRecord::Wasted {
            tool,
            reason,
            bytes,
            ..
        } => out.stats.record_wasted(WastedCall {
            tool,
            reason,
            tokens: estimate_tokens(bytes),
        }),
        StatsRecord::FailedTest { bytes, .. } => {
            out.stats.record_failed_test(estimate_tokens(bytes));
        }
        StatsRecord::Start { .. } | StatsRecord::Truncated => {}
    }
}

struct Scan {
    records: Vec<StatsRecord>,
    /// Byte length of the valid prefix.
    valid_len: u64,
    truncated: bool,
}

fn scan(path: &Path, bytes: &[u8]) -> Result<Scan, StatsLogError> {
    let corrupt = |line: usize, reason: String| StatsLogError::Corrupt {
        file: path.to_path_buf(),
        line,
        reason,
    };
    let mut out = Scan {
        records: Vec::new(),
        valid_len: 0,
        truncated: false,
    };
    let mut offset = 0usize;
    for (idx, raw) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        let line = idx + 1;
        let is_last = offset + raw.len() == bytes.len();
        if is_last && !raw.ends_with(b"\n") {
            break; // torn tail of an interrupted append
        }
        if let Ok(probe) = serde_json::from_slice::<VersionProbe>(raw)
            && probe.v > STATS_FORMAT_VERSION
        {
            return Err(StatsLogError::NewerVersion { found: probe.v });
        }
        let parsed = match serde_json::from_slice::<Line>(raw) {
            Ok(parsed) => parsed,
            Err(_) if is_last => break,
            Err(e) => return Err(corrupt(line, e.to_string())),
        };
        if parsed.v == 0 {
            return Err(corrupt(line, "format version 0 does not exist".into()));
        }
        if out.truncated {
            return Err(corrupt(line, "line after the truncated marker".into()));
        }
        out.truncated = parsed.record == StatsRecord::Truncated;
        out.records.push(parsed.record);
        offset += raw.len();
    }
    out.valid_len = offset as u64;
    Ok(out)
}

#[cfg(test)]
#[path = "stats_log_tests.rs"]
mod tests;
