use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use super::{LIMITS, Late, Limits, run};

/// Enough for a shell to start.
const SHORT: Limits = Limits {
    still: Duration::from_secs(1),
    whole: Duration::from_secs(60),
    look: Duration::from_millis(100),
};
/// For one that always does something.
const BUSY: Limits = Limits {
    still: Duration::from_secs(60),
    whole: Duration::from_secs(1),
    look: Duration::from_millis(100),
};
/// Longest anything may take to be gone after it was stopped.
const SOON: Duration = Duration::from_secs(20);
/// Between two looks.
const PAUSE: Duration = Duration::from_millis(10);

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

/// Whether the process `id` still runs. One that nobody waited for doesn't.
fn runs(id: &str) -> bool {
    let stat = fs::read_to_string(Path::new("/proc").join(id).join("stat"));
    stat.is_ok_and(|stat| !stat.contains(") Z "))
}

#[test]
fn all_it_writes_and_how_it_ends_is_answered() {
    // More than a pipe holds, both ways.
    let text = "x".repeat(1 << 20);
    let mut script = shell("cat; head -c 200000 /dev/zero >&2; exit 3");
    let output = run(&mut script, Some(&text), LIMITS).unwrap().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, text.as_bytes());
    assert_eq!(output.stderr.len(), 200_000);
    // Without input there is nothing to read.
    let output = run(&mut shell("cat"), None, LIMITS).unwrap().unwrap();
    assert!(output.status.success() && output.stdout.is_empty());
}

#[test]
fn one_that_waits_for_ever_is_stopped() {
    let started = Instant::now();
    assert_eq!(
        run(&mut shell("sleep 60"), None, SHORT).unwrap().err(),
        Some(Late::Still)
    );
    // Also while it doesn't read its input.
    let text = "x".repeat(1 << 20);
    let mut script = shell("sleep 60");
    assert_eq!(
        run(&mut script, Some(&text), SHORT).unwrap().err(),
        Some(Late::Still)
    );
    assert!(started.elapsed() < SOON);
}

/// Why: `git worktree add` starts another git, which would go on writing.
#[test]
fn what_it_started_is_stopped_too() {
    let dir = tempfile::tempdir().unwrap();
    let id = dir.path().join("id");
    let script = format!("sleep 60 & echo $! > '{}'; wait", id.display());
    assert_eq!(
        run(&mut shell(&script), None, SHORT).unwrap().err(),
        Some(Late::Still)
    );
    let id = fs::read_to_string(id).unwrap();
    let limit = Instant::now() + SOON;
    while runs(id.trim()) {
        assert!(Instant::now() < limit, "it still runs");
        thread::sleep(PAUSE);
    }
}

/// Why: a lock that git leaves stops every later git there.
#[test]
fn it_can_remove_its_locks_first() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("lock");
    let script = format!(
        "trap \"rm '{0}'; exit 1\" TERM; touch '{0}'; while :; do sleep 0.01; done",
        lock.display()
    );
    assert_eq!(
        run(&mut shell(&script), None, BUSY).unwrap().err(),
        Some(Late::Long)
    );
    assert!(!lock.exists());
}

#[test]
fn one_that_goes_on_when_asked_to_stop_is_killed() {
    let started = Instant::now();
    let mut stubborn = shell("trap '' TERM; while :; do sleep 0.01; done");
    assert_eq!(
        run(&mut stubborn, None, BUSY).unwrap().err(),
        Some(Late::Long)
    );
    assert!(started.elapsed() < SOON);
}

/// Why: what it did is done, and an error would hide it.
#[test]
fn one_that_ends_well_when_asked_to_stop_counts() {
    let mut script = shell("trap 'echo done; exit 0' TERM; while :; do sleep 0.01; done");
    let output = run(&mut script, None, BUSY).unwrap().unwrap();
    assert_eq!(output.stdout, b"done\n");
}

/// Why: a large project on a slow disk takes long, and is still worked on.
#[test]
fn one_that_does_something_is_not_still() {
    // Nothing but what it started does something: three times as long as one
    // may be still.
    let mut script = shell("(for i in $(seq 30); do sleep 0.1; done; echo done) & wait");
    let output = run(&mut script, None, SHORT).unwrap().unwrap();
    assert_eq!(output.stdout, b"done\n");
}
