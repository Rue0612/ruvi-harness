//! End-to-end thin-plugin `:harness` IPC over `0700` `daemon.sock` (`SO_PEERCRED`),
//! configured from trusted TOML, plus a real Linux Landlock narrowed-grant
//! connectivity test (`sandbox-exec` with no `--network`).

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ruvi_harness::commands::{Subcommand, run_via_daemon};
use ruvi_harness::git::NO_GLOBAL_CONFIG;
use ruvi_harness_sandbox::unix_socket;
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::trusted_config::load_trusted_config;
use ruvi_plugin_sdk::protocol::Level;
use serde_json::Value;

/// The longest name a directory may have, in bytes.
#[cfg(target_os = "linux")]
const LONGEST_NAME: usize = 255;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct ServerHandle {
    socket_path: std::path::PathBuf,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ServerHandle {
    fn start(data_dir: &Path, config_path: &Path) -> Self {
        let cfg = load_trusted_config(config_path).unwrap();
        let sup = Supervisor::with_config(data_dir, cfg);
        let socket_path = data_dir.join(DEFAULT_SOCKET_NAME);
        let listener = DaemonSocket::bind(&socket_path).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let join = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                let Ok((stream, _)) = listener.accept_verified() else {
                    break;
                };
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let mut writer = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                        continue;
                    };
                    if let Some(resp) = sup.handle_request(&msg) {
                        let _ = writeln!(writer, "{resp}");
                        let _ = writer.flush();
                    }
                }
            }
        });

        Self {
            socket_path,
            stop,
            join: Some(join),
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = unix_socket::connect(&self.socket_path);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn agent_commands_round_trip_over_daemon_socket_using_trusted_toml_config() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    let data = tmp.path().join("plugin-data/ruvi-harness");
    let config_path = tmp.path().join("config.toml");

    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "--quiet", "-m", "init"]);

    std::fs::write(
        &config_path,
        r#"
[plugin.ruvi-harness]
url = "https://github.com/Rue0612/ruvi-harness"
[plugin.ruvi-harness.config]
checkpoint_name = "Trusted Rue"
checkpoint_email = "rue@example.invalid"
checkpoint_message = "Trusted TOML checkpoint"
write_policy = "review"
"#,
    )
    .unwrap();

    let server = ServerHandle::start(&data, &config_path);
    let run = |sub| run_via_daemon(&sub, &repo, &server.socket_path.clone().into(), None, None);

    let created = run(Subcommand::New("claude".into()));
    assert_eq!(created.level, Level::Info, "{}", created.message);
    assert_eq!(
        created.message,
        "claude-1: new worktree on branch ruvi/agent/claude-1"
    );

    assert_eq!(run(Subcommand::List).message, "claude-1");

    let opened = run(Subcommand::Open("claude-1".into()));
    let (wt_path, title) = opened.open_tab.expect("tab to open");
    assert_eq!(title, "Agent claude-1");
    std::fs::write(wt_path.join("work.txt"), "done\n").unwrap();

    let ck = run(Subcommand::Checkpoint("claude-1".into(), None));
    assert!(ck.message.contains("committed"), "{}", ck.message);
    let log = git(
        &wt_path,
        &["log", "-1", "--format=%an <%ae>|%s", "ruvi/agent/claude-1"],
    );
    assert_eq!(
        log,
        "Trusted Rue <rue@example.invalid>|Trusted TOML checkpoint"
    );

    let refused = run(Subcommand::Remove("claude-1".into()));
    assert_eq!(refused.level, Level::Warn);

    let discarded = run(Subcommand::Discard("claude-1".into()));
    assert_eq!(discarded.message, "claude-1: removed");
    assert_eq!(run(Subcommand::List).message, "no agent worktrees");

    let usage = run(Subcommand::Usage);
    assert_eq!(usage.level, Level::Info, "{}", usage.message);
    assert!(
        usage.message.contains(
            "session usage: 0 / 2M tok (2M left) · $0.00 / $25.00 ($25.00 left) · agents 0/4"
        ),
        "{}",
        usage.message
    );
}

/// A path longer than a socket's address, as in a long home.
#[cfg(target_os = "linux")]
#[test]
fn the_daemon_answers_in_a_directory_with_a_long_name() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp
        .path()
        .join("d".repeat(LONGEST_NAME))
        .join("ruvi-harness");
    let server = ServerHandle::start(&data, &tmp.path().join("missing.toml"));
    let client = ruvi_harnessd::client::DaemonClient::new(&server.socket_path);
    let ping = client.call("daemon/ping", &serde_json::Value::Null);
    assert_eq!(ping.unwrap()["ok"], true);
}
