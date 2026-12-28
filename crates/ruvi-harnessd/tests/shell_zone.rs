//! `shell` for real: bash runs in Zone C with the agent's worktree writable
//! and no network, login or `.git` to change, and leaves no process behind.

mod service;
mod zone_c;

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::DEFAULT_CONSOLE_TIMEOUT;
use ruvi_harnessd::agent_shell::ZoneCShell;
use ruvi_harnessd::agent_shell_cargo_zone::ZoneCCargo;
use ruvi_harnessd::agent_zone_c::{CommandConsole, ConsoleRun, answer_with};
use ruvi_harnessd::worktrees::AgentGit;
use zone_c::{Leases, zone};

/// How long the background program of the test would run.
const BACKGROUND_SECS: u64 = 60;
/// Time limit of the command that must hit it.
const SHORT_TIMEOUT: Duration = Duration::from_secs(2);

struct Fixture {
    tmp: tempfile::TempDir,
    leases: Arc<Leases>,
    shell: ZoneCShell,
}

fn fixture(timeout: Duration) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    for dir in ["worktree", "home/.cargo", "home/.cache"] {
        fs::create_dir_all(tmp.path().join(dir)).unwrap();
    }
    fs::write(tmp.path().join("home/.cargo/credentials.toml"), "secret\n").unwrap();
    fs::write(tmp.path().join("home/login.json"), "secret\n").unwrap();
    fs::write(tmp.path().join("home/.cache/kept"), "secret\n").unwrap();
    let leases = Arc::new(Leases::default());
    let agent_dir = tmp.path().join("agent");
    let shell = ZoneCShell(ZoneCCargo {
        zone: zone(
            &tmp.path().join("worktree"),
            &AgentGit::new(tmp.path().join("git")),
            &agent_dir,
            &leases,
        ),
        target_dir: agent_dir.join("target"),
        home: Some(tmp.path().join("home")),
        timeout,
        incremental: false,
    });
    Fixture { tmp, leases, shell }
}

impl Fixture {
    fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    fn run(&self, command: &str) -> ConsoleRun {
        self.shell
            .run(&["-c".to_owned(), command.to_owned()])
            .unwrap()
    }
}

/// Pipes and redirections work and the files land in the worktree; the next
/// command starts at its root again, without the first one's variables.
#[test]
fn a_command_line_changes_the_worktree_and_starts_fresh() {
    if !service::is_there("shell_zone") {
        return;
    }
    let fx = fixture(DEFAULT_CONSOLE_TIMEOUT);
    let run = fx.run("mkdir sub && cd sub && LEFT=over && printf 'b\\na\\n' | sort > out.txt");
    assert_eq!(run.exit_code, Some(0), "{run:?}");
    let written = fs::read_to_string(fx.path("worktree/sub/out.txt")).unwrap();
    assert_eq!(written, "a\nb\n");
    let run = fx.run("echo \"$PWD|$LEFT\"; exit 3");
    let root = fx.path("worktree").display().to_string();
    assert_eq!(run.stdout, format!("{root}|\n"));
    assert_eq!(run.exit_code, Some(3));
    let leases = fx.leases.0.lock().unwrap();
    assert_eq!(leases.len(), 4, "each command returned its lease");
}

/// A command reaches no network, not even this machine's own ports, no file
/// of the user's home and nothing it could change in `.git`.
#[test]
fn a_command_reaches_nothing_else() {
    if !service::is_there("shell_zone") {
        return;
    }
    let fx = fixture(DEFAULT_CONSOLE_TIMEOUT);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let at = |name: &str| fx.path(name).display().to_string();
    let attempts = [
        format!("exec 3<>/dev/tcp/127.0.0.1/{port}"),
        format!("cat '{}'", at("home/login.json")),
        format!("cat '{}'", at("home/.cargo/credentials.toml")),
        format!("cat '{}'", at("home/.cache/kept")),
        format!("touch '{}'", at("home/.cache/planted")),
        format!("touch '{}'", at("git/.git/config")),
        format!("touch '{}'", at("outside")),
    ];
    for attempt in attempts {
        let run = fx.run(&attempt);
        assert_ne!(run.exit_code, Some(0), "{attempt}: {run:?}");
        assert!(!run.stdout.contains("secret"), "{attempt}");
    }
    assert!(!fx.path("git/.git/config").exists());
    assert!(!fx.path("outside").exists());
    assert!(!fx.path("home/.cache/planted").exists());
}

/// Builds are small in any Cargo project, whatever its own profile says, and
/// a file that is still too big is named as the reason.
#[test]
fn builds_are_small_and_the_file_limit_is_told() {
    if !service::is_there("shell_zone") {
        return;
    }
    let fx = fixture(DEFAULT_CONSOLE_TIMEOUT);
    let run = fx.run("echo $CARGO_INCREMENTAL $CARGO_PROFILE_DEV_DEBUG $CARGO_PROFILE_TEST_DEBUG");
    assert_eq!(run.stdout, "0 0 0\n");
    let run = fx.run("head -c 300M /dev/zero > big; test $? = 0");
    let told = answer_with("shell", "", &run).compact;
    assert!(told.contains("limit of 256 MiB"), "{told}\n{run:?}");
}

/// A program left in the background ends with its command, and a command
/// that runs too long is stopped.
#[test]
fn nothing_outlives_the_command() {
    if !service::is_there("shell_zone") {
        return;
    }
    let fx = fixture(DEFAULT_CONSOLE_TIMEOUT);
    let started = Instant::now();
    let run = fx.run(&format!("sleep {BACKGROUND_SECS} & echo done"));
    assert_eq!((run.stdout.as_str(), run.timed_out), ("done\n", false));
    assert!(started.elapsed() < Duration::from_secs(BACKGROUND_SECS));

    let fx = fixture(SHORT_TIMEOUT);
    let run = fx.run(&format!("sleep {BACKGROUND_SECS}"));
    assert!(run.timed_out, "{run:?}");
    assert_eq!(run.exit_code, None);
}

/// A command's cache is an empty directory inside its own `TMPDIR`, which it
/// can write to and which is gone, with what it holds, once the command ends.
#[test]
fn a_command_has_an_empty_cache_that_goes_with_it() {
    if !service::is_there("shell_zone") {
        return;
    }
    let fx = fixture(DEFAULT_CONSOLE_TIMEOUT);
    // What a command of a daemon that died left, under the first number. No
    // other command gets it.
    let left = fx.path("agent/console/cmd-0/cache");
    fs::create_dir_all(&left).unwrap();
    fs::write(left.join("old"), "").unwrap();
    for _ in 0..2 {
        let run = fx.run(
            "test \"$XDG_CACHE_HOME\" = \"$TMPDIR/cache\" && test -z \"$(ls -A \"$XDG_CACHE_HOME\")\" \
             && touch \"$XDG_CACHE_HOME/x\" && echo \"$XDG_CACHE_HOME\"",
        );
        assert_eq!(run.exit_code, Some(0), "{run:?}");
        let cache = PathBuf::from(run.stdout.trim_end());
        assert!(cache.starts_with(fx.path("agent")), "{cache:?}");
        assert!(!cache.exists(), "{cache:?}");
    }
    assert!(left.join("old").exists());
}

/// The cache comes with no new limit: a file takes 256 MiB and a command 300
/// seconds of CPU, as before.
#[test]
fn the_limits_are_the_same() {
    if !service::is_there("shell_zone") {
        return;
    }
    let fx = fixture(DEFAULT_CONSOLE_TIMEOUT);
    let run = fx.run("ulimit -f; ulimit -t");
    assert_eq!(run.stdout, "262144\n300\n", "{run:?}");
}
