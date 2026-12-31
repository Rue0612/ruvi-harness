//! Multi-page saved-chat pagination benchmark comparing the pre-fix baseline
//! (uncompacted `messages.jsonl` re-read from byte zero and re-serialized on
//! every 1 MiB page) against compacted log + byte-offset cursor pagination.
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench chat_read --locked
//! ```

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write as _};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ruvi_harnessd::chats::messages::Block;
use ruvi_harnessd::chats::{CHATS_DIR, Chat, ChatKey, Chats, Talk, WhyUnread, WorksFor, now};

const REPO: &str = "/work/bench-chat";
const CHAT_ID: &str = "claude-1";
const BLOCK_COUNT: usize = 2000;
const BLOCK_BYTES: usize = 32 * 1024;
const UPDATE_CHURN: usize = 2000;
const MAX_BLOCKS: usize = 2000;
const PAGE_BYTES: usize = 1024 * 1024;
const BYTES_PER_MIB: f64 = 1024.0 * 1024.0;
const MICROS_PER_MILLI: f64 = 1000.0;

struct BenchResult {
    blocks: Vec<Block>,
    pages: usize,
    elapsed: Duration,
    bytes_read: u64,
}

struct ByteCounter<R> {
    inner: R,
    bytes: u64,
}

impl<R: Read> Read for ByteCounter<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }
}

fn main() -> ExitCode {
    let tmp = tempfile::tempdir().expect("tempdir");
    let baseline_path = tmp.path().join("baseline_messages.jsonl");
    let chats = Chats::new(tmp.path());
    let key = create_chat(&chats);

    let (initial, updates) = build_workload();
    write_uncompacted_log(&baseline_path, &initial, &updates);
    let uncompacted_size = fs::metadata(&baseline_path).expect("meta").len();

    let save_start = Instant::now();
    chats.save(&key, &initial).expect("save initial");
    for chunk in updates.chunks(64) {
        chats.save(&key, chunk).expect("save update chunk");
    }
    let save_elapsed = save_start.elapsed();

    let compacted_path = find_messages_file(tmp.path());
    let compacted_size = fs::metadata(&compacted_path).expect("compacted meta").len();

    let before = run_baseline(&baseline_path);
    let after_warm = run_compacted(&chats, &key);
    let restarted = Chats::new(tmp.path());
    let after_restart = run_compacted(&restarted, &key);

    assert_eq!(
        before.blocks, after_warm.blocks,
        "compacted pagination must match baseline blocks identically"
    );
    assert_eq!(
        before.blocks, after_restart.blocks,
        "post-restart pagination must match baseline blocks identically"
    );

    println!(
        "workload: {BLOCK_COUNT} blocks x {} KiB + {UPDATE_CHURN} updates (save+compact: {})",
        BLOCK_BYTES / 1024,
        millis(save_elapsed)
    );
    println!(
        "disk size: uncompacted {:.1} MiB -> compacted {:.1} MiB",
        mib(uncompacted_size),
        mib(compacted_size)
    );
    println!(
        "baseline (uncompacted full scan/page): {} across {} pages, read {:.1} MiB",
        millis(before.elapsed),
        before.pages,
        mib(before.bytes_read)
    );
    println!(
        "after    (compacted byte-offset seek): {} across {} pages, read {:.1} MiB [{:.1}x faster, {:.1}x less I/O]",
        millis(after_warm.elapsed),
        after_warm.pages,
        mib(after_warm.bytes_read),
        ratio_duration(before.elapsed, after_warm.elapsed),
        ratio_u64(before.bytes_read, after_warm.bytes_read),
    );
    println!(
        "restart  (fresh Chats, compacted log): {} across {} pages, read {:.1} MiB [{:.1}x faster, {:.1}x less I/O]",
        millis(after_restart.elapsed),
        after_restart.pages,
        mib(after_restart.bytes_read),
        ratio_duration(before.elapsed, after_restart.elapsed),
        ratio_u64(before.bytes_read, after_restart.bytes_read),
    );

    let max_linear = compacted_size * 2;
    if after_warm.bytes_read <= max_linear && after_restart.bytes_read <= max_linear {
        ExitCode::SUCCESS
    } else {
        eprintln!("linear I/O check FAILED: compacted_size={compacted_size}");
        ExitCode::FAILURE
    }
}

fn create_chat(chats: &Chats) -> ChatKey {
    let key = ChatKey::new(Path::new(REPO), CHAT_ID).expect("key");
    let chat = Chat {
        id: CHAT_ID.to_owned(),
        backend: "claude".to_owned(),
        session_id: "bench-session".to_owned(),
        title: Some("Benchmark chat".to_owned()),
        last_used: now(),
        remade: false,
        reviewed: None,
        reviewed_test: false,
        model: None,
        unread: false,
        why_unread: WhyUnread::default(),
        memory: 0,
        works_for: WorksFor::default(),
        plan_task: None,
        talk: Talk::default(),
        opened: None,
    };
    let hold = chats.hold(&key).expect("hold");
    chats.store(&hold, &chat).expect("store");
    key
}

