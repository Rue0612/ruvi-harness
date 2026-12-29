//! What a chat's tab showed, one JSON object on each line.
//!
//! A block that changed is written again. `(writer, block)` names it, since
//! two Ruvis may show the same chat and number their blocks alike. When the
//! log grows past the active block limit or is read from offset zero while
//! uncompacted, it is atomically compacted so subsequent pages seek directly
//! by byte offset. Compaction only saves work: when it fails, the log still
//! saves and opens, and the reader drops what it was sent twice.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use collective::private_fs::private_options;
use serde::{Deserialize, Serialize};

use super::{ChatError, ChatKey, Chats, lock};
use crate::private_store::write_whole;

/// The file, inside the chat's directory.
const MESSAGES_FILE: &str = "messages.jsonl";
/// Temporary file used during atomic compaction of [`MESSAGES_FILE`].
const NEW_MESSAGES_FILE: &str = "messages.jsonl.new";
/// Clean compaction metadata sidecar recording `(ino, len, lines)`.
const COMPACT_META_FILE: &str = "messages.compact";
/// Most blocks read back, the newest: as many as Ruvi keeps in a chat.
const MAX_BLOCKS: usize = 2000;
/// Extra lines allowed above [`MAX_BLOCKS`] (or above active lines) before
/// [`Chats::save`] compacts [`MESSAGES_FILE`].
const COMPACT_SLACK: usize = 500;
/// Most bytes of blocks in one page, far under the limit of a message.
const PAGE_BYTES: usize = 1024 * 1024;
/// Buffer size for paginated byte-offset reads, keeping overshoot small.
const PAGE_READ_BUF_BYTES: usize = 8 * 1024;

/// One block of the chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    /// The tab that showed it first.
    pub writer: String,
    /// Its number in that tab.
    pub block: u64,
    /// Ruvi's name for what it is. The daemon only keeps it.
    pub kind: String,
    /// What it says.
    pub text: String,
    /// The words of a tool call that may name a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<String>,
    /// When the daemon got it first, in seconds of Unix time. Only the
    /// project's chat keeps it, where each message expires alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// Some blocks of a chat, in order.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Page {
    /// The blocks.
    pub blocks: Vec<Block>,
    /// Byte offset where the next page starts, when there is one.
    pub next: Option<usize>,
}

/// A paginated chat response carrying a file revision token for concurrent
/// compaction detection.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ReadPage {
    /// The blocks and next byte-offset cursor.
    #[serde(flatten)]
    pub page: Page,
    /// Revision token for the compacted file when another page follows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// `true` when the caller's revision token no longer matches and reading
    /// must restart from offset zero.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
}

/// Per-chat log state and byte-read counter shared across [`Chats`] clones.
#[derive(Clone, Debug, Default)]
pub(super) struct LogTracker {
    states: Arc<Mutex<HashMap<ChatKey, LogState>>>,
    read_bytes: Arc<AtomicU64>,
}

impl LogTracker {
    pub(super) fn remove(&self, key: &ChatKey) {
        lock(&self.states).remove(key);
    }
}

/// In-memory tracking of a chat's `messages.jsonl` growth and compaction state.
#[derive(Clone, Copy, Debug, Default)]
struct LogState {
    dirty: bool,
    active_lines: usize,
    total_lines: usize,
    uncompacted_lines: usize,
    /// Times the log was rewritten, which moves its lines.
    rewrites: u64,
    clean_ino: u64,
    clean_len: u64,
}

/// Persisted clean-compaction fingerprint for daemon-restart detection.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct CompactMeta {
    ino: u64,
    len: u64,
    lines: usize,
}

/// Reader wrapper that counts bytes read from `messages.jsonl`.
struct CountingReader<'a, R> {
    inner: R,
    counter: &'a AtomicU64,
}

impl<R: Read> Read for CountingReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.counter.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl Chats {
    /// Total bytes read from chat message logs through this handle.
    #[must_use]
    pub fn read_bytes(&self) -> u64 {
        self.logs.read_bytes.load(Ordering::Relaxed)
    }

    /// Adds `blocks` to the chat, or changes them. `false` when the chat is
    /// gone.
    pub fn save(&self, key: &ChatKey, blocks: &[Block]) -> Result<bool, ChatError> {
        let chat_lock = self.chat_lock(key);
        let _files = lock(&chat_lock);
        match self.load(key) {
            Err(ChatError::NotFound(_)) => return Ok(false),
            chat => chat?,
        };
        let mut lines = Vec::new();
        for block in blocks {
            serde_json::to_writer(&mut lines, block)?;
            lines.push(b'\n');
        }
        let dir = self.dir(key);
        let path = dir.join(MESSAGES_FILE);
        let mut file = private_options()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        let before_meta = file.metadata()?;
        if !ends_a_line(&mut file)? {
            lines.insert(0, b'\n');
        }
        file.write_all(&lines)?;
        drop(file);

        let should_compact = {
            let mut logs = lock(&self.logs.states);
            let state = logs.entry(key.clone()).or_insert_with(|| {
                seed_state_from_disk(&dir, before_meta.ino(), before_meta.len())
            });
            state.dirty = true;
            state.total_lines = state.total_lines.saturating_add(blocks.len());
            state.uncompacted_lines = state.uncompacted_lines.saturating_add(blocks.len());
            should_compact_on_save(*state)
        };
        if should_compact {
            self.try_compact_locked(key);
        }
        Ok(true)
    }

