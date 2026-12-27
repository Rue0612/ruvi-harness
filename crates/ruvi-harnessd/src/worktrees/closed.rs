//! Files and directories an agent closed to their owner. Git passes over what
//! it can't read, with only a warning: work in there would look like no work.
//!
//! The agent may be running, and swap a directory for a link at any moment. So
//! rights are only ever given to what was opened first, never by a path.

use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, statat};
use rustix::path::Arg;

use super::WorktreeError;
use crate::git::Git;

/// What the owner needs on a directory.
const DIR_RIGHTS: Mode = Mode::RWXU;
/// What the owner needs on a file.
const FILE_RIGHTS: Mode = Mode::RUSR.union(Mode::WUSR);
/// How deep directories are followed, each with a file open.
const MAX_DEPTH: usize = 256;
/// What git says of what it could not read, untranslated.
const DENIED: &str = "Permission denied";

/// Runs `git <args>`, which looks at the files at `root`, and answers what it
/// printed once it could read all of them.
pub(super) fn run_reading_all(
    git: &Git,
    root: &Path,
    args: &[&str],
) -> Result<Vec<u8>, WorktreeError> {
    let (printed, warnings) = git.run_with_warnings(args)?;
    if !warnings.contains(DENIED) {
        return Ok(printed);
    }
    open(root)?;
    let (printed, warnings) = git.run_with_warnings(args)?;
    if warnings.contains(DENIED) {
        return Err(io::Error::new(ErrorKind::PermissionDenied, warnings).into());
    }
    Ok(printed)
}

/// Deletes `path` and what is in it, if it is there. A link is not followed.
pub(crate) fn delete(path: &Path) -> io::Result<()> {
    let mut deleted = fs::remove_dir_all(path);
    if matches!(&deleted, Err(err) if err.kind() == ErrorKind::PermissionDenied) {
        open(path)?;
        deleted = fs::remove_dir_all(path);
    }
    match deleted {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Gives the owner its rights on the directory `path` and all that is in it.
/// Does nothing to a link.
fn open(path: &Path) -> io::Result<()> {
    open_entry(CWD, path, 0)
}

fn open_entry(parent: BorrowedFd<'_>, name: impl Arg + Copy, depth: usize) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(io::Error::other("directories are too deep"));
    }
    let found = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let kind = FileType::from_raw_mode(found.st_mode);
    let needed = match kind {
        FileType::Directory => DIR_RIGHTS,
        FileType::RegularFile => FILE_RIGHTS,
        _ => return Ok(()),
    };
    if !Mode::from_raw_mode(found.st_mode).contains(needed) {
        give(parent, name, kind, needed)?;
    }
    if kind != FileType::Directory {
        return Ok(());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = rustix::fs::openat(parent, name, flags, Mode::empty())?;
    for entry in Dir::read_from(&dir)? {
        let entry = entry?;
        if ![c".", c".."].contains(&entry.file_name()) {
            open_entry(dir.as_fd(), entry.file_name(), depth + 1)?;
        }
    }
    Ok(())
}

/// Adds `needed` to the rights of `name`, if it is still of `kind`.
#[cfg(target_os = "linux")]
fn give(
    parent: BorrowedFd<'_>,
    name: impl Arg + Copy,
    kind: FileType,
    needed: Mode,
) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;

    // Works without any right on it, and stays on it whatever comes in its place.
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = rustix::fs::openat(parent, name, flags, Mode::empty())?;
    let found = rustix::fs::fstat(&opened)?;
    if FileType::from_raw_mode(found.st_mode) != kind {
        return Err(io::Error::other(
            "it changed while its rights were given back",
        ));
    }
    let itself = format!("/proc/self/fd/{}", opened.as_raw_fd());
    let rights = Mode::from_raw_mode(found.st_mode) | needed;
    Ok(rustix::fs::chmod(itself, rights)?)
}

/// Adds `needed` to the rights of `name`, unless it is a link.
#[cfg(not(target_os = "linux"))]
fn give(
    parent: BorrowedFd<'_>,
    name: impl Arg + Copy,
    _kind: FileType,
    needed: Mode,
) -> io::Result<()> {
    let found = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let rights = Mode::from_raw_mode(found.st_mode) | needed;
    Ok(rustix::fs::chmodat(
        parent,
        name,
        rights,
        AtFlags::SYMLINK_NOFOLLOW,
    )?)
}

#[cfg(test)]
#[path = "closed_tests.rs"]
mod tests;
