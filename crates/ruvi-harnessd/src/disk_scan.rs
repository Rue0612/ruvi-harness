//! Bounded parallel directory traversal and single-pass per-worktree disk
//! accounting for [`crate::disk`].
//!
//! Traversal never follows symbolic links (`DirEntry::metadata` uses `lstat`
//! on Unix) and deduplicates hard-linked files by `(dev, ino)` across worker
//! threads before summing.

use std::collections::{BTreeMap, HashMap};
use std::fs::{DirEntry, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

/// Maximum number of worker threads used for parallel directory walks so scans
/// do not saturate host I/O or starve active agents.
const MAX_SCAN_WORKERS: usize = 4;

/// Size of the blocks a file is counted in, on every Unix.
#[cfg(unix)]
const BLOCK_BYTES: u64 = 512;

/// Shallow expansion depth for `bytes_in` to expose independent subdirectories
/// before dispatching to workers.
const MAX_EXPAND_DEPTH: usize = 2;

/// Single-pass disk usage breakdown for a service's data directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskBreakdown {
    /// Exact total bytes across all scanned directories (hard-link
    /// deduplicated).
    pub total_bytes: u64,
    /// Bytes solely attributable to each tracked directory bucket (unique
    /// files, directories, and hard-linked inodes appearing only inside that
    /// bucket).
    pub bucket_bytes: BTreeMap<PathBuf, u64>,
    /// Hard-linked file groups shared across multiple buckets or between a
    /// bucket and non-bucket paths.
    pub(crate) cross_shared: Vec<SharedGroup>,
}

/// Hard-linked files sharing the exact same set of tracked buckets (and
/// optionally an outside non-bucket path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SharedGroup {
    pub(crate) bytes: u64,
    pub(crate) outside: bool,
    pub(crate) buckets: Vec<PathBuf>,
}

struct WorkItem {
    dir: PathBuf,
    bucket: Option<usize>,
}

#[cfg(unix)]
struct WorkerShared {
    bytes: u64,
    outside: bool,
    buckets: Vec<usize>,
}

struct WorkerAccum {
    unique_total: u64,
    bucket_unique: Vec<u64>,
    #[cfg(unix)]
    shared: HashMap<(u64, u64), WorkerShared>,
}

impl WorkerAccum {
    fn new(num_buckets: usize) -> Self {
        Self {
            unique_total: 0,
            bucket_unique: vec![0; num_buckets],
            #[cfg(unix)]
            shared: HashMap::new(),
        }
    }

    #[cfg(unix)]
    fn record(&mut self, meta: &Metadata, bucket: Option<usize>) {
        let size = meta.blocks().saturating_mul(BLOCK_BYTES);
        if meta.is_dir() || meta.nlink() == 1 {
            self.unique_total = self.unique_total.saturating_add(size);
            if let Some(idx) = bucket {
                self.bucket_unique[idx] = self.bucket_unique[idx].saturating_add(size);
            }
            return;
        }
        let entry = self
            .shared
            .entry((meta.dev(), meta.ino()))
            .or_insert_with(|| WorkerShared {
                bytes: size,
                outside: false,
                buckets: Vec::new(),
            });
        match bucket {
            Some(idx) if !entry.buckets.contains(&idx) => entry.buckets.push(idx),
            Some(_) => {}
            None => entry.outside = true,
        }
    }

    #[cfg(not(unix))]
    fn record(&mut self, meta: &Metadata, bucket: Option<usize>) {
        let size = meta.len();
        self.unique_total = self.unique_total.saturating_add(size);
        if let Some(idx) = bucket {
            self.bucket_unique[idx] = self.bucket_unique[idx].saturating_add(size);
        }
    }
}

fn read_entries(dir: &Path) -> impl Iterator<Item = DirEntry> {
    std::fs::read_dir(dir).into_iter().flatten().flatten()
}

