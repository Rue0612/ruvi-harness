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
use std::time::Duration;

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
/// How often git runs before what it can't read is an error. A program that
/// runs in the worktree can delete directories while git looks at them.
const MOST_TRIES: usize = 10;
/// How deep a deletion goes before it moves directories up. Many agents can end
/// at once, and each deletion has this many directories open.
const DELETE_DEPTH: usize = 16;
/// How often a directory is emptied again because somebody else put something
/// in, and how long to wait for that to end.
const MOST_LATE: usize = 50;
const LATE_PAUSE: Duration = Duration::from_millis(10);
/// How git starts a line about a directory it passes over.
const PASSED_OVER: &str = "could not open directory";
/// The longest path the system takes, in bytes, with the zero at its end.
const MAX_PATH: usize = 4096;
const WARNING: &str = "warning: ";
/// How git starts a line about a file of rules it does without: in the
/// worktree, one that is a link, which it never follows.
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

/// Answers what `run` printed, and runs it again when git could not read all
/// files at `root`. `run` answers what git printed and what it said.
pub(super) fn reading_all(
    root: &Path,
    run: impl Fn() -> Result<(Vec<u8>, String), WorktreeError>,
) -> Result<Vec<u8>, WorktreeError> {
    let mut tries = 0;
    let mut seen = false;
    loop {
        tries += 1;
        let unread = match run() {
            Ok((printed, said)) => match unread(&said, seen) {
                None => return Ok(printed),
                Some(line) => {
                    io::Error::other(format!("git could not read all files: {line}")).into()
                }
            },
            Err(err @ WorktreeError::Git(GitError::Refused(_) | GitError::Late { .. })) => {
                return Err(err);
            }
            Err(err) => err,
        };
        if tries == MOST_TRIES {
            return Err(unread);
        }
        // It can fail for what git ignores, such as another user's files. Then
        // git still has to read all it needs.
        seen = open(root).is_ok();
    }
}

/// The first line of what git `said` about something it could not read. What it
/// says holds names the agent chose. One with an end of line in it could look
/// like other lines, so little is excused before all names were `seen`.
fn unread(said: &str, seen: bool) -> Option<&str> {
    let ends = |line: &str, error: Errno| {
        line.strip_suffix(&*text_of(error.raw_os_error()))
            .is_some_and(|rest| rest.ends_with("': "))
    };
    let is_link = |line: &str| line.starts_with(NO_RULES) && ends(line, Errno::LOOP);
    // A program that runs there deleted it meanwhile.
    let is_gone = |line: &str| {
        let rest = line.strip_prefix(WARNING);
        rest.is_some_and(|rest| rest.starts_with(PASSED_OVER)) && ends(line, Errno::NOENT)
    };
    if said
        .lines()
        .all(|line| is_link(line) || seen && is_gone(line))
    {
        return None;
    }
    errors(said).find(|line| !seen || line.contains(PASSED_OVER) || !line.starts_with(NO_RULES))
}

/// The system's text of the error `number`.
fn text_of(number: i32) -> String {
    let mut text = io::Error::from_raw_os_error(number).to_string();
    text.truncate(text.find(ERROR_NUMBER).unwrap_or(text.len()));
    text
}

/// The lines of what git `said` that are about an error of the system. Git
/// goes on after one, and leaves out what it could not read.
pub(super) fn errors(said: &str) -> impl Iterator<Item = &str> {
    said.lines().filter(|line| {
        let is_error = |number| {
            line.strip_suffix(&*text_of(number))
                .is_some_and(|rest| rest.ends_with(": "))
        };
        line.contains(PASSED_OVER) || line.starts_with(NO_RULES) || (1..=LAST_ERROR).any(is_error)
    })
}

