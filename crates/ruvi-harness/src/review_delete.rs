//! A file the agent deleted (Ruvi's decision 0029, harness decision 0076):
//! it is in the review only when the user's copy is the one the agent
//! deleted. One bad change makes Ruvi refuse a whole review, so what it
//! would refuse is held here.

use std::io::ErrorKind;
use std::path::Path;

use ruvi_harness_sandbox::plain_file::read_small_text;
use ruvi_harnessd::review::{MAX_REVIEW_BYTES, text_sha256};
use serde_json::json;

use crate::review_wire::{Before, Change, Current, OpenBuffer, Review, base};

/// Why the user's copy of a file the agent deleted stays.
const LINKED: &str = "deleted; yours is behind a link";
const UNSAVED: &str = "deleted; yours has unsaved changes";
const CHANGED: &str = "deleted; you changed it since";
const UNREADABLE: &str = "deleted; yours can't be read as text";
/// Told on the map when there is nothing left to delete.
const ALREADY: &str = "you don't have this file anymore";

/// Told on the card of a file that the review deletes.
pub(crate) const GOES: &str = "If you accept, it goes to the trash when you finish the review.";

impl Review {
    /// Adds the deletion `change` of a file that the chat's pull request has
    /// as `text`: proposed when that is the text the agent deleted.
    pub fn add_deletion_on_pull(&mut self, root: &Path, change: Change, text: Option<&str>) {
        let path = change.path;
        let Some(text) = text else {
            self.gone.push((path, ALREADY.to_owned()));
            return;
        };
        if change.base_sha256.as_deref() != Some(text_sha256(text).as_str()) {
            self.hold(path, CHANGED);
            return;
        }
        let before = Before {
            path: path.clone(),
            buffer: None,
            text: Some(text.to_owned()),
        };
        self.befores.push(before);
        let proposal =
            json!({ "path": root.join(&path), "delete": true, "base": base(Some(text)) });
        if self.push(path.clone(), proposal) {
            self.deletions.insert(path);
        }
    }

    /// Adds the deletion `change`: proposed when the user's file is the text
    /// the agent started from, on disk and in `buffers`, held otherwise.
    pub fn add_deletion(&mut self, root: &Path, buffers: &[OpenBuffer], change: Change) {
        let path = change.path;
        let text = match users_copy(root, buffers, &path, change.base_sha256.as_deref()) {
            Ok(Some(text)) => text,
            Ok(None) => {
                self.gone.push((path, ALREADY.to_owned()));
                return;
            }
            Err(why) => {
                self.hold(path, why);
                return;
            }
        };
        // Without links, as Ruvi wants the path of what it deletes.
        let real = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let text = Current::Text { text, buffer: None };
        self.befores.push(Before::new(&path, &text));
        let proposal = json!({ "path": real.join(&path), "delete": true });
        if self.push(path.clone(), proposal) {
            self.deletions.insert(path);
        }
    }
}

/// The text of the user's file `path`, when it is `base` and may go; `None`
/// when they have none.
fn users_copy(
    root: &Path,
    buffers: &[OpenBuffer],
    path: &str,
    base: Option<&str>,
) -> Result<Option<String>, &'static str> {
    let file = root.join(path);
    match file.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(UNREADABLE),
        Ok(meta) if !meta.is_file() => return Err(LINKED),
        Ok(_) => {}
    }
    let (Ok(real), Ok(real_root)) = (file.canonicalize(), root.canonicalize()) else {
        return Err(UNREADABLE);
    };
    if real != real_root.join(path) {
        return Err(LINKED);
    }
    let is_it = |open: &&OpenBuffer| open.path.canonicalize().is_ok_and(|open| open == real);
    if buffers.iter().filter(is_it).any(|open| open.modified) {
        return Err(UNSAVED);
    }
    let text = read_small_text(&file, MAX_REVIEW_BYTES).map_err(|_| UNREADABLE)?;
    if base != Some(text_sha256(&text).as_str()) {
        return Err(CHANGED);
    }
    Ok(Some(text))
}

#[cfg(test)]
#[path = "review_delete_tests.rs"]
mod tests;
