//! The system calls a zone refuses, with the real daemon as the trampoline.
//! A Python program inside the zone makes each call and reports the error.
#![cfg(target_os = "linux")]

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use ruvi_harness_sandbox::{
    DEFAULT_CONSOLE_TIMEOUT, DEFAULT_PROXY_SOCKET_NAME, ResourceLimits, ZoneASpec, ZoneCSpec,
    ZoneGit, ZoneLauncher,
};

const DAEMON: &str = env!("CARGO_BIN_EXE_ruvi-harnessd");
const PYTHON: &str = "python3";
/// `call(name, number, args...)` prints the error of a raw system call.
/// Arguments are harmless ones that an open system call answers with success
/// or with another error.
const PRELUDE: &str = r#"
import ctypes, errno, socket, subprocess, threading
libc = ctypes.CDLL(None, use_errno=True)
def name(e): return errno.errorcode.get(e, str(e)) if e else "ok"
def call(label, number, *args):
    ctypes.set_errno(0)
    done = libc.syscall(ctypes.c_long(number), *[ctypes.c_long(a) for a in args])
    print(label, name(ctypes.get_errno()) if done == -1 else "ok")
def attempt(label, action):
    try:
        action()
        print(label, "ok")
    except OSError as e:
        print(label, name(e.errno))
"#;

/// Linux CI must be able to run these tests; elsewhere they are skipped when
/// something they need is missing.
fn can_run() -> bool {
    let works = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .output()
            .is_ok_and(|output| output.status.success())
    };
    let ready = works("bwrap", &["--unshare-all", "--ro-bind", "/", "/", "true"])
        && works(PYTHON, &["-c", "import ctypes"]);
    let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(ready || !in_ci, "bwrap and Python must work in CI");
    ready
}

#[derive(Clone, Copy, Debug)]
enum Zone {
    Agent,
    Console,
}