/// Bytes that `dirs` and all in them take on the disk. Never follows a link,
/// and counts a file with several names once: Cargo's builds have many. What
/// can't be read, as a file that goes meanwhile, counts nothing.
#[must_use]
pub fn bytes_in(dirs: Vec<PathBuf>) -> u64 {
    let mut root_accum = WorkerAccum::new(0);
    let mut frontier = dirs;
    let target_items = MAX_SCAN_WORKERS * 2;
    for _ in 0..MAX_EXPAND_DEPTH {
        if frontier.is_empty() || frontier.len() >= target_items {
            break;
        }
        let mut next = Vec::new();
        for dir in frontier {
            for entry in read_entries(&dir) {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                root_accum.record(&meta, None);
                if meta.is_dir() {
                    next.push(entry.path());
                }
            }
        }
        frontier = next;
    }
    let items: Vec<WorkItem> = frontier
        .into_iter()
        .map(|dir| WorkItem { dir, bucket: None })
        .collect();
    run_parallel_walk(root_accum, &items, &[]).total_bytes
}

/// Scans `worktrees_dir`, `agents_dir`, and `git_dir` in a single parallel
/// pass, returning the exact total bytes together with per-worktree and
/// per-proof-build byte contributions.
#[must_use]
pub fn scan_workspace_dirs(
    worktrees_dir: &Path,
    agents_dir: &Path,
    git_dir: &Path,
    proofs_dir_name: &str,
) -> DiskBreakdown {
    let mut buckets: Vec<PathBuf> = Vec::new();
    let mut items: Vec<WorkItem> = Vec::new();
    let mut root_entries: Vec<(Metadata, Option<usize>)> = Vec::new();

    collect_worktree_items(worktrees_dir, &mut buckets, &mut items, &mut root_entries);
    collect_agent_items(
        agents_dir,
        proofs_dir_name,
        &mut buckets,
        &mut items,
        &mut root_entries,
    );
    collect_plain_items(git_dir, &mut items, &mut root_entries);

    let mut root_accum = WorkerAccum::new(buckets.len());
    for (meta, bucket) in &root_entries {
        root_accum.record(meta, *bucket);
    }
    run_parallel_walk(root_accum, &items, &buckets)
}

fn push_bucket(
    path: PathBuf,
    meta: Metadata,
    buckets: &mut Vec<PathBuf>,
    items: &mut Vec<WorkItem>,
    root_entries: &mut Vec<(Metadata, Option<usize>)>,
) {
    let idx = buckets.len();
    buckets.push(path.clone());
    root_entries.push((meta, Some(idx)));
    items.push(WorkItem {
        dir: path,
        bucket: Some(idx),
    });
}

fn collect_worktree_items(
    worktrees_dir: &Path,
    buckets: &mut Vec<PathBuf>,
    items: &mut Vec<WorkItem>,
    root_entries: &mut Vec<(Metadata, Option<usize>)>,
) {
    for project in read_entries(worktrees_dir) {
        let Ok(project_meta) = project.metadata() else {
            continue;
        };
        let is_dir = project_meta.is_dir();
        root_entries.push((project_meta, None));
        if !is_dir {
            continue;
        }
        for wt in read_entries(&project.path()) {
            let Ok(wt_meta) = wt.metadata() else {
                continue;
            };
            if wt_meta.is_dir() {
                push_bucket(wt.path(), wt_meta, buckets, items, root_entries);
            } else {
                root_entries.push((wt_meta, None));
            }
        }
    }
}

fn collect_agent_items(
    agents_dir: &Path,
    proofs_dir_name: &str,
    buckets: &mut Vec<PathBuf>,
    items: &mut Vec<WorkItem>,
    root_entries: &mut Vec<(Metadata, Option<usize>)>,
) {
    for project in read_entries(agents_dir) {
        let Ok(project_meta) = project.metadata() else {
            continue;
        };
        let is_dir = project_meta.is_dir();
        root_entries.push((project_meta, None));
        if !is_dir {
            continue;
        }
        for agent in read_entries(&project.path()) {
            let Ok(agent_meta) = agent.metadata() else {
                continue;
            };
            let agent_is_dir = agent_meta.is_dir();
            root_entries.push((agent_meta, None));
            if !agent_is_dir {
                continue;
            }
            for child in read_entries(&agent.path()) {
                let Ok(child_meta) = child.metadata() else {
                    continue;
                };
                if child_meta.is_dir() && child.file_name() == proofs_dir_name {
                    push_bucket(child.path(), child_meta, buckets, items, root_entries);
                } else {
                    let child_is_dir = child_meta.is_dir();
                    root_entries.push((child_meta, None));
                    if child_is_dir {
                        items.push(WorkItem {
                            dir: child.path(),
                            bucket: None,
                        });
                    }
                }
            }
        }
    }
}

