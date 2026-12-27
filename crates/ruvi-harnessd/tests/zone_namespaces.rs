//! No zone lets its program create a user namespace, with the real daemon as
//! the trampoline: agents (Zone A), console commands (Zone C) and helpers.
#![cfg(target_os = "linux")]

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::{
    Bubblewrap, DEFAULT_CONSOLE_TIMEOUT, DEFAULT_PROXY_SOCKET_NAME, HelperSpec, LOADER_DIRS,
    ResourceLimits, SYSTEM_EXEC_DIRS, SYSTEM_READ_DIRS, SandboxPolicy, ZoneASpec, ZoneCSpec,
    ZoneGit, ZoneLauncher, helper_bwrap_args,
};

const DAEMON: &str = env!("CARGO_BIN_EXE_ruvi-harnessd");
/// Reports whether a new user namespace was allowed. The program itself must
/// run, or a broken zone would look like a safe one.
const PROBE: &str = "unshare --version >/dev/null || exit 9; \
    if unshare --user true 2>/dev/null; then echo allowed; else echo refused; fi";

/// Linux CI must be able to run these tests; elsewhere they are skipped when
/// `bwrap` is missing or not permitted.
fn bwrap_works() -> bool {
    let works = std::process::Command::new("bwrap")
        .args(["--unshare-all", "--ro-bind", "/", "/", "true"])
        .status()
        .is_ok_and(|status| status.success());
    let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(works || !in_ci, "bwrap must work in CI");
    works
}

struct Dirs {
    _tmp: tempfile::TempDir,
    worktree: PathBuf,
    git: PathBuf,
    tmp: PathBuf,
    proxy: PathBuf,
}

fn dirs() -> Dirs {
    let tmp = tempfile::tempdir().unwrap();
    let [worktree, git, own_tmp, proxy] = ["worktree", "git", "tmp", "proxy"].map(|name| {
        let dir = tmp.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        dir
    });
    Dirs {
        _tmp: tmp,
        worktree,
        git,
        tmp: own_tmp,
        proxy,
    }
}

fn probe_args() -> [OsString; 2] {
    ["-c", PROBE].map(OsString::from)
}

#[test]
fn console_commands_cannot_create_user_namespaces() {
    if !bwrap_works() {
        return;
    }
    let dirs = dirs();
    let path_var = std::env::var_os("PATH");
    let launcher = ZoneLauncher::new(PathBuf::from(DAEMON), path_var.as_deref());
    let spec = ZoneCSpec {
        worktree: &dirs.worktree,
        git: ZoneGit {
            dir: &dirs.git,
            link: Path::new("/dev/null"),
        },
        tmp_dir: &dirs.tmp,
        cargo_target_dir: None,
        canary_env_file: None,
        path_var: path_var.as_deref(),
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
    };
    let outcome = launcher
        .run_zone_c(&spec, OsStr::new("sh"), &probe_args())
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&outcome.stdout),
        "refused\n",
        "{}",
        String::from_utf8_lossy(&outcome.stderr)
    );
}

#[test]
fn agents_cannot_create_user_namespaces() {
    if !bwrap_works() {
        return;
    }
    let dirs = dirs();
    let path_var = std::env::var_os("PATH");
    let launcher = ZoneLauncher::new(PathBuf::from(DAEMON), path_var.as_deref());
    // The trampoline connects to it before it starts the agent.
    let _proxy =
        std::os::unix::net::UnixListener::bind(dirs.proxy.join(DEFAULT_PROXY_SOCKET_NAME)).unwrap();
    let spec = ZoneASpec {
        worktree: &dirs.worktree,
        git: ZoneGit {
            dir: &dirs.git,
            link: Path::new("/dev/null"),
        },
        tmp_dir: &dirs.tmp,
        proxy_socket_dir: &dirs.proxy,
        mcp_socket_dir: None,
        callback_dir: None,
        path_var: path_var.as_deref(),
        home: None,
        limits: ResourceLimits::console_defaults(),
        extra_env: &[],
        tool_paths: &[],
        read_only_files: &[],
        writable_dirs: &[],
        shimmed_programs: &[],
        hidden_dirs: &[],
        canary_env_file: None,
    };
    let (mut command, _guard) = launcher
        .zone_a_command(&spec, OsStr::new("sh"), &probe_args())
        .unwrap();
    let output = command.output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "refused\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn helpers_cannot_create_user_namespaces() {
    if !bwrap_works() {
        return;
    }
    let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
    let mut execute = paths(SYSTEM_EXEC_DIRS);
    execute.extend(paths(LOADER_DIRS));
    let policy = SandboxPolicy {
        read: paths(SYSTEM_READ_DIRS),
        write: vec![PathBuf::from("/dev/null")],
        execute,
        ..SandboxPolicy::default()
    };
    let spec = HelperSpec {
        policy: &policy,
        working_dir: Path::new("/"),
        env: &[("PATH", "/usr/bin:/bin")],
    };
    let args = helper_bwrap_args(
        Path::new(DAEMON),
        &spec,
        OsStr::new("/bin/sh"),
        &probe_args(),
    );
    let bubblewrap = Bubblewrap::find(std::env::var_os("PATH").as_deref()).unwrap();
    let output = bubblewrap.command().args(args).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "refused\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
