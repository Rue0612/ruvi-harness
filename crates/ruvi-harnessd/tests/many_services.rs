//! Several real `ruvi-harnessd` processes at once, one for each project, that
//! share the user's limits (decision `0081`).
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use ruvi_harnessd::client::{ClientError, DaemonClient};
use ruvi_harnessd::shared::SharedDir;
use serde_json::{Value, json};
use tempfile::TempDir;

/// Longest anything here may take on a busy machine.
const LONGEST: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(20);
const SERVICES: usize = 3;
/// Names the shared folder to the test that locks it.
const LOCKS_ENV: &str = "TEST_LOCKS_SHARED_DIR";
const LOCKED_FILE: &str = "locked";
const CONFIG: &str = r#"
[plugin.ruvi-harness.config]
max_global_agents = 2
max_session_tokens = 1000
max_disk_bytes = 1000000

[plugin.ruvi-harness.config.agents.tool]
kind = "driver"
command = ["/bin/true"]
"#;

/// A process that is killed when the test ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_until(what: &str, mut look: impl FnMut() -> bool) {
    let start = Instant::now();
    while !look() {
        assert!(start.elapsed() < LONGEST, "{what}");
        thread::sleep(LOOK_EVERY);
    }
}

/// The plugin's data directory, as Ruvi lays it out.
struct Home(TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        fs::write(home.0.path().join("config.toml"), CONFIG).unwrap();
        home
    }

    fn shared(&self) -> PathBuf {
        self.0.path().join("shared")
    }

    /// Starts the service of `project` as Ruvi does.
    fn start(&self, project: &str) -> Service {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ruvi-harnessd"));
        command
            .env("RUVI_SERVICE_DATA", self.data(project))
            .env("RUVI_SERVICE_SHARED", self.shared())
            .env("RUVI_SERVICE_CONFIG", self.config());
        self.run(command, project)
    }

    /// Starts the same by hand, where the project need not be closed to it as
    /// in a sandbox of Ruvi's.
    fn start_by_hand(&self, project: &str) -> Service {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ruvi-harnessd"));
        command.arg("--data-dir").arg(self.data(project));
        command.arg("--shared-dir").arg(self.shared());
        command.arg("--config").arg(self.config());
        self.run(command, project)
    }

    fn data(&self, project: &str) -> PathBuf {
        self.0.path().join("projects").join(project)
    }

    fn config(&self) -> PathBuf {
        self.0.path().join("config.toml")
    }

    fn run(&self, mut command: Command, project: &str) -> Service {
        let command = command.stdin(Stdio::null()).stderr(Stdio::null()).spawn();
        let service = Service {
            process: Running(command.unwrap()),
            data: self.data(project),
        };
        wait_until("the service never answers", || {
            service.ask("daemon/ping", &json!({})).is_ok()
        });
        service
    }

    /// A process that has the lock of the shared folder.
    fn who_locks(&self) -> Running {
        let process = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "locks_the_shared_folder", "--nocapture"])
            .env(LOCKS_ENV, self.shared())
            .stdout(Stdio::null())
            .spawn();
        let process = Running(process.unwrap());
        let locked = self.shared().join(LOCKED_FILE);
        wait_until("it never locks", || locked.exists());
        fs::remove_file(locked).unwrap();
        process
    }
}

/// Not a test by itself: the other process of [`Home::who_locks`].
#[test]
fn locks_the_shared_folder() {
    let Some(dir) = std::env::var_os(LOCKS_ENV) else {
        return;
    };
    let shared = SharedDir::new(Path::new(&dir));
    let _changing = shared.change().unwrap();
    fs::write(shared.path().join(LOCKED_FILE), "").unwrap();
    thread::sleep(LONGEST);
}

struct Service {
    process: Running,
    data: PathBuf,
}

impl Service {
    fn ask(&self, method: &str, params: &Value) -> Result<Value, ClientError> {
        DaemonClient::new(self.data.join("daemon.sock")).call(method, params)
    }

    fn spend(&self, tokens: u64) {
        let spent = json!({ "tokens": tokens, "costMicros": 0 });
        // Answers with an error once the limit is reached, and still counts.
        let _ = self.ask("quota/record_usage", &spent);
    }

    fn agent(&self) -> Result<Value, ClientError> {
        let agent = json!({ "taskId": "task", "kind": "agent" });
        self.ask("quota/acquire", &agent)
    }

    fn usage(&self) -> Value {
        let status = self.ask("daemon/status", &json!({})).unwrap();
        status["quotaSnapshot"]["usage"].clone()
    }

