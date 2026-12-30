//! Notes open as text in a review of Ruvi that shows a list (Ruvi decision
//! 0118), each in a file of its own while it is open.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use ruvi_harness_sandbox::plain_file::read_small_text;
use ruvi_harnessd::agent_memory_answer::NoteText;
use ruvi_plugin_sdk::protocol::{Position, methods};
use ruvi_plugin_sdk::tokio::host::Host;
use serde_json::{Value, json};

use crate::notes_text::{headings, to_text};
use crate::plan_text::{place, write};
use crate::review_wire::{Opened, end_of};

/// The folder of the open notes, in the plugin's data directory.
const NOTES_DIR: &str = "notes";
/// Far more than the notes of a task may have.
const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// Where the open notes are.
#[derive(Clone, Default)]
pub(crate) struct NoteFiles {
    dir: Arc<OnceLock<PathBuf>>,
    /// Names each file apart.
    made: Arc<AtomicU64>,
}

impl NoteFiles {
    /// Keeps them under the plugin's `data_dir`.
    pub(crate) fn keep_in(&self, data_dir: &Path) {
        let _ = self.dir.set(data_dir.join(NOTES_DIR));
    }

    /// A new file with the headings of `notes` notes.
    fn new_file(&self, notes: usize) -> io::Result<PathBuf> {
        let dir = self.dir.get().ok_or(io::ErrorKind::NotFound)?;
        let number = self.made.fetch_add(1, Ordering::Relaxed);
        let file = place(dir)?.join(format!("notes-{}-{number}.txt", std::process::id()));
        write(&file, &headings(notes))?;
        Ok(file)
    }

    /// Opens `notes` in a review called `title`, where each is a `what` to
    /// keep or leave out, and returns it with its file.
    pub(crate) async fn propose(
        &self,
        host: &Host,
        (title, what): (&str, &str),
        notes: &[NoteText],
    ) -> Result<(u64, PathBuf), String> {
        let file = self.new_file(notes.len()).map_err(|err| err.to_string())?;
        let params = json!({
            "title": title,
            "layout": "inline",
            "list": what,
            "changes": [{
                "path": file,
                "edits": [{
                    "start": Position { line: 0, col: 0 },
                    "end": end_of(&headings(notes.len())),
                    "text": to_text(notes),
                }],
            }],
        });
        let opened = host.request::<_, Opened>(methods::REVIEW_PROPOSE, &params);
        match opened.await {
            Ok(opened) => Ok((opened.review, file)),
            Err(err) => {
                forget(&file);
                Err(err.message)
            }
        }
    }
}

/// Goes to `review`.
pub(crate) async fn focus(host: &Host, review: u64) -> Result<(), String> {
    let params = json!({ "review": review });
    let shown = host.request::<_, Value>(methods::REVIEW_FOCUS, &params);
    shown.await.map(|_| ()).map_err(|err| err.message)
}

/// What the user left in `file`, which is deleted: the notes are in the
/// memory only.
pub(crate) fn take(file: &Path) -> Result<String, String> {
    let text = read_small_text(file, MAX_TEXT_BYTES);
    forget(file);
    text.map_err(|err| err.to_string())
}

fn forget(file: &Path) {
    if let Err(err) = std::fs::remove_file(file) {
        eprintln!("ruvi-harness: {}: {err}", file.display());
    }
}

/// The places in the list, from 0, of the notes that the user left out: Ruvi
/// names each by the line after its heading, from 1.
pub(crate) fn left_out(params: &Value) -> BTreeSet<usize> {
    let files = params["applied"].as_array().into_iter().flatten();
    let reasons = files.filter_map(|file| file["rejectionReasons"].as_array());
    let lines = reasons.flatten().filter_map(|r| r["baseLine"].as_u64());
    lines
        .filter_map(|line| usize::try_from(line).ok()?.checked_sub(2))
        .collect()
}
