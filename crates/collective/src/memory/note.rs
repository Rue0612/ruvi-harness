//! Immutable note files: `notes/<note_id>.md` = TOML frontmatter between `+++`
//! lines, then a Markdown body (`docs/memory-design.md` §3). A note file is
//! written once and later only deleted (purge); it is never edited.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::capsule::{CapsuleError, validate_task_id};

/// Subdirectory of the memory directory holding note files.
pub const NOTES_DIR: &str = "notes";
/// File extension of note files.
const NOTE_EXT: &str = "md";
/// Line that opens and closes the TOML frontmatter.
const FENCE: &str = "+++\n";
/// Owner-only permissions for the notes directory.
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;
/// Owner-only permissions for note files.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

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
    /// Where the note came from (opaque until the provenance type lands).
    pub provenance: String,
    /// Code anchors of the note (opaque until the anchor type lands).
    pub anchors: Vec<String>,
}

fn note_path(memory_dir: &Path, id: &str) -> Result<PathBuf, NoteError> {
    validate_task_id(id)?;
    Ok(memory_dir.join(NOTES_DIR).join(format!("{id}.{NOTE_EXT}")))
}

/// Writes a new note file; fails if the id already exists.
pub fn write_note(
    memory_dir: &Path,
    frontmatter: &NoteFrontmatter,
    body: &str,
) -> Result<PathBuf, NoteError> {
    let path = note_path(memory_dir, &frontmatter.id)?;
    let text = format!("{FENCE}{}{FENCE}{body}", toml::to_string(frontmatter)?);
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    let mut file = create_private_file(&path).map_err(|e| match e.kind() {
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

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(PRIVATE_DIR_MODE);
    }
    builder.create(dir)
}

fn create_private_file(path: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(PRIVATE_FILE_MODE);
    }
    opts.open(path)
}

#[cfg(test)]
#[path = "note_tests.rs"]
mod tests;