    /// The chat's blocks from byte offset `from` on, as many as fit in a page.
    pub fn read(&self, key: &ChatKey, from: usize) -> Result<Page, ChatError> {
        self.read_page(key, from, None).map(|read| read.page)
    }

    /// Reads a page starting at byte offset `from`, checking `revision` when
    /// continuing past offset zero.
    pub fn read_page(
        &self,
        key: &ChatKey,
        from: usize,
        revision: Option<u64>,
    ) -> Result<ReadPage, ChatError> {
        let opened = {
            let chat_lock = self.chat_lock(key);
            let _files = lock(&chat_lock);
            self.load(key)?;
            let dir = self.dir(key);
            let path = dir.join(MESSAGES_FILE);
            if !path.exists() {
                return Ok(empty_read_page(false));
            }
            if from == 0 && self.needs_compact_locked(key, &dir, &path)? {
                self.try_compact_locked(key);
            }
            let file = match File::open(&path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Ok(empty_read_page(false));
                }
                file => file?,
            };
            let meta = file.metadata()?;
            let rewrites = lock(&self.logs.states).get(key).map_or(0, |s| s.rewrites);
            let current_rev = file_revision(&meta, rewrites);
            if from > 0 && revision.is_some_and(|rev| rev != current_rev) {
                return Ok(empty_read_page(true));
            }
            (file, meta.len(), current_rev)
        };

        let (file, snapshot_len, current_rev) = opened;
        let page = read_slice(file, snapshot_len, from, &self.logs.read_bytes)?;
        let next_rev = page.next.map(|_| current_rev);
        Ok(ReadPage {
            page,
            revision: next_rev,
            reset: false,
        })
    }

    /// Whether `messages.jsonl` has uncompacted updates or does not match its
    /// clean compaction metadata. Caller holds this chat's lock.
    fn needs_compact_locked(&self, key: &ChatKey, dir: &Path, path: &Path) -> io::Result<bool> {
        let meta = fs::metadata(path)?;
        let (ino, len) = (meta.ino(), meta.len());
        let mut logs = lock(&self.logs.states);
        if let Some(state) = logs.get(key)
            && !state.dirty
            && state.clean_ino == ino
            && state.clean_len == len
        {
            return Ok(false);
        }
        if let Some(disk) = read_compact_meta(dir)
            && disk.ino == ino
            && disk.len == len
        {
            let state = logs.entry(key.clone()).or_default();
            state.dirty = false;
            state.active_lines = disk.lines;
            state.total_lines = disk.lines;
            state.uncompacted_lines = 0;
            state.clean_ino = ino;
            state.clean_len = len;
            return Ok(false);
        }
        Ok(true)
    }

    /// [`Self::compact_locked`], whose failure stops nothing. It is tried
    /// again only after the log grew as much again.
    fn try_compact_locked(&self, key: &ChatKey) {
        if let Err(err) = self.compact_locked(key, |_| true) {
            eprintln!("ruvi-harnessd: chat `{}` is not compacted: {err}", key.id());
            // What a full disk left half written.
            let _ = fs::remove_file(self.dir(key).join(NEW_MESSAGES_FILE));
            if let Some(state) = lock(&self.logs.states).get_mut(key) {
                (state.total_lines, state.uncompacted_lines) = (0, 0);
            }
        }
    }

    /// Atomically compacts `messages.jsonl` in exact first-appearance order,
    /// keeping only the newest [`MAX_BLOCKS`] blocks, and of those only the
    /// `kept` ones. Caller holds this chat's lock.
    pub(super) fn compact_locked(
        &self,
        key: &ChatKey,
        kept: impl Fn(&Block) -> bool,
    ) -> Result<(), ChatError> {
        let dir = self.dir(key);
        let path = dir.join(MESSAGES_FILE);
        let mut active = blocks(&path, &self.logs.read_bytes)?;
        active.retain(|_, block| kept(block));
        let new = dir.join(NEW_MESSAGES_FILE);
        let mut out = BufWriter::new(
            private_options()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&new)?,
        );
        for block in active.values() {
            serde_json::to_writer(&mut out, block)?;
            out.write_all(b"\n")?;
        }
        let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&new, &path)?;

        let meta = fs::metadata(&path)?;
        let disk = CompactMeta {
            ino: meta.ino(),
            len: meta.len(),
            lines: active.len(),
        };
        // Without it, a daemon started again compacts once more.
        if let Err(err) = write_compact_meta(&dir, disk) {
            eprintln!("ruvi-harnessd: chat `{}`: {err}", key.id());
        }

        let mut logs = lock(&self.logs.states);
        let state = logs.entry(key.clone()).or_default();
        state.dirty = false;
        state.active_lines = disk.lines;
        state.total_lines = disk.lines;
        state.uncompacted_lines = 0;
        state.rewrites = state.rewrites.wrapping_add(1);
        state.clean_ino = disk.ino;
        state.clean_len = disk.len;
        Ok(())
    }
}

