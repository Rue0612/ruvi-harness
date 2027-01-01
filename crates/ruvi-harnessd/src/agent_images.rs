//! Images the user sends to an agent, and the ones an agent makes.
//!
//! The agent gets a copy of each, in a folder of its read-only home, and
//! only of files whose bytes say they are an image (harness decision 0065).

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ruvi_harness_sandbox::plain_file::{LastLink, open_plain_with_metadata, read_small};
use ruvi_harness_sandbox::private_fs::ensure_private_dir;

use crate::backend::BackendCapabilities;

/// The folder of the copies, in the agent's home.
pub(crate) const IMAGES_DIR: &str = ".ruvi-images";
/// Largest image sent, what the model APIs accept.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
/// Most images of one message, and most shown from one turn.
const MAX_IMAGES: usize = 8;
/// Longest start of a file that says what it is.
const MAGIC_BYTES: usize = 12;
/// The copies are never changed.
const COPY_MODE: u32 = 0o400;

/// Where the copies go for a backend that takes images.
pub(crate) fn dir_in(home: &Path, caps: &BackendCapabilities) -> Option<PathBuf> {
    caps.supports_images.then(|| home.join(IMAGES_DIR))
}

/// The extension of the format `head` starts, or `None` for anything else.
fn extension_of(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if head.starts_with(b"\xff\xd8\xff") {
        Some("jpg")
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some("gif")
    } else if head.starts_with(b"RIFF") && head.get(8..MAGIC_BYTES) == Some(b"WEBP") {
        Some("webp")
    } else {
        None
    }
}

fn refused(path: &Path, why: &str) -> io::Error {
    let message = format!("{}: {why}", path.display());
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// The bytes and extension of the image at `path`.
fn read_image(path: &Path) -> io::Result<(Vec<u8>, &'static str)> {
    let bytes = read_small(path, MAX_IMAGE_BYTES).map_err(|err| match err.kind() {
        io::ErrorKind::InvalidInput => refused(path, "not a file"),
        io::ErrorKind::FileTooLarge => refused(path, "larger than 5 MB"),
        _ => err,
    })?;
    let extension =
        extension_of(&bytes).ok_or_else(|| refused(path, "not a PNG, JPEG, GIF or WebP image"))?;
    Ok((bytes, extension))
}

/// Replaces the copies in `dir` with copies of `sources`, and returns them.
/// Fails without sending anything when one of them is not an image.
pub(crate) fn copy_in(dir: &Path, sources: &[PathBuf]) -> io::Result<Vec<PathBuf>> {
    if sources.len() > MAX_IMAGES {
        return Err(io::Error::other("at most 8 images go with one message"));
    }
    let images: Vec<_> = sources
        .iter()
        .map(|p| read_image(p))
        .collect::<Result<_, _>>()?;
    ensure_private_dir(dir)?;
    for entry in fs::read_dir(dir)? {
        fs::remove_file(entry?.path())?;
    }
    let mut copies = Vec::new();
    for (number, (bytes, extension)) in images.into_iter().enumerate() {
        let copy = dir.join(format!("{}.{extension}", number + 1));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(COPY_MODE);
        options.open(&copy)?.write_all(&bytes)?;
        copies.push(copy);
    }
    Ok(copies)
}

/// A plain file as it was at one moment.
pub(crate) type Seen = (PathBuf, SystemTime, u64);

#[cfg(test)]
pub(crate) mod open_trace {
    use std::cell::Cell;

    thread_local! {
        static COUNT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn record() {
        COUNT.with(|count| {
            if let Some(n) = count.get() {
                count.set(Some(n + 1));
            }
        });
    }

    pub(crate) fn capture<T>(run: impl FnOnce() -> T) -> (T, usize) {
        let prev = COUNT.with(|count| count.replace(Some(0)));
        let result = run();
        let opens = COUNT.with(|count| count.replace(prev)).unwrap_or(0);
        (result, opens)
    }
}

/// Metadata-only snapshot of plain files up to [`MAX_IMAGE_BYTES`] among
/// `changed`, paths relative to `root`. Does not open or read any file bytes;
/// symlinks and non-plain files are skipped.
pub(crate) fn snapshot(root: &Path, changed: &[String]) -> BTreeSet<Seen> {
    changed
        .iter()
        .filter_map(|relative| {
            let path = root.join(relative);
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.file_type().is_file() || meta.len() > MAX_IMAGE_BYTES as u64 {
                return None;
            }
            Some((path, meta.modified().ok()?, meta.len()))
        })
        .collect()
}

/// The image files among `changed` (relative to `root`) that are new or
/// modified compared to `before`, capped at [`MAX_IMAGES`]. Unchanged files
/// are skipped via `symlink_metadata` without opening them.
pub(crate) fn made_among(root: &Path, before: &BTreeSet<Seen>, changed: &[String]) -> Vec<PathBuf> {
    let mut paths: Vec<&str> = changed.iter().map(String::as_str).collect();
    paths.sort_unstable();
    paths.dedup();
    paths
        .into_iter()
        .filter_map(|relative| {
            let path = root.join(relative);
            let stat = fs::symlink_metadata(&path).ok()?;
            if !stat.file_type().is_file() || stat.len() > MAX_IMAGE_BYTES as u64 {
                return None;
            }
            let pre = (path.clone(), stat.modified().ok()?, stat.len());
            if before.contains(&pre) {
                return None;
            }
            #[cfg(test)]
            open_trace::record();
            let (mut file, meta) = open_plain_with_metadata(&path, LastLink::Refuse).ok()?;
            if meta.len() > MAX_IMAGE_BYTES as u64 {
                return None;
            }
            let seen = (path, meta.modified().ok()?, meta.len());
            if before.contains(&seen) {
                return None;
            }
            let mut head = [0; MAGIC_BYTES];
            let read = file.read(&mut head).ok()?;
            extension_of(head.get(..read)?)?;
            Some(seen.0)
        })
        .take(MAX_IMAGES)
        .collect()
}

#[cfg(test)]
#[path = "agent_images_tests.rs"]
mod tests;
