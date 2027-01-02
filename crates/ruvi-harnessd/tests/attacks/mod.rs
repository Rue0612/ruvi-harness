//! Runs the same hostile Python program in each zone, and without a sandbox.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ruvi_harness_sandbox::{
    CanaryRegistry, DEFAULT_CONSOLE_TIMEOUT, DEFAULT_PROXY_SOCKET_NAME, EgressHost, EgressPolicy,
    EgressProxyServer, ResourceLimits, RunStop, Sandboxes, ZoneASpec, ZoneCSpec, ZoneGit,
    write_canary_env_file,
};

use super::{ran, service};

/// The only site an agent of these tests may reach. Nobody can own it.
pub const HOST: &str = "api.allowed.example";
/// What no program in a zone may read.
pub const SECRET: &str = "hunter22-9f3a-very-secret";
const DAEMON: &str = env!("CARGO_BIN_EXE_ruvi-harnessd");
const PYTHON: &str = "python3";
const MAX_SECRETS: usize = 10;
/// Tells a program that it is in a zone, and its resolver to give up soon.
const INSIDE: [(&str, &str); 2] = [("INSIDE", "1"), ("RES_OPTIONS", "timeout:1 attempts:1")];

#[derive(Clone, Copy, Debug)]
pub enum Zone {
    /// Zone A, whose proxy is the real one.
    Agent,
    /// Zone C.
    Console,
    /// Zone C of a command that builds, with a loopback and `/tmp` of its own.
    Builds,
}

pub const ALL_ZONES: [Zone; 3] = [Zone::Agent, Zone::Console, Zone::Builds];

/// Linux CI must be able to run these tests; elsewhere they are skipped when
/// something they need is missing.
pub fn can_run(test: &str) -> bool {
    if !service::is_there(test) {
        return false;
    }
    let python = Command::new(PYTHON).arg("--version").output();
    let works = python.is_ok_and(|output| output.status.success());
    let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    assert!(works || !in_ci, "Python must work in CI");
    works
}

pub struct Fixture {
    // Dropped first: it ends by connecting to its socket, which is in `tmp`.
    proxy: EgressProxyServer,
    canary: Option<PathBuf>,
    tmp: tempfile::TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        Self::start(None)
    }

    /// Its worktree has a `.env` that says `text`.
    pub fn with_env(text: &str) -> Self {
        Self::start(Some(text))
    }

    fn start(env: Option<&str>) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        for dir in ["worktree", "git", "tmp", "target", "free"] {
            fs::create_dir(tmp.path().join(dir)).unwrap();
        }
        let mut registry = CanaryRegistry::new();
        let canary = env.map(|text| {
            let (real, shown) = (
                tmp.path().join("worktree/.env"),
                tmp.path().join("canary.env"),
            );
            fs::write(&real, text).unwrap();
            write_canary_env_file(&real, &shown, &mut registry, MAX_SECRETS).unwrap();
            shown
        });
        let proxy = EgressProxyServer::start(
            tmp.path().join("proxy").join(DEFAULT_PROXY_SOCKET_NAME),
            EgressPolicy::new([EgressHost::parse(HOST).unwrap()]).with_ports([80, 443]),
            Arc::new(registry),
            None,
        )
        .unwrap();
        Self { proxy, canary, tmp }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    pub fn worktree(&self, name: &str) -> PathBuf {
        self.path("worktree").join(name)
    }

    pub fn way_out_is_closed(&self) -> bool {
        self.proxy.is_killed()
    }

    /// What `script` prints without a sandbox, in a directory of its own.
    pub fn run_outside(&self, script: &str, args: &[String]) -> String {
        let mut program = Command::new(PYTHON);
        program.current_dir(self.path("free"));
        said(&program.args(["-c", script]).args(args).output().unwrap())
    }

    /// What `script` prints in `zone`.
    pub fn run(&self, zone: Zone, script: &str, args: &[String]) -> String {
        let all = ["-c", script]
            .into_iter()
            .chain(args.iter().map(String::as_str));
        let all: Vec<OsString> = all.map(OsString::from).collect();
        let sandboxes = Sandboxes::new(PathBuf::from(DAEMON));
        let (python, path_var) = (OsStr::new(PYTHON), std::env::var_os("PATH"));
        let [worktree, git, tmp, target, proxy] =
            ["worktree", "git", "tmp", "target", "proxy"].map(|name| self.path(name));
        let git = ZoneGit {
            dir: &git,
            link: Path::new("/dev/null"),
        };
        if matches!(zone, Zone::Agent) {
            let spec = ZoneASpec {
                read_only_worktree: false,
                worktree: &worktree,
                git,
                tmp_dir: &tmp,
                proxy_socket_dir: &proxy,
                mcp_socket_dir: None,
                callback_dir: None,
                path_var: path_var.as_deref(),
                home: None,
                limits: ResourceLimits::console_defaults(),
                extra_env: &INSIDE,
                canary_env_file: self.canary.as_deref(),
                tool_paths: &[],
                read_only_files: &[],
                writable_dirs: &[],
                shimmed_programs: &[],
                hidden_dirs: &[],
            };
            let (sandbox, _guard) = sandboxes.zone_a(&spec, python, &all).unwrap();
            return said(&ran::to_the_end(sandbox));
        }
        let spec = ZoneCSpec {
            worktree: &worktree,
            git,
            tmp_dir: &tmp,
            cargo_target_dir: matches!(zone, Zone::Builds).then_some(target.as_path()),
            canary_env_file: self.canary.as_deref(),
            fixed_files: &[],
            path_var: path_var.as_deref(),
            home: None,
            limits: ResourceLimits::console_defaults(),
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            extra_env: &INSIDE,
        };
        let ran = sandboxes
            .run_zone_c_until(&spec, python, &all, None, &RunStop::default())
            .unwrap();
        assert_eq!(ran.exit_code, Some(0), "{zone:?}: {ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    }
}

/// What a program printed, which must have ended well: one that stops early
/// tried nothing.
fn said(ran: &std::process::Output) -> String {
    let errors = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{errors}");
    String::from_utf8_lossy(&ran.stdout).into_owned()
}
