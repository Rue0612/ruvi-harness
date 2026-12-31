//! Blocking-pool buffer matching, disk reads, and bounded concurrent
//! `editor/text` fetching for [`crate::review`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ruvi_harness_sandbox::plain_file::read_small_text;
use ruvi_harnessd::review::MAX_REVIEW_BYTES;
use ruvi_plugin_sdk::protocol::methods;
use ruvi_plugin_sdk::tokio::host::{Host, HostError};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::review_wire::{Current, OpenBuffer};

/// Maximum concurrent `editor/text` RPCs in flight during review assembly.
pub(crate) const MAX_EDITOR_TEXT_IN_FLIGHT: usize = 12;

/// Pre-canonicalized lookup table over open editor buffers.
///
/// Built once per review turn inside `spawn_blocking` so canonicalization runs
/// in `O(B + C)` instead of `O(C * B)` while preserving exact
/// `buffers.iter().find` first-buffer precedence.
pub(crate) struct BufferIndex {
    exact: HashMap<PathBuf, usize>,
    canonical: HashMap<PathBuf, usize>,
}

impl BufferIndex {
    /// Pre-canonicalizes each open buffer once and records the first index for
    /// each literal and canonical path.
    pub(crate) fn build(buffers: &[OpenBuffer]) -> Self {
        let mut exact = HashMap::with_capacity(buffers.len());
        let mut canonical = HashMap::with_capacity(buffers.len());
        for (idx, open) in buffers.iter().enumerate() {
            exact.entry(open.path.clone()).or_insert(idx);
            if let Ok(canon) = open.path.canonicalize() {
                canonical.entry(canon).or_insert(idx);
            }
        }
        Self { exact, canonical }
    }

    /// Returns the earliest buffer index matching `file` literally or
    /// canonically, matching `buffers.iter().find` precedence.
    pub(crate) fn find(&self, file: &Path) -> Option<usize> {
        let exact_idx = self.exact.get(file).copied();
        if exact_idx == Some(0) || self.canonical.is_empty() {
            return exact_idx;
        }
        let canon_idx = file
            .canonicalize()
            .ok()
            .and_then(|canon| self.canonical.get(&canon).copied());
        match (exact_idx, canon_idx) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Resolves the user's current copy for every changed path in `paths`,
/// preserving `paths` order.
///
/// Pre-canonicalization, buffer matching, and disk reads run on Tokio's
/// blocking pool; matched open buffers are fetched via bounded concurrent
/// `editor/text` RPCs.
pub(crate) async fn resolve_current_files(
    host: &Host,
    root: PathBuf,
    buffers: Vec<OpenBuffer>,
    paths: Vec<String>,
) -> Result<Vec<Current>, String> {
    let (mut currents, open_targets) = tokio::task::spawn_blocking(move || {
        let index = BufferIndex::build(&buffers);
        let mut currents = Vec::with_capacity(paths.len());
        let mut open_targets = Vec::new();
        for (idx, rel) in paths.iter().enumerate() {
            let file = root.join(rel);
            if let Some(buf_idx) = index.find(&file) {
                currents.push(Current::Unreadable);
                open_targets.push((idx, buffers[buf_idx].buffer));
            } else {
                currents.push(read_disk(&file));
            }
        }
        (currents, open_targets)
    })
    .await
    .map_err(|err| err.to_string())?;

    if !open_targets.is_empty() {
        let semaphore = Arc::new(Semaphore::new(MAX_EDITOR_TEXT_IN_FLIGHT));
        let mut in_flight = JoinSet::new();
        for (idx, buffer) in open_targets {
            let host = host.clone();
            let semaphore = Arc::clone(&semaphore);
            in_flight.spawn(async move {
                let Ok(_permit) = semaphore.acquire_owned().await else {
                    return (idx, Current::Unreadable);
                };
                let current = fetch_open_buffer(&host, buffer).await;
                (idx, current)
            });
        }
        while let Some(joined) = in_flight.join_next().await {
            if let Ok((idx, current)) = joined {
                currents[idx] = current;
            }
        }
    }

    Ok(currents)
}

/// Resolves a single path's current copy (open buffer or disk) without
/// blocking the async runtime thread.
pub(crate) async fn resolve_single(
    host: &Host,
    root: PathBuf,
    buffers: Vec<OpenBuffer>,
    path: String,
) -> Current {
    resolve_current_files(host, root, buffers, vec![path])
        .await
        .ok()
        .and_then(|mut items| items.pop())
        .unwrap_or(Current::Unreadable)
}

/// Reads an open buffer's text and version from Ruvi via `editor/text`.
async fn fetch_open_buffer(host: &Host, buffer: u64) -> Current {
    let read: Result<Value, HostError> = host
        .request(methods::EDITOR_TEXT, &json!({ "buffer": buffer }))
        .await;
    match read {
        Ok(read) => match (read["text"].as_str(), read["version"].as_u64()) {
            (Some(text), Some(version)) => Current::Text {
                text: text.to_owned(),
                buffer: Some((buffer, version)),
            },
            _ => Current::Unreadable,
        },
        Err(_) => Current::Unreadable,
    }
}

/// Reads a non-open plain file up to [`MAX_REVIEW_BYTES`] from disk,
/// preserving exact `Current` error mapping.
fn read_disk(file: &Path) -> Current {
    match read_small_text(file, MAX_REVIEW_BYTES) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Current::Missing,
        Err(_) => Current::Unreadable,
        Ok(text) => Current::Text { text, buffer: None },
    }
}
