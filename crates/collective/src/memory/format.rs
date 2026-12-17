//! On-disk format versioning for the memory directory.
//!
//! Follows Ruvi ADR 0026's model (see `docs/memory-design.md` §3): a
//! `format.json` file holds the version, one migrator runs per step because the
//! version is older (never because a read failed), the old directory is copied
//! to `memory.v<N>.bak/` first, and a newer version than this reader supports
//! is refused without touching anything.
//!
//! Only *source* data is migrated. Derived data (the index) is never migrated:
//! on a version mismatch it is deleted and rebuilt.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Value of the `format` field identifying a memory directory.
pub const MEMORY_FORMAT_NAME: &str = "collective-memory";
/// Memory format version this build reads and writes.
pub const MEMORY_FORMAT_VERSION: u32 = 1;
/// Name of the version file inside the memory directory.
pub const FORMAT_FILE: &str = "format.json";
/// Owner-only permissions for directories created by `collective`.
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;
/// Owner-only permissions for files written by `collective`.
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;

/// One migration step; index `i` of [`MIGRATORS`] migrates `i + 1` to `i + 2`.
type Migrator = fn(&Path) -> Result<(), FormatError>;

/// Registered migrators. Empty while version 1 is the current version.
const MIGRATORS: &[Migrator] = &[];

/// Contents of `format.json`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FormatFile {
    format: String,
    version: u32,
}

/// What [`ensure_format`] found or did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatState {
    /// The directory was missing its version file and was initialised.
    Created,
    /// The directory already had the current version.
    Current,
    /// The directory was migrated from `from` to the current version.
    Migrated {
        /// Version found on disk before migrating.
        from: u32,
    },
}

/// Failure checking or migrating the memory format.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// The directory was written by a newer build; it is left untouched.
    #[error("memory format version {found} is newer than the supported version {supported}")]
    TooNew {
        /// Version found on disk.
        found: u32,
        /// Highest version this build supports.
        supported: u32,
    },
    /// `format` is not [`MEMORY_FORMAT_NAME`].
    #[error("unexpected memory format name `{0}`")]
    WrongName(String),
    /// Version 0 is never valid.
    #[error("memory format version 0 is invalid")]
    InvalidVersion,
    /// No migrator is registered for a step from `from`.
    #[error("no migrator registered for memory format version {from}")]
    MissingMigrator {
        /// Version that has no migrator.
        from: u32,
    },
    /// The version file is malformed or has unknown fields.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// Filesystem operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Ensures `memory_dir` has the current format, creating or migrating it.
pub fn ensure_format(memory_dir: &Path) -> Result<FormatState, FormatError> {
    ensure_format_with(memory_dir, MIGRATORS, MEMORY_FORMAT_VERSION)
}

/// Generic runner behind [`ensure_format`], parameterised for testing.
fn ensure_format_with(
    memory_dir: &Path,
    migrators: &[Migrator],
    target: u32,
) -> Result<FormatState, FormatError> {
    let path = memory_dir.join(FORMAT_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            create_private_dir(memory_dir)?;
            write_version(memory_dir, target)?;
            return Ok(FormatState::Created);
        }
        Err(e) => return Err(e.into()),
    };
    let file: FormatFile = serde_json::from_slice(&bytes)?;
    if file.format != MEMORY_FORMAT_NAME {
        return Err(FormatError::WrongName(file.format));
    }
    let found = file.version;
    if found == 0 {
        return Err(FormatError::InvalidVersion);
    }
    if found > target {
        return Err(FormatError::TooNew {
            found,
            supported: target,
        });
    }
    if found == target {
        return Ok(FormatState::Current);
    }
    backup_dir(memory_dir, found)?;
    for version in found..target {
        let index = usize::try_from(version - 1).unwrap_or(usize::MAX);
        let migrator = migrators
            .get(index)
            .ok_or(FormatError::MissingMigrator { from: version })?;
        migrator(memory_dir)?;
        write_version(memory_dir, version + 1)?;
    }
    Ok(FormatState::Migrated { from: found })
}

/// Copies `memory_dir` to the sibling `memory.v<version>.bak/`, never
/// overwriting an existing backup.
fn backup_dir(memory_dir: &Path, version: u32) -> Result<PathBuf, FormatError> {
    let name = memory_dir
        .file_name()
        .map_or_else(|| "memory".to_owned(), |n| n.to_string_lossy().into_owned());
    let backup = memory_dir.with_file_name(format!("{name}.v{version}.bak"));
    copy_dir(memory_dir, &backup)?;
    Ok(backup)
}

fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(PRIVATE_DIR_MODE);
    }
    builder.create(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Atomically writes `format.json` (temporary file then rename).
fn write_version(memory_dir: &Path, version: u32) -> Result<(), FormatError> {
    use std::io::Write;
    let file = FormatFile {
        format: MEMORY_FORMAT_NAME.to_owned(),
        version,
    };
    let tmp = memory_dir.join(format!(".{FORMAT_FILE}.{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(PRIVATE_FILE_MODE);
    }
    let mut out = opts.open(&tmp)?;
    out.write_all(&serde_json::to_vec(&file)?)?;
    out.sync_all()?;
    fs::rename(&tmp, memory_dir.join(FORMAT_FILE))?;
    Ok(())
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

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
