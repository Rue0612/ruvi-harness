//! Immutable note files: `notes/<note_id>.md` = TOML frontmatter between `+++`
//! lines, then a Markdown body (`docs/memory-design.md` §3). A note file is
//! written once and later only deleted (purge); it is never edited.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::capsule::{CapsuleError, validate_task_id};
use crate::memory::anchor::{Anchor, AnchorError};
use crate::memory::provenance::Provenance;
use crate::private_fs::{create_private_dir, private_options};

/// Subdirectory of the memory directory holding note files.
pub const NOTES_DIR: &str = "notes";
/// File extension of note files.
const NOTE_EXT: &str = "md";
/// Line that opens and closes the TOML frontmatter.
const FENCE: &str = "+++\n";
/// Longest title, in characters: it must fit in one line of a list.
pub const MAX_TITLE_CHARS: usize = 100;
/// Longest text, in bytes. A note is one fact, not a document.
pub const MAX_BODY_BYTES: usize = 2 * 1024;
/// Most places in the code one note is tied to.
pub const MAX_ANCHORS: usize = 8;

/// Failure reading, writing or purging a note file.
#[derive(Debug, thiserror::Error)]
pub enum NoteError {
    /// The note id is not safe as a filename.
    #[error(transparent)]
    InvalidId(#[from] CapsuleError),
    /// The note file does not exist.
    #[error("no note `{0}`")]
    NotFound(String),
    /// A note with this id already exists; note files are immutable.
    #[error("note `{0}` already exists; note files are immutable")]
    AlreadyExists(String),
    /// The title is empty, too long or not one plain line.
    #[error("a note's title must be one line of 1 to {MAX_TITLE_CHARS} characters")]
    InvalidTitle,
    /// The text is too long.
    #[error("a note's text can't be longer than {MAX_BODY_BYTES} bytes")]
    BodyTooLong,
    /// No anchor, or too many.
    #[error("a note must have 1 to {MAX_ANCHORS} anchors")]
    AnchorCount,
    /// An anchor is malformed.
    #[error(transparent)]
    Anchor(#[from] AnchorError),
    /// The file is not `+++`, TOML, `+++`, body.
    #[error("malformed note file: {0}")]
    Malformed(&'static str),
    /// The frontmatter could not be parsed.
    #[error("invalid note frontmatter: {0}")]
    Parse(#[from] toml::de::Error),
    /// The frontmatter could not be serialized.
    #[error("cannot serialize note frontmatter: {0}")]
    Serialize(#[from] toml::ser::Error),
    /// Filesystem operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Fields of a note that never change after it is written.
///
/// Status and strength are derived from the event log and are never stored
/// here, so the file can stay immutable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteFrontmatter {
    /// Note identifier; also the file stem.
    pub id: String,
    /// Event-log sequence number at creation.
    pub created_seq: u64,
    /// The fact in one line, for lists that don't show the text.
    pub title: String,
    /// The task it was found in; only its agents see it until it is promoted
    /// (§4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Where the note came from, as the daemon saw it.
    pub provenance: Provenance,
    /// The code the note is about (§5).
    pub anchors: Vec<Anchor>,
}

/// Checks what a new note says, before anything is written.
///
/// # Errors
/// What is wrong with the title, the text, the task or an anchor.
pub fn validate_note(frontmatter: &NoteFrontmatter, body: &str) -> Result<(), NoteError> {
    validate_task_id(&frontmatter.id)?;
    if let Some(task) = &frontmatter.task {
        validate_task_id(task)?;
    }
    let title = &frontmatter.title;
    if title.trim().is_empty()
        || title.chars().count() > MAX_TITLE_CHARS
        || title.chars().any(char::is_control)
    {
        return Err(NoteError::InvalidTitle);
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(NoteError::BodyTooLong);
    }
    if !(1..=MAX_ANCHORS).contains(&frontmatter.anchors.len()) {
        return Err(NoteError::AnchorCount);
    }
    for anchor in &frontmatter.anchors {
        anchor.validate()?;
    }
    Ok(())
}

fn note_path(memory_dir: &Path, id: &str) -> Result<PathBuf, NoteError> {
    validate_task_id(id)?;
    Ok(memory_dir.join(NOTES_DIR).join(format!("{id}.{NOTE_EXT}")))
}

/// Writes a new note file, after [`validate_note`]; fails if the id already
/// exists.
pub fn write_note(
    memory_dir: &Path,
    frontmatter: &NoteFrontmatter,
    body: &str,
) -> Result<PathBuf, NoteError> {
    validate_note(frontmatter, body)?;
    let path = note_path(memory_dir, &frontmatter.id)?;
    let text = format!("{FENCE}{}{FENCE}{body}", toml::to_string(frontmatter)?);
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    let mut file = private_options()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => NoteError::AlreadyExists(frontmatter.id.clone()),
            _ => NoteError::Io(e),
        })?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(path)
}

/// Reads and parses a note file into its frontmatter and Markdown body.
pub fn read_note(memory_dir: &Path, id: &str) -> Result<(NoteFrontmatter, String), NoteError> {
    let path = note_path(memory_dir, id)?;
    let text = fs::read_to_string(&path).map_err(|e| not_found_or_io(e, id))?;
    let rest = text
        .strip_prefix(FENCE)
        .ok_or(NoteError::Malformed("missing opening `+++`"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line == FENCE {
            let frontmatter = toml::from_str(&rest[..offset])?;
            return Ok((frontmatter, rest[offset + FENCE.len()..].to_owned()));
        }
        offset += line.len();
    }
    Err(NoteError::Malformed("missing closing `+++`"))
}

/// Deletes a note file (purge); a missing note is [`NoteError::NotFound`].
pub fn purge_note(memory_dir: &Path, id: &str) -> Result<(), NoteError> {
    let path = note_path(memory_dir, id)?;
    fs::remove_file(path).map_err(|e| not_found_or_io(e, id))
}

fn not_found_or_io(e: io::Error, id: &str) -> NoteError {
    if e.kind() == io::ErrorKind::NotFound {
        NoteError::NotFound(id.to_owned())
    } else {
        NoteError::Io(e)
    }
}

#[cfg(test)]
#[path = "note_tests.rs"]
mod tests;
