//! Files and directories an agent closed to their owner. Git passes over what
//! it can't read, with only a warning: work in there would look like no work.
//!
//! The agent may be running, and swap a directory for a link at any moment. So
//! rights are only ever given to what was opened first, never by a path.

use std::ffi::{CStr, CString};
use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::BorrowedFd;
use std::path::Path;

use rustix::fs::{
    AtFlags, CWD, Dir, FileType, Mode, OFlags, RawMode, openat, renameat, statat, unlinkat,
};
use rustix::io::Errno;
use rustix::path::Arg;

use super::WorktreeError;
use crate::git::{Git, GitError};

/// What the owner needs on a directory.
const DIR_RIGHTS: Mode = Mode::RWXU;
/// What the owner needs on a file. No more: a mount point of the sandbox is told
/// apart by being read-only.
const FILE_RIGHTS: Mode = Mode::RUSR;
/// How deep directories are followed, since each one stays open meanwhile.
const MAX_DEPTH: usize = 128;
/// How git starts a line about a directory it passes over.
const PASSED_OVER: &str = "could not open directory";
/// How git starts a line about a file of rules it does without. That hides no
/// file: it only shows more of them.
const NO_RULES: &str = "warning: unable to access '";
/// The highest error number of the systems this runs on.
const LAST_ERROR: i32 = 133;
/// What Rust adds to the system's text of an error.
const ERROR_NUMBER: &str = " (os error ";
/// Start of the name of a directory moved up to be deleted.
const DEEP_PREFIX: &str = ".deep-";

/// Runs `git <args>`, which looks at the files at `root`, and answers what it
/// printed once it could read all of them.
pub(super) fn run_reading_all(
    git: &Git,
    root: &Path,
    args: &[&str],
) -> Result<Vec<u8>, WorktreeError> {
    reading_all(root, || Ok(git.run_with_warnings(args)?))
}

/// Answers what `run` printed, and runs it a second time when git could not
/// read all files at `root` the first time. `run` answers what git printed and
/// what it said.
pub(super) fn reading_all(
    root: &Path,
    run: impl Fn() -> Result<(Vec<u8>, String), WorktreeError>,
) -> Result<Vec<u8>, WorktreeError> {
    match run() {
        Ok((printed, said)) if errors(&said).next().is_none() => return Ok(printed),
        Err(err @ WorktreeError::Git(GitError::Refused(_))) => return Err(err),
        _ => open(root)?,
    }
    let (printed, said) = run()?;
    match errors(&said).find(|line| !line.starts_with(NO_RULES)) {
        Some(line) => Err(io::Error::other(format!("git could not read all files: {line}")).into()),
        None => Ok(printed),
    }
}

/// The lines of what git `said` that are about an error of the system. Git
/// goes on after one, and leaves out what it could not read.
pub(super) fn errors(said: &str) -> impl Iterator<Item = &str> {
    said.lines().filter(|line| {
        let is_error = |number| {
            let text = io::Error::from_raw_os_error(number).to_string();
            let text = text.split(ERROR_NUMBER).next().unwrap_or_default();
            line.strip_suffix(text)
                .is_some_and(|rest| rest.ends_with(": "))
        };
        line.contains(PASSED_OVER) || (1..=LAST_ERROR).any(is_error)
    })
}

/// Deletes `path` and what is in it, if it is there. A link is not followed.
pub(crate) fn delete(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) if fs::symlink_metadata(path)?.is_dir() => delete_closed(path),
        deleted => deleted,
    }
}

/// Deletes the directory `path`, whatever its rights and however deep it is.
fn delete_closed(path: &Path) -> io::Result<()> {
    let top = enter(CWD, path)?;
    let mut moved = 0;
    // Each turn deletes what the one before moved up.
    while !delete_inside(&top, top.fd()?, 0, &mut moved)? {}
    fs::remove_dir(path)
}

/// Deletes all that is in `dir`. What is too deep is moved up to `top`: then it
/// answers `false`, since that is still there.
fn delete_inside(
    dir: &Dir,
    top: BorrowedFd<'_>,
    depth: usize,
    moved: &mut usize,
) -> io::Result<bool> {
    let parent = dir.fd()?;
    let mut all = true;
    for name in names(parent)? {
        let found = statat(parent, &name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(found.st_mode) != FileType::Directory {
            unlinkat(parent, &name, AtFlags::empty())?;
            continue;
        }
        let inside = enter(parent, &name)?;
        if depth == MAX_DEPTH {
            move_up(parent, &name, top, moved)?;
            all = false;
            continue;
        }
        all &= delete_inside(&inside, top, depth + 1, moved)?;
        unlinkat(parent, &name, AtFlags::REMOVEDIR)?;
    }
    Ok(all)
}

/// Moves the directory `name` to `top`, under a name that is free there.
fn move_up(
    parent: BorrowedFd<'_>,
    name: &CStr,
    top: BorrowedFd<'_>,
    moved: &mut usize,
) -> io::Result<()> {
    loop {
        *moved += 1;
        match renameat(parent, name, top, format!("{DEEP_PREFIX}{moved}")) {
            Err(Errno::NOTEMPTY | Errno::EXIST | Errno::NOTDIR) => {}
            done => return Ok(done?),
        }
    }
}

/// Gives the owner its rights on the directory `path` and all that is in it.
/// Does nothing to a link.
fn open(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        open_inside(&enter(CWD, path)?, 0)?;
    }
    Ok(())
}

fn open_inside(dir: &Dir, depth: usize) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(io::Error::other("directories are too deep"));
    }
    let parent = dir.fd()?;
    for name in names(parent)? {
        let found = statat(parent, &name, AtFlags::SYMLINK_NOFOLLOW)?;
        match FileType::from_raw_mode(found.st_mode) {
            FileType::Directory => open_inside(&enter(parent, &name)?, depth + 1)?,
            FileType::RegularFile => {
                need(parent, &name, found.st_mode, FILE_RIGHTS)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Opens the directory `name`, after giving the owner its rights on it.
fn enter(parent: BorrowedFd<'_>, name: impl Arg + Copy) -> io::Result<Dir> {
    let found = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    need(parent, name, found.st_mode, DIR_RIGHTS)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(Dir::new(openat(parent, name, flags, Mode::empty())?)?)
}

/// What is in `dir` now.
fn names(dir: BorrowedFd<'_>) -> io::Result<Vec<CString>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(dir)? {
        let name = entry?.file_name().to_owned();
        if ![c".", c".."].contains(&name.as_c_str()) {
            names.push(name);
        }
    }
    Ok(names)
}

/// Adds `needed` to the rights of `name`, which has `raw`, if it lacks them.
fn need(
    parent: BorrowedFd<'_>,
    name: impl Arg + Copy,
    raw: RawMode,
    needed: Mode,
) -> io::Result<()> {
    if Mode::from_raw_mode(raw).contains(needed) {
        return Ok(());
    }
    give(parent, name, FileType::from_raw_mode(raw), needed)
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
    let opened = openat(parent, name, flags, Mode::empty())?;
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