    fn tokens(&self) -> u64 {
        self.usage()["tokens_used"].as_u64().unwrap()
    }

    /// Ends it as a crash does.
    fn crash(mut self) {
        self.process.0.kill().unwrap();
        self.process.0.wait().unwrap();
    }
}

#[test]
fn what_all_projects_spend_at_once_is_counted_whole() {
    const TURNS: u64 = 20;
    let home = Home::new();
    let services: Vec<Service> = (0..SERVICES).map(|n| home.start(&n.to_string())).collect();
    thread::scope(|scope| {
        for service in &services {
            for _ in 0..2 {
                scope.spawn(|| (0..TURNS).for_each(|_| service.spend(1)));
            }
        }
    });
    let all = u64::try_from(SERVICES).unwrap() * 2 * TURNS;
    for service in &services {
        assert_eq!(service.tokens(), all);
    }
    // The limit is for all of them, and a crash or a restart clears nothing.
    services[0].spend(1000 - all);
    for service in services {
        assert!(service.agent().is_err());
        service.crash();
    }
    let next = home.start("another");
    assert_eq!(next.tokens(), 1000);
    assert!(next.agent().is_err());
}

#[test]
fn a_limit_chosen_in_one_window_counts_in_all() {
    let home = Home::new();
    let (one, other) = (home.start("one"), home.start("other"));
    let limit = json!({ "for": "all", "figure": "tokens", "cap": 10 });
    one.ask("limit/set", &limit).unwrap();
    other.spend(10);
    for service in [&one, &other] {
        let problem = service.agent().unwrap_err().to_string();
        assert!(problem.contains("10"), "{problem}");
    }
}

#[test]
fn a_service_that_crashes_gives_its_places_back() {
    let home = Home::new();
    let (one, other) = (home.start("one"), home.start("other"));
    one.agent().unwrap();
    other.agent().unwrap();
    assert!(one.agent().is_err());
    assert!(other.agent().is_err());
    one.crash();
    assert_eq!(other.usage()["active_agents"], 1);
    other.agent().unwrap();
    assert!(other.agent().is_err());
}

#[test]
fn one_that_dies_with_the_lock_stops_nobody() {
    let home = Home::new();
    let one = home.start("one");
    one.spend(1);
    let mut locks = home.who_locks();
    // It waits for the lock while its holder dies.
    thread::scope(|scope| {
        let spends = scope.spawn(|| one.spend(2));
        thread::sleep(Duration::from_millis(300));
        assert!(!spends.is_finished());
        locks.0.kill().unwrap();
        locks.0.wait().unwrap();
    });
    assert_eq!(home.start("other").tokens(), 3);
    one.agent().unwrap();
}

/// It has the lock and does nothing, as a process that was stopped. Then
/// nothing new starts, and nothing that was spent is forgotten.
#[test]
fn one_that_keeps_the_lock_lets_nobody_past_the_limit() {
    let home = Home::new();
    let (one, other) = (home.start("one"), home.start("other"));
    let locks = home.who_locks();
    one.spend(1000);
    assert_eq!(one.tokens(), 1000);
    assert!(one.agent().is_err());
    let problem = other.agent().unwrap_err().to_string();
    assert!(problem.contains("too long"), "{problem}");
    // What only shows something doesn't wait for it.
    let start = Instant::now();
    for _ in 0..5 {
        for method in ["daemon/ping", "daemon/status", "limit/list"] {
            one.ask(method, &json!({})).unwrap();
        }
    }
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
    drop(locks);
    one.spend(1);
    assert_eq!(other.tokens(), 1001);
}

#[test]
fn the_disk_limit_is_for_all_projects() {
    let home = Home::new();
    let one = home.start("one");
    let files = one.data.join("worktrees");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("build"), vec![1; 2_000_000]).unwrap();
    one.ask("daemon/stop", &json!({})).unwrap();
    let mut one = one;
    one.process.0.wait().unwrap();

    let repo = home.0.path().join("repo");
    let git = |args: &[&str]| {
        let done = Command::new("git").arg("-C").arg(&repo).args(args).output();
        assert!(done.unwrap().status.success(), "{args:?}");
    };
    fs::create_dir(&repo).unwrap();
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "first",
    ]);
    let other = home.start_by_hand("other");
    let start = json!({ "repoPath": repo, "backend": "tool" });
    let problem = other.ask("agent/start", &start).unwrap_err().to_string();
    assert!(problem.contains("other projects"), "{problem}");
    assert!(files.join("build").exists(), "nothing is deleted for it");
}