fn build_workload() -> (Vec<Block>, Vec<Block>) {
    let base_text = "x".repeat(BLOCK_BYTES - 32);
    let initial: Vec<Block> = (1..=BLOCK_COUNT as u64)
        .map(|n| Block {
            writer: "tab-1".to_owned(),
            block: n,
            kind: "agent".to_owned(),
            text: format!("b{n:04}-{base_text}"),
            names: None,
            at: None,
        })
        .collect();
    let updates: Vec<Block> = (0..UPDATE_CHURN as u64)
        .map(|i| {
            let target = (i % BLOCK_COUNT as u64) + 1;
            Block {
                writer: "tab-1".to_owned(),
                block: target,
                kind: "agent".to_owned(),
                text: format!("u{i:04}-{base_text}"),
                names: None,
                at: None,
            }
        })
        .collect();
    (initial, updates)
}

fn write_uncompacted_log(path: &Path, initial: &[Block], updates: &[Block]) {
    let mut file = io::BufWriter::new(File::create(path).expect("create baseline"));
    for block in initial.iter().chain(updates.iter()) {
        serde_json::to_writer(&mut file, block).expect("serialize");
        file.write_all(b"\n").expect("newline");
    }
    file.flush().expect("flush");
}

fn find_messages_file(data_dir: &Path) -> std::path::PathBuf {
    let chats_dir = data_dir.join(CHATS_DIR);
    for project in fs::read_dir(chats_dir).expect("read chats dir") {
        let project = project.expect("entry").path();
        let candidate = project.join(CHAT_ID).join("messages.jsonl");
        if candidate.exists() {
            return candidate;
        }
    }
    panic!("messages.jsonl not found under data_dir");
}

/// Simulates the pre-fix `Chats::read`: scans and JSON-parses the full
/// uncompacted log from byte zero on every page and re-serializes every
/// returned block with `serde_json::to_vec`.
fn run_baseline(path: &Path) -> BenchResult {
    let start = Instant::now();
    let (mut from, mut all, mut pages, mut total_bytes) = (Some(0usize), Vec::new(), 0usize, 0u64);
    while let Some(cursor) = from {
        let (active, read_bytes) = scan_all_blocks(path);
        total_bytes += read_bytes;
        let mut page_bytes = 0usize;
        let mut page_blocks = Vec::new();
        let mut next = None;
        for (number, block) in active.range(cursor..) {
            page_bytes += serde_json::to_vec(block).expect("to_vec").len();
            if page_bytes > PAGE_BYTES && !page_blocks.is_empty() {
                next = Some(*number);
                break;
            }
            page_blocks.push(block.clone());
        }
        all.extend(page_blocks);
        from = next;
        pages += 1;
    }
    BenchResult {
        blocks: all,
        pages,
        elapsed: start.elapsed(),
        bytes_read: total_bytes,
    }
}

fn scan_all_blocks(path: &Path) -> (BTreeMap<usize, Block>, u64) {
    let file = File::open(path).expect("open baseline");
    let mut reader = BufReader::new(ByteCounter {
        inner: file,
        bytes: 0,
    });
    let mut blocks = BTreeMap::new();
    let mut numbers = HashMap::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).expect("read_until");
        if read == 0 {
            break;
        }
        let trimmed = line.strip_suffix(b"\n").unwrap_or(&line);
        let Ok(block) = serde_json::from_slice::<Block>(trimmed) else {
            continue;
        };
        let next = numbers.len();
        let number = *numbers
            .entry((block.writer.clone(), block.block))
            .or_insert(next);
        if number == next {
            blocks.insert(number, block);
        } else if let Some(shown) = blocks.get_mut(&number) {
            *shown = block;
        }
        if blocks.len() > MAX_BLOCKS {
            blocks.pop_first();
        }
    }
    let bytes = reader.into_inner().bytes;
    (blocks, bytes)
}

fn run_compacted(chats: &Chats, key: &ChatKey) -> BenchResult {
    let before_bytes = chats.read_bytes();
    let start = Instant::now();
    let (mut from, mut revision, mut all, mut pages) = (Some(0usize), None, Vec::new(), 0usize);
    while let Some(cursor) = from {
        let res = chats.read_page(key, cursor, revision).expect("read_page");
        assert!(!res.reset);
        revision = res.revision.or(revision);
        all.extend(res.page.blocks);
        from = res.page.next;
        pages += 1;
    }
    BenchResult {
        blocks: all,
        pages,
        elapsed: start.elapsed(),
        bytes_read: chats.read_bytes() - before_bytes,
    }
}

#[expect(clippy::cast_precision_loss, reason = "byte counts far below 2^52")]
fn mib(bytes: u64) -> f64 {
    bytes as f64 / BYTES_PER_MIB
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 us")]
fn millis(duration: Duration) -> String {
    format!("{:.2} ms", duration.as_micros() as f64 / MICROS_PER_MILLI)
}

#[expect(clippy::cast_precision_loss, reason = "durations far below 2^52 ns")]
fn ratio_duration(numerator: Duration, denominator: Duration) -> f64 {
    numerator.as_nanos() as f64 / denominator.as_nanos().max(1) as f64
}

#[expect(clippy::cast_precision_loss, reason = "byte counts far below 2^52")]
fn ratio_u64(numerator: u64, denominator: u64) -> f64 {
    numerator as f64 / denominator.max(1) as f64
}
