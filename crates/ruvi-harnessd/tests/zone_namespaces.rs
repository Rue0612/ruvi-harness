//! No zone lets its program create a user namespace, or look into another
//! process of its sandbox, with the real daemon as the relay: agents
//! (Zone A), console commands (Zone C) and helpers.
#![cfg(target_os = "linux")]

mod ran;
mod service;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use ruvi_harness_sandbox::{
    DEFAULT_CONSOLE_TIMEOUT, DEFAULT_PROXY_SOCKET_NAME, LOADER_DIRS, Network, ResourceLimits,
    RunStop, SYSTEM_EXEC_DIRS, SYSTEM_READ_DIRS, SandboxRequest, Sandboxes, ZoneASpec, ZoneCSpec,
    ZoneGit,
};

const DAEMON: &str = env!("CARGO_BIN_EXE_ruvi-harnessd");
/// Reports whether a new user namespace was allowed. The program itself must
/// run, or a broken zone would look like a safe one.
const CREATES_ONE: &str = "unshare --version >/dev/null || exit 9; \
    if unshare --user true 2>/dev/null; then echo allowed; else echo refused; fi";
/// Reports whether it can read what the first process of its sandbox was
/// started with.
const LOOKS_AT_THE_FIRST: &str = "cat /dev/null && test -d /proc/1 || exit 9; \
    if cat /proc/1/environ >/dev/null 2>&1; then echo allowed; else echo refused; fi";
const PROBES: [&str; 2] = [CREATES_ONE, LOOKS_AT_THE_FIRST];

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

/// What a script wrote to its output and its errors.
type Ran = (Vec<u8>, Vec<u8>);

fn sh(script: &str) -> [OsString; 2] {
    ["-c", script].map(OsString::from)
}

/// Tries the probes with `run`, which runs a script in a zone.
fn assert_refused(run: fn(&[OsString]) -> Ran) {
    if !service::is_there("zone_namespaces") {
        return;
    }
    for probe in PROBES {
        let (stdout, stderr) = run(&sh(probe));
        let stderr = String::from_utf8_lossy(&stderr);
        assert_eq!(
            String::from_utf8_lossy(&stdout),
            "refused\n",
            "{probe}: {stderr}"
        );
    }
}

#[test]
fn console_commands_are_refused() {
    assert_refused(console_command);
}

#[test]
fn agents_are_refused() {
    assert_refused(agent);
}

#[test]
fn helpers_are_refused() {
    assert_refused(helper);
}

fn console_command(args: &[OsString]) -> Ran {
    let dirs = dirs();
    let path_var = std::env::var_os("PATH");
    let sandboxes = Sandboxes::new(PathBuf::from(DAEMON));
    let spec = ZoneCSpec {
        worktree: &dirs.worktree,
        git: ZoneGit {
            dir: &dirs.git,
            link: Path::new("/dev/null"),
        },
        tmp_dir: &dirs.tmp,
        cargo_target_dir: None,
        canary_env_file: None,
        fixed_files: &[],
        path_var: path_var.as_deref(),
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
    };
    let outcome = sandboxes
        .run_zone_c_until(&spec, OsStr::new("sh"), args, None, &RunStop::default())
        .unwrap();
    (outcome.stdout, outcome.stderr)
}

fn agent(args: &[OsString]) -> Ran {
    let dirs = dirs();
    let path_var = std::env::var_os("PATH");
    let sandboxes = Sandboxes::new(PathBuf::from(DAEMON));
    // The relay connects to it before it starts the agent.
    let _proxy =
        std::os::unix::net::UnixListener::bind(dirs.proxy.join(DEFAULT_PROXY_SOCKET_NAME)).unwrap();
    let spec = ZoneASpec {
        read_only_worktree: false,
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
    let (sandbox, _guard) = sandboxes.zone_a(&spec, OsStr::new("sh"), args).unwrap();
    let output = ran::to_the_end(sandbox);
    (output.stdout, output.stderr)
}

fn helper(args: &[OsString]) -> Ran {
    let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
    let mut execute = paths(SYSTEM_EXEC_DIRS);
    execute.extend(paths(LOADER_DIRS));
    let sandboxes = Sandboxes::new(PathBuf::from(DAEMON));
    let output = ran::to_the_end(sandboxes.sandbox(SandboxRequest {
        terminals: false,
        program: "/bin/sh".into(),
        args: args.to_vec(),
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        working_dir: PathBuf::from("/"),
        read: paths(SYSTEM_READ_DIRS),
        write: vec![PathBuf::from("/dev/null")],
        execute,
        mounts: BTreeMap::new(),
        network: Network::None,
        limits: ResourceLimits::default(),
    }));
    (output.stdout, output.stderr)
}