/// Deletes `path` and what is in it, if it is there. A link is not followed,
/// also when a program that still runs puts it there meanwhile.
pub(crate) fn delete(path: &Path) -> io::Result<()> {
    let Some(found) = if_there(fs::symlink_metadata(path))? else {
        return Ok(());
    };
    if !found.is_dir() {
        return fs::remove_file(path);
    }
    // Not `fs::remove_dir_all`: it keeps a file open and calls itself again for
    // each directory inside another, and an agent can make any number.
    let Some(top) = if_there(enter(CWD, path))? else {
        return Ok(());
    };
    let top = top.fd()?;
    let mut deletion = Deletion {
        top,
        moved: 0,
        late: false,
    };
    // Each turn deletes what the one before moved up.
    let mut late = 0;
    loop {
        deletion.late = false;
        if deletion.of_all_in(top, 0)? {
            match if_there(fs::remove_dir(path)) {
                Err(err) if err.kind() == ErrorKind::DirectoryNotEmpty => deletion.late = true,
                done => return done.map(drop),
            }
        }
        if deletion.late {
            late += 1;
            if late > MOST_LATE {
                return Err(ErrorKind::DirectoryNotEmpty.into());
            }
            std::thread::sleep(LATE_PAUSE);
        }
    }
}

/// `None` when what `done` was about is not there.
fn if_there<T>(done: io::Result<T>) -> io::Result<Option<T>> {
    match done {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        done => done.map(Some),
    }
}

/// How the deletion of the directory `top` goes.
struct Deletion<'a> {
    top: BorrowedFd<'a>,
    /// How many directories moved up to `top`.
    moved: usize,
    /// Whether something changed meanwhile: another one that deletes it moved
    /// something up, or a program that is about to end still wrote there.
    late: bool,
}

impl Deletion<'_> {
    /// Deletes all that is in `parent`. What is too deep is moved up to the
    /// top: then it answers `false`, as for what came late, since that is
    /// still there.
    fn of_all_in(&mut self, parent: BorrowedFd<'_>, depth: usize) -> io::Result<bool> {
        let mut all = true;
        for name in names(parent)? {
            // Somebody else can delete any of them meanwhile, or put another
            // kind of file in its place.
            let inside = match if_there(enter_or_unlink(parent, &name)) {
                Err(err) if is_replaced(&err) => {
                    (all, self.late) = (false, true);
                    continue;
                }
                inside => inside?.flatten(),
            };
            let Some(inside) = inside else { continue };
            if depth == DELETE_DEPTH {
                all &= if_there(move_up(parent, &name, self.top, &mut self.moved))?.is_none();
                continue;
            }
            all &= self.of_all_in(inside.fd()?, depth + 1)?;
            match unlinkat(parent, &name, AtFlags::REMOVEDIR) {
                Err(Errno::NOTEMPTY | Errno::EXIST | Errno::NOTDIR) => {
                    (all, self.late) = (false, true);
                }
                done => {
                    if_there(done.map_err(Into::into))?;
                }
            }
        }
        Ok(all)
    }
}

/// Whether something is no longer of the kind it was a moment ago.
fn is_replaced(err: &io::Error) -> bool {
    let kinds = [ErrorKind::NotADirectory, ErrorKind::IsADirectory];
    kinds.contains(&err.kind())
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
        open_inside(&enter(CWD, path)?, 0, 0).map_err(|err| {
            let text = format!("cannot read all files in `{}`: {err}", path.display());
            io::Error::new(err.kind(), text)
        })?;
    }
    Ok(())
}

/// Opens all it can in `dir`, and answers the first error. `length` is that of
/// the path of `dir`.
fn open_inside(dir: &Dir, depth: usize, length: usize) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(io::Error::other("directories are too deep"));
    }
    let parent = dir.fd()?;
    let mut all = Ok(());
    for name in names(parent)? {
        let done = open_named(parent, &name, depth, length);
        all = all.and(done);
    }
    all
}

fn open_named(parent: BorrowedFd<'_>, name: &CStr, depth: usize, length: usize) -> io::Result<()> {
    if name.to_bytes().contains(&b'\n') {
        return Err(io::Error::other("a name has an end of line in it"));
    }
    // With what comes after the name: the next one, or the end.
    let length = length + name.count_bytes() + 1;
    if length > MAX_PATH {
        return Err(io::Error::other("a path is too long"));
    }
    // A program that runs can delete any of them meanwhile.
    if if_there(open_file(parent, name))? == Some(FileType::Directory)
        && let Some(inside) = if_there(enter(parent, name))?
    {
        open_inside(&inside, depth + 1, length)?;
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
