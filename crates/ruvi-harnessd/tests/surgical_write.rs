//! The edit tools' writer in a real Zone C: it replaces a worktree file in
//! one rename, keeps its mode, leaves it unchanged when a write stops
//! partway, and a link inside the worktree cannot carry the write outside
//! it, because the kernel confines Zone C's writes. Needs bwrap, so it runs
//! in Linux CI and is skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use ruvi_harness_sandbox::{DEFAULT_CONSOLE_TIMEOUT, RunStop, ZoneLauncher};
use ruvi_harnessd::agent_file_create::FileCreator;
use ruvi_harnessd::agent_surgical_edit::{FileWriter, ZoneCWriter};
use ruvi_harnessd::agent_zone_c::{CommandLeases, CommandSetup, ZoneCCommand};
use ruvi_harnessd::worktrees::AgentGit;

/// Whether Zone C can run here; Linux CI must be able to, so there a
/// missing `bwrap` fails the test instead of skipping it.
fn zone_c_available() -> bool {
    let works = Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|s| s.success());
    if !works {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "bwrap must work in CI"
        );
        println!("skipped surgical_write: bwrap is missing or not permitted");
    }
    works
}

/// Grants every lease.
#[derive(Debug)]
struct NoQuota;

impl CommandLeases for NoQuota {
    fn acquire(&self, _task_id: &str) -> Result<u64, String> {
        Ok(1)
    }
    fn release(&self, _lease_id: u64) {}
}

fn writer(worktree: &Path, git: &AgentGit, console: &Path) -> ZoneCWriter {
    writer_with_path(worktree, git, console, std::env::var_os("PATH"))
}

fn writer_with_path(
    worktree: &Path,
    git: &AgentGit,
    console: &Path,
    path_var: Option<std::ffi::OsString>,
) -> ZoneCWriter {
    ZoneCWriter {
        zone: Arc::new(ZoneCCommand {
            launcher: ZoneLauncher::new(
                PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")),
                path_var.as_deref(),
            ),
            leases: Arc::new(NoQuota),
            task_id: "probe-1".to_owned(),
            worktree: worktree.to_path_buf(),
            git: git.clone(),
            console_dir: console.to_path_buf(),
            canary_env_file: None,
            path_var,
            seq: AtomicU64::new(0),
            stop: RunStop::default(),
        }),
    }
}

/// Stopping the agent refuses its later commands, but an edit under way
/// still takes all its steps, so no temporary file stays in the worktree.
#[test]
fn an_edit_finishes_when_the_agent_is_stopped() {
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    fs::write(wt.join("lib.rs"), "old\n").unwrap();
    let writer = writer(&wt, &git, &console);
    writer.zone.stop.stop();
    writer.write("lib.rs", b"new\n").unwrap();
    assert_eq!(fs::read_to_string(wt.join("lib.rs")).unwrap(), "new\n");

    let setup = CommandSetup {
        program: "true",
        target_dir: None,
        home: None,
        env: &[],
        timeout: DEFAULT_CONSOLE_TIMEOUT,
    };
    let refused = writer.zone.run(&setup, &[]).unwrap_err();
    assert_eq!(refused, "true could not start: the agent was stopped");
}

