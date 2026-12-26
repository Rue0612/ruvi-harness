//! Code the user accepted but has not saved yet.
//!
//! Ruvi applies accepted lines to an open buffer without saving it. Proofs run
//! on the user's files (decision 0029), so these buffers count with the text
//! in the editor; every other unsaved edit stays out.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use ruvi_harnessd::review::MAX_REVIEW_FILES;
use serde_json::{Value, json};

use crate::review::{Current, current, open_buffers};
use crate::review_heads::lock;
use ruvi_plugin_sdk::tokio::host::Host;

/// The buffers that hold accepted code since they were last saved.
#[derive(Clone, Default)]
pub(crate) struct Accepted(Arc<Mutex<BTreeSet<u64>>>);

impl Accepted {
    /// Takes a `review/resolved`: notes the open buffers it changed.
    pub(crate) fn resolved(&self, params: &Value) {
        let changed = params["applied"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|file| file["acceptedHunks"].as_u64().is_some_and(|n| n > 0))
            .filter_map(|file| file["buffer"].as_u64());
        lock(&self.0).extend(changed);
    }

    /// Takes a `review/undone`: also a file saved before counts as it is in
    /// the editor from now on, since the user changed what they accepted.
    pub(crate) fn undone(&self, params: &Value) {
        let files = params["files"].as_array().into_iter().flatten();
        lock(&self.0).extend(files.filter_map(|file| file["buffer"].as_u64()));
    }

    /// The files under `root` whose accepted code is not on disk yet, as
    /// `review/proofs` takes them in `open`.
    pub(crate) async fn unsaved(&self, host: &Host, root: &Path) -> Result<Vec<Value>, String> {
        let accepted = lock(&self.0).clone();
        if accepted.is_empty() {
            return Ok(Vec::new());
        }
        let mut buffers = open_buffers(host).await.map_err(|err| err.message)?;
        buffers.retain(|open| open.modified);
        // A saved or closed buffer no longer differs from the disk.
        // One accepted since the question stays.
        let unsaved = |id: &u64| buffers.iter().any(|open| open.buffer == *id);
        lock(&self.0).retain(|id| unsaved(id) || !accepted.contains(id));
        buffers.retain(|open| accepted.contains(&open.buffer));

        let root = root.canonicalize().map_err(|err| err.to_string())?;
        let mut files = Vec::new();
        for open in &buffers {
            // A new file has no path to resolve until it is saved.
            let file = open.path.canonicalize().unwrap_or(open.path.clone());
            let Some(path) = file.strip_prefix(&root).ok().and_then(Path::to_str) else {
                continue;
            };
            let Current::Text { text, .. } = current(host, &root, &buffers, path).await else {
                return Err(format!("{path} could not be read from the editor"));
            };
            files.push(json!({ "path": path, "text": text }));
        }
        if files.len() > MAX_REVIEW_FILES {
            return Err("too many files hold accepted code that is not saved".to_owned());
        }
        Ok(files)
    }
}

#[cfg(test)]
#[path = "review_accepted_tests.rs"]
mod tests;
