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
use ruvi_harness::prompt_context::PromptContext;
use ruvi_harness_sandbox::unix_socket;
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::trusted_config::load_trusted_config;
use ruvi_plugin_sdk::protocol::Level;
use serde_json::Value;

#[cfg(target_os = "linux")]
const PROBE_SOCK_ENV: &str = "RUVI_DAEMON_IPC_PROBE_SOCK";
#[cfg(target_os = "linux")]
const PROBE_FORBIDDEN_ENV: &str = "RUVI_DAEMON_IPC_PROBE_FORBIDDEN";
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
    let run = |sub| {
        run_via_daemon(
            &sub,
            &repo,
            &server.socket_path,
            None,
            PromptContext::default(),
        )
    };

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

#[cfg(target_os = "linux")]
#[test]
fn landlock_probe() {
    let Some(sock) = std::env::var_os(PROBE_SOCK_ENV) else {
        return;
    };
    let forbidden = std::env::var_os(PROBE_FORBIDDEN_ENV).expect("forbidden path");
    let err = std::fs::write(&forbidden, "escape").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

    let client = ruvi_harnessd::client::DaemonClient::new(sock);
    let ping = client
        .call("daemon/ping", &serde_json::Value::Null)
        .expect("confined plugin can still reach daemon.sock inside data_dir");
    assert_eq!(ping["ok"], true);
}

#[cfg(target_os = "linux")]
#[test]
fn confined_landlock_plugin_can_talk_to_daemon_sock_without_network_grant() {
    confined_plugin_talks_to_the_daemon("plugin-data");
    // Longer than a socket's address, as in a long home.
    confined_plugin_talks_to_the_daemon(&"d".repeat(LONGEST_NAME));
}

#[cfg(target_os = "linux")]
fn confined_plugin_talks_to_the_daemon(plugin_data: &str) {
    use ruvi_harness::sandbox::{
        LOADER_DIRS, SANDBOX_EXEC_ARG, SANDBOX_FAILURE_EXIT, SYSTEM_READ_DIRS, SandboxPolicy,
    };

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join(plugin_data).join("ruvi-harness");
    let forbidden = tmp.path().join("outside-forbidden.txt");
    let config_path = tmp.path().join("missing.toml");

    let server = ServerHandle::start(&data, &config_path);
    let exe = std::env::current_exe().unwrap();
    let exe_dir = exe.parent().unwrap().to_path_buf();

    let mut policy = SandboxPolicy {
        read: SYSTEM_READ_DIRS.iter().map(Into::into).collect(),
        write: vec![data.clone()],
        execute: LOADER_DIRS.iter().map(Into::into).collect(),
        network: false,
        proxy_socket: None,
        callback_socket: None,
        limits: ruvi_harness::sandbox::ResourceLimits::default(),
    };
    policy.read.push(exe_dir.clone());
    policy.execute.push(exe_dir);

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ruvi-harness"));
    cmd.arg(SANDBOX_EXEC_ARG)
        .args(policy.to_args())
        .arg(&exe)
        .args(["--exact", "landlock_probe", "--nocapture"])
        .env("LC_ALL", "C")
        .env(PROBE_SOCK_ENV, &server.socket_path)
        .env(PROBE_FORBIDDEN_ENV, &forbidden);
    let out = cmd.output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(SANDBOX_FAILURE_EXIT) && stderr.contains("Landlock is not") {
        eprintln!("skipped: {stderr}");
        return;
    }
    assert!(out.status.success(), "{stderr}\n{out:?}");
    assert!(!forbidden.exists());
}