/// The writer replaces a worktree file with exactly the bytes it is given.
#[test]
fn writes_a_worktree_file() {
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    fs::write(wt.join("lib.rs"), "old\n").unwrap();

    fs::create_dir_all(wt.join("src")).unwrap();
    fs::write(wt.join("src/main.rs"), "old\n").unwrap();

    let writer = writer(&wt, &git, &console);
    writer.write("lib.rs", b"new\n").unwrap();
    writer.write("src/main.rs", b"newer\n").unwrap();

    assert_eq!(fs::read_to_string(wt.join("lib.rs")).unwrap(), "new\n");
    assert_eq!(
        fs::read_to_string(wt.join("src/main.rs")).unwrap(),
        "newer\n"
    );
    let names: Vec<_> = fs::read_dir(wt.join("src"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names, ["main.rs"]);
}

/// A link in the worktree pointing outside it cannot take the write there.
#[test]
fn a_link_out_of_the_worktree_is_not_written_through() {
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    let outside = tmp.path().join("outside.txt");
    fs::write(&outside, "mine\n").unwrap();
    std::os::unix::fs::symlink(&outside, wt.join("link.txt")).unwrap();

    let result = writer(&wt, &git, &console).write("link.txt", b"taken\n");

    assert!(result.is_err());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine\n");
}

/// A write that stops partway (here a `tee` that writes three bytes and
/// fails, as a timeout, a kill or a full disk would) leaves the file as it
/// was and no temporary file behind.
#[test]
fn a_write_that_stops_partway_leaves_the_file_unchanged() {
    use std::os::unix::fs::PermissionsExt;
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    fs::write(wt.join("lib.rs"), "the old text\n").unwrap();
    let fake = tmp.path().join("fakebin");
    fs::create_dir_all(&fake).unwrap();
    let tee = fake.join("tee");
    fs::write(&tee, "#!/bin/sh\nshift\nhead -c 3 > \"$1\"\nexit 1\n").unwrap();
    fs::set_permissions(&tee, fs::Permissions::from_mode(0o755)).unwrap();
    let mut search = vec![fake.canonicalize().unwrap()];
    search.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let path_var = std::env::join_paths(search).unwrap();

    let result = writer_with_path(&wt, &git, &console, Some(path_var)).write("lib.rs", b"new\n");

    assert!(result.is_err());
    assert_eq!(
        fs::read_to_string(wt.join("lib.rs")).unwrap(),
        "the old text\n"
    );
    let names: Vec<_> = fs::read_dir(&wt)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names, ["lib.rs"]);
}

/// The file keeps its permissions, so an executable script stays one.
#[test]
fn a_write_keeps_the_file_mode() {
    use std::os::unix::fs::PermissionsExt;
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    let script = wt.join("run.sh");
    fs::write(&script, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o750)).unwrap();

    writer(&wt, &git, &console)
        .write("run.sh", b"#!/bin/sh\ntrue\n")
        .unwrap();

    let mode = fs::metadata(&script).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o750);
}

/// A new file and its directories are created with exactly the bytes, an
/// ordinary mode and nothing left beside it.
#[test]
fn creates_a_file_and_its_directories() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());

    writer(&wt, &git, &console)
        .create("src/deep/new.rs", b"new\n")
        .unwrap();

    let new = wt.join("src/deep/new.rs");
    assert_eq!(fs::read_to_string(&new).unwrap(), "new\n");
    let meta = fs::metadata(&new).unwrap();
    assert_eq!(meta.nlink(), 1);
    assert_eq!(meta.permissions().mode() & 0o711, 0o600);
    assert_eq!(fs::read_dir(new.parent().unwrap()).unwrap().count(), 1);
}

/// A name that is taken, even by a link that leads nowhere, is left as it
/// was, and so is everything outside the worktree.
#[test]
fn a_taken_name_is_never_overwritten() {
    if !zone_c_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (wt, git, console) = dirs(tmp.path());
    let outside = tmp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(wt.join("lib.rs"), "mine\n").unwrap();
    fs::create_dir(wt.join("dir")).unwrap();
    std::os::unix::fs::symlink(outside.join("new"), wt.join("dangling")).unwrap();
    std::os::unix::fs::symlink(&outside, wt.join("out")).unwrap();

    let writer = writer(&wt, &git, &console);
    for path in ["lib.rs", "dir", "dangling", "out/new"] {
        assert!(writer.create(path, b"taken\n").is_err(), "{path}");
    }

    assert_eq!(fs::read_to_string(wt.join("lib.rs")).unwrap(), "mine\n");
    assert_eq!(fs::read_dir(wt.join("dir")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&wt).unwrap().count(), 4);
}

fn dirs(root: &Path) -> (PathBuf, AgentGit, PathBuf) {
    let wt = root.join("wt");
    let console = root.join("console");
    let git = AgentGit::new(root.join("git"));
    for dir in [&wt, git.zone().dir, &console] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(git.zone().link, "").unwrap();
    (
        wt.canonicalize().unwrap(),
        git,
        console.canonicalize().unwrap(),
    )
}