/// The lines `script` prints in `zone`.
fn run_in(zone: Zone, script: &str) -> Vec<String> {
    let tmp = tempfile::tempdir().unwrap();
    let [worktree, git, own_tmp, proxy] = ["worktree", "git", "tmp", "proxy"].map(|name| {
        let dir = tmp.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        dir
    });
    let path_var = std::env::var_os("PATH");
    let launcher = ZoneLauncher::new(PathBuf::from(DAEMON), path_var.as_deref());
    let args = [OsString::from("-c"), format!("{PRELUDE}{script}").into()];
    let (stdout, stderr) = match zone {
        Zone::Console => {
            let spec = ZoneCSpec {
                worktree: &worktree,
                git: ZoneGit {
                    dir: &git,
                    link: Path::new("/dev/null"),
                },
                tmp_dir: &own_tmp,
                cargo_target_dir: None,
                canary_env_file: None,
                path_var: path_var.as_deref(),
                home: None,
                limits: ResourceLimits::console_defaults(),
                timeout: DEFAULT_CONSOLE_TIMEOUT,
                extra_env: &[],
            };
            let outcome = launcher
                .run_zone_c(&spec, OsStr::new(PYTHON), &args)
                .unwrap();
            (outcome.stdout, outcome.stderr)
        }
        Zone::Agent => {
            // The trampoline connects to it before it starts the agent.
            let _proxy =
                std::os::unix::net::UnixListener::bind(proxy.join(DEFAULT_PROXY_SOCKET_NAME))
                    .unwrap();
            let spec = ZoneASpec {
                worktree: &worktree,
                git: ZoneGit {
                    dir: &git,
                    link: Path::new("/dev/null"),
                },
                tmp_dir: &own_tmp,
                proxy_socket_dir: &proxy,
                mcp_socket_dir: None,
                callback_dir: None,
                path_var: path_var.as_deref(),
                home: None,
                limits: ResourceLimits::console_defaults(),
                extra_env: &[],
                canary_env_file: None,
                tool_paths: &[],
                read_only_files: &[],
                writable_dirs: &[],
                shimmed_programs: &[],
                hidden_dirs: &[],
            };
            let (mut command, _guard) = launcher
                .zone_a_command(&spec, OsStr::new(PYTHON), &args)
                .unwrap();
            let output = command.output().unwrap();
            (output.stdout, output.stderr)
        }
    };
    let lines: Vec<String> = String::from_utf8_lossy(&stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    assert!(
        !lines.is_empty(),
        "{zone:?}: {}",
        String::from_utf8_lossy(&stderr)
    );
    lines
}

/// `call` lines of the script for `(name, number, arguments)`.
fn calls(list: &[(&str, libc::c_long, &str)]) -> String {
    list.iter()
        .map(|(name, number, args)| format!("call('{name}', {number}, {args})"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn expect_all(script: &str, error: &str, count: usize) {
    for zone in [Zone::Agent, Zone::Console] {
        let lines = run_in(zone, script);
        assert_eq!(lines.len(), count, "{zone:?}: {lines:?}");
        for line in &lines {
            assert!(line.ends_with(&format!(" {error}")), "{zone:?}: {lines:#?}");
        }
    }
}

#[test]
fn rarely_used_kernel_features_look_absent() {
    if !can_run() {
        return;
    }
    let list = [
        ("io_uring_setup", libc::SYS_io_uring_setup, "1, 0"),
        ("io_uring_enter", libc::SYS_io_uring_enter, "-1, 0, 0, 0, 0"),
        (
            "io_uring_register",
            libc::SYS_io_uring_register,
            "-1, 0, 0, 0",
        ),
        ("keyctl", libc::SYS_keyctl, "0, -3, 0"),
        ("add_key", libc::SYS_add_key, "0, 0, 0, 0, 0"),
        ("request_key", libc::SYS_request_key, "0, 0, 0, 0"),
        (
            "perf_event_open",
            libc::SYS_perf_event_open,
            "0, 0, -1, -1, 0",
        ),
        ("userfaultfd", libc::SYS_userfaultfd, "1"),
        ("bpf", libc::SYS_bpf, "0, 0, 0"),
        ("clone3", libc::SYS_clone3, "0, 0"),
    ];
    expect_all(&calls(&list), "ENOSYS", list.len());
}

#[test]
fn namespaces_and_mounts_are_refused() {
    if !can_run() {
        return;
    }
    let new_user = libc::CLONE_NEWUSER.to_string();
    let clone_args = format!("{new_user} | {}, 0, 0, 0, 0", libc::SIGCHLD);
    let list = [
        ("unshare", libc::SYS_unshare, new_user.as_str()),
        ("clone", libc::SYS_clone, clone_args.as_str()),
        ("setns", libc::SYS_setns, "-1, 0"),
        ("mount", libc::SYS_mount, "0, 0, 0, 0, 0"),
        ("umount2", libc::SYS_umount2, "0, 0"),
        ("pivot_root", libc::SYS_pivot_root, "0, 0"),
        ("open_tree", libc::SYS_open_tree, "-1, 0, 0"),
        ("move_mount", libc::SYS_move_mount, "-1, 0, -1, 0, 0"),
        ("fsopen", libc::SYS_fsopen, "0, 0"),
        ("fsconfig", libc::SYS_fsconfig, "-1, 0, 0, 0, 0"),
        ("fsmount", libc::SYS_fsmount, "-1, 0, 0"),
        ("fspick", libc::SYS_fspick, "-1, 0, 0"),
        ("mount_setattr", libc::SYS_mount_setattr, "-1, 0, 0, 0, 0"),
    ];
    expect_all(&calls(&list), "EPERM", list.len());
}

#[test]
fn only_common_socket_families_exist() {
    if !can_run() {
        return;
    }
    let families = [
        libc::AF_ALG,
        libc::AF_VSOCK,
        libc::AF_RXRPC,
        libc::AF_PACKET,
        libc::AF_KEY,
        libc::AF_BLUETOOTH,
        libc::AF_TIPC,
    ];
    let script = families
        .map(|family| {
            let (call, kind) = (libc::SYS_socket, libc::SOCK_SEQPACKET);
            format!("call('socket {family}', {call}, {family}, {kind}, 0)")
        })
        .join("\n");
    expect_all(&script, "EAFNOSUPPORT", families.len());
}

#[test]
fn kernel_tls_cannot_be_turned_on() {
    if !can_run() {
        return;
    }
    let script = format!(
        "s = socket.socket()\n\
         attempt('ulp', lambda: s.setsockopt({}, {}, b'tls'))\n",
        libc::IPPROTO_TCP,
        libc::TCP_ULP
    );
    expect_all(&script, "EPERM", 1);
}

/// What ordinary programs need still works.
#[test]
fn ordinary_programs_still_work() {
    if !can_run() {
        return;
    }
    let script = format!(
        "for family in (socket.AF_UNIX, socket.AF_INET):\n\
         \x20   attempt('socket', lambda: socket.socket(family).close())\n\
         attempt('netlink', lambda: socket.socket(socket.AF_NETLINK, socket.SOCK_RAW).close())\n\
         attempt('pair', lambda: socket.socketpair())\n\
         attempt('nodelay', lambda: socket.socket().setsockopt({}, {}, 1))\n\
         attempt('process', lambda: subprocess.run(['true'], check=True))\n\
         t = threading.Thread(target=lambda: print('thread ok')); t.start(); t.join()\n",
        libc::IPPROTO_TCP,
        libc::TCP_NODELAY
    );
    expect_all(&script, "ok", 7);
}
