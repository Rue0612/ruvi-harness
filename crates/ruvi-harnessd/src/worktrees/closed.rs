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
/// The longest path the system takes, in bytes, with the zero at its end.
const MAX_PATH: usize = 4096;
/// How git starts a line about a file of rules it does without: in the
/// worktree, one that is a link.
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
    // Names of the agent's are in what git says. So nothing there is excused
    // before all of the tree was seen to be readable.
    let (printed, said) = run()?;
    let gone = io::Error::from(Errno::NOENT).to_string();
    let gone = gone.split(ERROR_NUMBER).next().unwrap_or_default();
    match errors(&said).find(|line| !line.starts_with(NO_RULES) && !line.ends_with(gone)) {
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
    let Some(found) = if_there(fs::symlink_metadata(path))? else {
        return Ok(());
    };
    if found.is_symlink() {
        return fs::remove_file(path);
    }
    // Not `fs::remove_dir_all`: it keeps a file open and calls itself again for
    // each directory inside another, and an agent can make any number.
    let Some(top) = if_there(enter(CWD, path))? else {
        return Ok(());
    };
    let mut moved = 0;
    // Each turn deletes what the one before moved up.
    while !delete_inside(&top, top.fd()?, 0, &mut moved)? {}
    if_there(fs::remove_dir(path))?;
    Ok(())
}

/// `None` when what `done` was about is not there.
fn if_there<T>(done: io::Result<T>) -> io::Result<Option<T>> {
    match done {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        done => done.map(Some),
    }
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
        // Somebody else can delete any of them meanwhile.
        let inside = if_there(enter_or_unlink(parent, &name))?.flatten();
        let Some(inside) = inside else { continue };
        if depth == MAX_DEPTH {
            all &= if_there(move_up(parent, &name, top, moved))?.is_none();
            continue;
        }
        all &= delete_inside(&inside, top, depth + 1, moved)?;
        if_there(unlinkat(parent, &name, AtFlags::REMOVEDIR).map_err(Into::into))?;
    }
    Ok(all)
}

/// Opens `name` if it is a directory, and otherwise deletes it.
fn enter_or_unlink(parent: BorrowedFd<'_>, name: &CStr) -> io::Result<Option<Dir>> {
    let found = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(found.st_mode) == FileType::Directory {
        return enter(parent, name).map(Some);
    }
    unlinkat(parent, name, AtFlags::empty())?;
    Ok(None)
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
        open_inside(&enter(CWD, path)?, 0, 0)?;
    }
    Ok(())
}

/// `length` is that of the path of `dir`.
fn open_inside(dir: &Dir, depth: usize, length: usize) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(io::Error::other("directories are too deep"));
    }
    let parent = dir.fd()?;
    for name in names(parent)? {
        // With what comes after the name: the next one, or the end.
        let length = length + name.count_bytes() + 1;
        if length > MAX_PATH {
            return Err(io::Error::other("a path is too long"));
        }
        // A program that runs can delete any of them meanwhile.
        let Some(kind) = if_there(open_file(parent, &name))? else {
            continue;
        };
        if kind == FileType::Directory
            && let Some(inside) = if_there(enter(parent, &name))?
        {
            open_inside(&inside, depth + 1, length)?;
        }
    }
    Ok(())
}

/// Gives the owner its rights on `name` if it is a file, and answers what it is.
fn open_file(parent: BorrowedFd<'_>, name: &CStr) -> io::Result<FileType> {
    let found = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let kind = FileType::from_raw_mode(found.st_mode);
    if kind == FileType::RegularFile {
        need(parent, name, found.st_mode, FILE_RIGHTS)?;
    }
    Ok(kind)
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
