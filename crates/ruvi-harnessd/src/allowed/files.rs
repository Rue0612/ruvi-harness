//! What stands at a path that an allowed command names, or that the project
//! has for the user's plan.
//!
//! The agent can change the worktree at any moment, also while this looks. So
//! each part of a path is opened from the one before, and no link is followed.

use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, fstat, openat, statat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

/// Longest file a command may name, in bytes. The user is shown its changes.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
const DIRECTORY: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
/// A pipe never makes the caller wait.
const ANYTHING: OFlags = OFlags::NOFOLLOW
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// What a path of the project was when the user allowed the command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Named {
    /// Nothing. Most words of a command name no file.
    Missing,
    /// A directory. What is in it isn't watched.
    Directory,
    /// A file with this text.
    File(String),
}

/// Why a path can't be part of an allowed command.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    /// It goes through a link.
    #[error("it is a link, or in a directory that is one")]
    Link,
    /// A pipe, a socket or a device.
    #[error("it is not a plain file")]
    NotPlain,
    /// Longer than [`MAX_FILE_BYTES`].
    #[error("it is larger than {} KiB", MAX_FILE_BYTES >> 10)]
    TooBig,
    /// Its changes could not be shown.
    #[error("it is not a text")]
    NotText,
    /// What the system says.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What stands at `path`, from `root`.
///
/// # Errors
/// It is there, but no command may name it.
pub fn look(root: &Path, path: &str) -> Result<Named, FileError> {
    let (parents, name) = path.rsplit_once('/').unwrap_or(("", path));
    let Some(dir) = directory(root, parents)? else {
        return Ok(Named::Missing);
    };
    let Some(file) = open(&dir, name, ANYTHING)? else {
        return Ok(Named::Missing);
    };
    match kind(&file)? {
        FileType::Directory => Ok(Named::Directory),
        FileType::RegularFile => read(file.into()).map(Named::File),
        _ => Err(FileError::NotPlain),
    }
}

/// Opens the directory at `path`, from `root`. `None` when it isn't there.
///
/// # Errors
/// It goes through a link, or what the system says.
pub fn directory(root: &Path, path: &str) -> Result<Option<OwnedFd>, FileError> {
    let flags = OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut dir = openat(CWD, root, flags, Mode::empty()).map_err(io::Error::from)?;
    for part in path.split('/').filter(|part| !part.is_empty()) {
        match open(&dir, part, DIRECTORY)? {
            Some(next) => dir = next,
            None => return Ok(None),
        }
    }
    Ok(Some(dir))
}

/// The first bytes of the file `name` in `dir`, at most `most`. `None` when
/// it isn't there.
///
/// # Errors
/// It is a link or not a plain file, or what the system says.
pub fn start(dir: &OwnedFd, name: &str, most: u64) -> Result<Option<Vec<u8>>, FileError> {
    let Some(file) = open(dir, name, ANYTHING)? else {
        return Ok(None);
    };
    if kind(&file)? != FileType::RegularFile {
        return Err(FileError::NotPlain);
    }
    let mut bytes = Vec::new();
    File::from(file).take(most).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn kind(file: &OwnedFd) -> Result<FileType, FileError> {
    let stat = fstat(file).map_err(io::Error::from)?;
    Ok(FileType::from_raw_mode(stat.st_mode))
}

/// Opens `name` in `dir`. `None` when it isn't there.
fn open(dir: &OwnedFd, name: &str, flags: OFlags) -> Result<Option<OwnedFd>, FileError> {
    match openat(dir, name, flags, Mode::empty()) {
        Ok(file) => Ok(Some(file)),
        Err(Errno::NOENT | Errno::NAMETOOLONG) => Ok(None),
        // Not a directory: a link is refused, and a file has nothing in it.
        Err(Errno::NOTDIR) => match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink => {
                Err(FileError::Link)
            }
            Ok(_) | Err(Errno::NOENT) => Ok(None),
            Err(err) => Err(io::Error::from(err).into()),
        },
        Err(Errno::LOOP) => Err(FileError::Link),
        // A socket, or a device without a driver.
        Err(Errno::NXIO) => Err(FileError::NotPlain),
        Err(err) => Err(io::Error::from(err).into()),
    }
}

fn read(file: File) -> Result<String, FileError> {
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_FILE_BYTES) {
        return Err(FileError::TooBig);
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
        .ok_or(FileError::NotText)
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