const fn empty_read_page(reset: bool) -> ReadPage {
    ReadPage {
        page: Page {
            blocks: Vec::new(),
            next: None,
        },
        revision: None,
        reset,
    }
}

const fn should_compact_on_save(state: LogState) -> bool {
    state.total_lines >= MAX_BLOCKS + COMPACT_SLACK
        || (state.active_lines > 0
            && state.uncompacted_lines >= COMPACT_SLACK
            && state.total_lines >= state.active_lines.saturating_mul(2))
}

fn seed_state_from_disk(dir: &Path, ino: u64, len: u64) -> LogState {
    if let Some(meta) = read_compact_meta(dir)
        && meta.ino == ino
        && meta.len == len
    {
        return LogState {
            dirty: false,
            active_lines: meta.lines,
            total_lines: meta.lines,
            uncompacted_lines: 0,
            rewrites: 0,
            clean_ino: ino,
            clean_len: len,
        };
    }
    LogState::default()
}

fn read_compact_meta(dir: &Path) -> Option<CompactMeta> {
    let bytes = fs::read(dir.join(COMPACT_META_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_compact_meta(dir: &Path, meta: CompactMeta) -> Result<(), ChatError> {
    write_whole(dir, COMPACT_META_FILE, &serde_json::to_vec(&meta)?)?;
    Ok(())
}

/// Computes a revision token for `messages.jsonl` from its identity and how
/// often it was rewritten. Lines added at its end move none, so keep it.
fn file_revision(meta: &Metadata, rewrites: u64) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = FNV_OFFSET;
    for value in [meta.dev(), meta.ino(), rewrites] {
        for byte in value.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    hash
}

/// Reads one [`PAGE_BYTES`]-bounded page starting at byte offset `from`,
/// bounded to `snapshot_len`, measuring each block by its raw JSON line length.
fn read_slice(
    mut file: File,
    snapshot_len: u64,
    from: usize,
    read_bytes: &AtomicU64,
) -> io::Result<Page> {
    let start = u64::try_from(from).unwrap_or(u64::MAX);
    if start >= snapshot_len {
        return Ok(Page {
            blocks: Vec::new(),
            next: None,
        });
    }
    file.seek(SeekFrom::Start(start))?;
    let bounded = CountingReader {
        inner: file.take(snapshot_len - start),
        counter: read_bytes,
    };
    let mut reader = BufReader::with_capacity(PAGE_READ_BUF_BYTES, bounded);
    let mut offset = from;
    let mut bytes = 0usize;
    let mut page = Page {
        blocks: Vec::new(),
        next: None,
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        let trimmed = line.strip_suffix(b"\n").unwrap_or(&line);
        let Ok(block) = serde_json::from_slice::<Block>(trimmed) else {
            offset = offset.saturating_add(read);
            continue;
        };
        let line_bytes = trimmed.len();
        if bytes.saturating_add(line_bytes) > PAGE_BYTES && !page.blocks.is_empty() {
            page.next = Some(offset);
            break;
        }
        bytes = bytes.saturating_add(line_bytes);
        offset = offset.saturating_add(read);
        page.blocks.push(block);
    }
    Ok(page)
}

/// Whether `file` is empty or ends a line: a daemon that stopped while
/// writing leaves half of one.
fn ends_a_line(file: &mut File) -> io::Result<bool> {
    if file.seek(SeekFrom::End(0))? == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(&last == b"\n")
}

/// The newest blocks of the file at `path`, by their number in it. A line
/// that is not one is left out.
fn blocks(path: &Path, read_bytes: &AtomicU64) -> io::Result<BTreeMap<usize, Block>> {
    let mut blocks = BTreeMap::new();
    let file = match File::open(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(blocks),
        file => file?,
    };
    let counted = CountingReader {
        inner: file,
        counter: read_bytes,
    };
    let mut numbers = HashMap::new();
    for line in BufReader::new(counted).split(b'\n') {
        let Ok(block) = serde_json::from_slice::<Block>(&line?) else {
            continue;
        };
        let next = numbers.len();
        let number = *numbers
            .entry((block.writer.clone(), block.block))
            .or_insert(next);
        if number == next {
            blocks.insert(number, block);
        } else if let Some(shown) = blocks.get_mut(&number) {
            let at = shown.at.or(block.at);
            *shown = Block { at, ..block };
        }
        if blocks.len() > MAX_BLOCKS {
            blocks.pop_first();
        }
    }
    Ok(blocks)
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod tests;
