//! One run of Git that ends in time (decision `0141`). What a project or an
//! agent left in Git's way can make it wait for ever.

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};

/// How long Git has to remove its locks after it was asked to stop, before it
/// is killed.
const CLEANUP: Duration = Duration::from_secs(5);

/// Where Linux tells of the processes, each in a directory named by its number.
const PROCESSES: &str = "/proc";
/// What it tells of one: its group and its time on the processor, and what it
/// read and wrote.
const TOLD: [&str; 2] = ["stat", "io"];
/// Where the group is, after the name, in the first of those.
const GROUP_FIELD: usize = 2;

/// How long Git may take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Without doing anything.
    pub(crate) still: Duration,
    /// Until its end, whatever it does.
    pub(crate) whole: Duration,
    /// Between two looks at whether it does something.
    pub(crate) look: Duration,
}

/// Far more than 100 000 files take on a slow disk.
pub(crate) const LIMITS: Limits = Limits {
    still: Duration::from_secs(5 * 60),
    whole: Duration::from_secs(60 * 60),
    look: Duration::from_secs(30),
};

/// Why Git was stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Late {
    /// It waited for something that did not come.
    #[error("it did nothing for {} minutes", LIMITS.still.as_secs() / 60)]
    Still,
    /// It worked, without an end.
    #[error("it did not end in {} minutes", LIMITS.whole.as_secs() / 60)]
    Long,
}

/// Runs `command` to its end, with `input` as its standard input when given.
/// One that is late by `limits` is stopped, with all that it started, and is
/// gone when this answers.
pub(crate) fn run(
    command: &mut Command,
    input: Option<&str>,
    limits: Limits,
) -> io::Result<Result<Output, Late>> {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    // A group of its own, to stop what it starts with it.
    let mut child = command
        .process_group(0)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let id = Pid::from_child(&child);
    let (mut feed, mut answer, mut errors) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (done, ended) = mpsc::channel();
    let (late, read) = thread::scope(|scope| {
        let guard = scope.spawn(move || stop_late(id, limits, &ended));
        scope.spawn(move || {
            if let (Some(mut feed), Some(input)) = (feed.take(), input) {
                // A command that stopped early says why on stderr.
                let _ = feed.write_all(input.as_bytes());
            }
        });
        let said = scope.spawn(|| errors.take().map(|mut pipe| pipe.read_to_end(&mut stderr)));
        let read = answer.take().map(|mut pipe| pipe.read_to_end(&mut stdout));
        let said = said.join().ok().flatten();
        wait_for_end(id);
        drop(done);
        (guard.join().ok().flatten(), [read, said])
    });
    let status = child.wait()?;
    // What it did to its end is done, also when it was late.
    if let Some(late) = late.filter(|_| !status.success()) {
        return Ok(Err(late));
    }
    for pipe in read.into_iter().flatten() {
        pipe?;
    }
    Ok(Ok(Output {
        status,
        stdout,
        stderr,
    }))
}

/// Stops the group of the process `id` when it is late, unless `ended` closes
/// before. Answers why. Nobody waits for `id` before `ended` closes, so its
/// number stays its own.
fn stop_late(id: Pid, limits: Limits, ended: &Receiver<()>) -> Option<Late> {
    let late = watch(id, limits, ended)?;
    // It fails only when all of them have ended.
    let _ = kill_process_group(id, Signal::TERM);
    if still_runs(ended, CLEANUP) {
        let _ = kill_process_group(id, Signal::KILL);
    }
    Some(late)
}

/// Waits until the group `id` is late, or none when `ended` closes before.
fn watch(id: Pid, limits: Limits, ended: &Receiver<()>) -> Option<Late> {
    let started = Instant::now();
    let (mut did, mut since) = (None, started);
    while still_runs(ended, limits.look) {
        let now = Instant::now();
        if now - started >= limits.whole {
            return Some(Late::Long);
        }
        let does = activity(id);
        if does.is_none() || does != did {
            (did, since) = (does, now);
        } else if now - since >= limits.still {
            return Some(Late::Still);
        }
    }
    None
}

fn still_runs(ended: &Receiver<()>, wait: Duration) -> bool {
    ended.recv_timeout(wait) == Err(RecvTimeoutError::Timeout)
}

/// What the system tells of the processes of the group `id`. It stays the same
/// only while none of them does anything. None where it tells nothing.
fn activity(id: Pid) -> Option<Vec<String>> {
    let group = id.as_raw_nonzero().to_string();
    let mut told: Vec<_> = fs::read_dir(PROCESSES)
        .ok()?
        .filter_map(|entry| {
            let [stat, io] = TOLD.map(|name| read(&entry.as_ref().ok()?.path(), name));
            let (stat, io) = (stat?, io?);
            // The name can hold anything, but not the last `)`.
            let (_, fields) = stat.rsplit_once(')')?;
            let is_ours = fields.split_whitespace().nth(GROUP_FIELD) == Some(&group);
            is_ours.then(|| stat + &io)
        })
        .collect();
    told.sort_unstable();
    (!told.is_empty()).then_some(told)
}

fn read(process: &Path, name: &str) -> Option<String> {
    fs::read_to_string(process.join(name)).ok()
}

/// Waits until the process `id` has ended, and leaves its status there.
fn wait_for_end(id: Pid) {
    let end = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    while matches!(waitid(WaitId::Pid(id), end), Err(Errno::INTR)) {}
}

#[cfg(test)]
#[path = "git_run_tests.rs"]
mod tests;