fn collect_plain_items(
    dir: &Path,
    items: &mut Vec<WorkItem>,
    root_entries: &mut Vec<(Metadata, Option<usize>)>,
) {
    for entry in read_entries(dir) {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        root_entries.push((meta, None));
        if is_dir {
            items.push(WorkItem {
                dir: entry.path(),
                bucket: None,
            });
        }
    }
}

fn run_parallel_walk(
    root_accum: WorkerAccum,
    items: &[WorkItem],
    buckets: &[PathBuf],
) -> DiskBreakdown {
    let workers = worker_count(items.len());
    let worker_results = if workers <= 1 {
        let mut accum = WorkerAccum::new(buckets.len());
        for item in items {
            walk_subtree(item, &mut accum);
        }
        vec![accum]
    } else {
        let next = AtomicUsize::new(0);
        thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let next = &next;
                    scope.spawn(move || {
                        let mut accum = WorkerAccum::new(buckets.len());
                        while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                            walk_subtree(item, &mut accum);
                        }
                        accum
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| WorkerAccum::new(buckets.len())))
                .collect()
        })
    };
    merge_accums(root_accum, worker_results, buckets)
}

fn worker_count(item_count: usize) -> usize {
    if item_count <= 1 {
        return item_count;
    }
    let cpus = thread::available_parallelism().map_or(1, usize::from);
    cpus.min(MAX_SCAN_WORKERS).min(item_count)
}

fn walk_subtree(item: &WorkItem, accum: &mut WorkerAccum) {
    let mut stack = vec![item.dir.clone()];
    while let Some(dir) = stack.pop() {
        for entry in read_entries(&dir) {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            accum.record(&meta, item.bucket);
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
}

fn merge_accums(
    root_accum: WorkerAccum,
    workers: Vec<WorkerAccum>,
    buckets: &[PathBuf],
) -> DiskBreakdown {
    let mut total_bytes = root_accum.unique_total;
    let mut bucket_totals = root_accum.bucket_unique;
    #[cfg(unix)]
    let mut merged_shared = root_accum.shared;

    for worker in workers {
        total_bytes = total_bytes.saturating_add(worker.unique_total);
        for (dst, src) in bucket_totals.iter_mut().zip(worker.bucket_unique) {
            *dst = dst.saturating_add(src);
        }
        #[cfg(unix)]
        for (key, ws) in worker.shared {
            let entry = merged_shared.entry(key).or_insert_with(|| WorkerShared {
                bytes: ws.bytes,
                outside: false,
                buckets: Vec::new(),
            });
            entry.outside |= ws.outside;
            for b in ws.buckets {
                if !entry.buckets.contains(&b) {
                    entry.buckets.push(b);
                }
            }
        }
    }

    #[cfg(unix)]
    let cross_shared =
        finalize_shared(merged_shared, &mut total_bytes, &mut bucket_totals, buckets);
    #[cfg(not(unix))]
    let cross_shared = Vec::new();

    DiskBreakdown {
        total_bytes,
        bucket_bytes: buckets.iter().cloned().zip(bucket_totals).collect(),
        cross_shared,
    }
}

#[cfg(unix)]
fn finalize_shared(
    merged_shared: HashMap<(u64, u64), WorkerShared>,
    total_bytes: &mut u64,
    bucket_totals: &mut [u64],
    buckets: &[PathBuf],
) -> Vec<SharedGroup> {
    let mut grouped: BTreeMap<(bool, Vec<usize>), u64> = BTreeMap::new();
    for mut ws in merged_shared.into_values() {
        *total_bytes = total_bytes.saturating_add(ws.bytes);
        if !ws.outside && ws.buckets.len() == 1 {
            let idx = ws.buckets[0];
            bucket_totals[idx] = bucket_totals[idx].saturating_add(ws.bytes);
        } else if !ws.buckets.is_empty() {
            ws.buckets.sort_unstable();
            ws.buckets.dedup();
            let entry = grouped.entry((ws.outside, ws.buckets)).or_default();
            *entry = entry.saturating_add(ws.bytes);
        }
    }
    grouped
        .into_iter()
        .map(|((outside, idxs), bytes)| SharedGroup {
            bytes,
            outside,
            buckets: idxs.into_iter().map(|i| buckets[i].clone()).collect(),
        })
        .collect()
}
