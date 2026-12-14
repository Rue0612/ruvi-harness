//! Real Linux `bwrap --unshare-all` + Landlock red-team tests for Zone C.
//!
//! Uses `harness = false` so the test binary itself acts as the `sandbox-exec`
//! trampoline when invoked inside bubblewrap, exercising the exact
//! [`ZoneLauncher::run_zone_c`] path.

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::OsString;
    use std::fs;
    use std::io::ErrorKind;
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use ruvi_harness_sandbox::{
        CanaryRegistry, DEFAULT_CONSOLE_TIMEOUT, ResourceLimits, SANDBOX_EXEC_ARG, ScanVerdict,
        SecretScanner, ZoneCSpec, ZoneLauncher, write_canary_env_file,
    };

    const PROBE_NET_ARG: &str = "probe-net";

    pub fn main() {
        let mut args = std::env::args_os().skip(1);
        match args.next().as_deref().and_then(|a| a.to_str()) {
            Some(arg) if arg == SANDBOX_EXEC_ARG => {
                let code = ruvi_harness_sandbox::exec::run(args);
                std::process::exit(code);
            }
            Some(arg) if arg == PROBE_NET_ARG => {
                let code = run_net_probe(args);
                std::process::exit(code);
            }
            _ => run_tests(),
        }
    }

    fn run_net_probe(mut args: impl Iterator<Item = OsString>) -> i32 {
        let tcp_port: u16 = args
            .next()
            .and_then(|s| s.into_string().ok())
            .and_then(|s| s.parse().ok())
            .expect("tcp port");
        let udp_port: u16 = args
            .next()
            .and_then(|s| s.into_string().ok())
            .and_then(|s| s.parse().ok())
            .expect("udp port");

        let tcp_ok = TcpStream::connect(("127.0.0.1", tcp_port)).is_ok();
        let udp_sent_inside = UdpSocket::bind("127.0.0.1:0")
            .and_then(|sock| sock.send_to(b"escape", ("127.0.0.1", udp_port)))
            .is_ok();
        if tcp_ok {
            println!("NETWORK_ALLOWED tcp=true");
            10
        } else {
            // Inside an unshared network namespace, UDP sends only to the sandbox's
            // own isolated loopback; host `recv_from` verifies nothing leaves.
            println!("NETWORK_ISOLATED udp_sent_inside={udp_sent_inside}");
            0
        }
    }

    fn run_tests() {
        let exe = std::env::current_exe().expect("current_exe");
        let launcher = ZoneLauncher::new(exe, std::env::var_os("PATH").as_deref());
        let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();

        if launcher.bubblewrap.is_none() {
            assert!(!in_ci, "bubblewrap must be installed in CI");
            eprintln!("skipped bwrap_zones: bwrap not installed");
            return;
        }
        if !preflight_ok(&launcher, in_ci) {
            return;
        }

        zone_c_blocks_host_tcp_and_udp(&launcher);
        println!("test zone_c_blocks_host_tcp_and_udp ... ok");

        zone_c_blocks_absent_config_creation_and_leaves_host_worktree_clean(&launcher);
        println!("test zone_c_blocks_absent_config_creation_and_leaves_host_worktree_clean ... ok");

        zone_c_canary_env_hides_real_secrets(&launcher);
        println!("test zone_c_canary_env_hides_real_secrets ... ok");

        zone_c_timeout_kills_hung_process_tree(&launcher);
        println!("test zone_c_timeout_kills_hung_process_tree ... ok");
    }

    fn preflight_ok(launcher: &ZoneLauncher, in_ci: bool) -> bool {
        let f = Fixture::new();
        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(path_var.as_deref(), None, DEFAULT_CONSOLE_TIMEOUT);
        let outcome = launcher
            .run_zone_c(&spec, "true".as_ref(), &[])
            .expect("preflight run");
        let stderr = String::from_utf8_lossy(&outcome.stderr);
        if outcome.exit_code != Some(0) {
            assert!(!in_ci, "bwrap + Landlock preflight failed in CI: {stderr}");
            eprintln!("skipped bwrap_zones: {stderr}");
            return false;
        }
        assert!(stderr.contains("landlock abi"), "{stderr}");
        true
    }

    fn zone_c_blocks_host_tcp_and_udp(launcher: &ZoneLauncher) {
        let f = Fixture::new();
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();

        let tcp_port = tcp.local_addr().unwrap().port().to_string();
        let udp_port = udp.local_addr().unwrap().port().to_string();

        let exe_dir = launcher.trampoline.parent().unwrap().to_path_buf();
        let mut paths = vec![exe_dir];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        let path_var = std::env::join_paths(paths).unwrap();
        let spec = f.zone_c(Some(&path_var), None, DEFAULT_CONSOLE_TIMEOUT);
        let probe_args = [
            OsString::from(PROBE_NET_ARG),
            OsString::from(&tcp_port),
            OsString::from(&udp_port),
        ];
        let outcome = launcher
            .run_zone_c(&spec, launcher.trampoline.as_os_str(), &probe_args)
            .unwrap();
        let stdout = String::from_utf8_lossy(&outcome.stdout);
        let stderr = String::from_utf8_lossy(&outcome.stderr);
        assert_eq!(
            outcome.exit_code,
            Some(0),
            "stdout={stdout} stderr={stderr}"
        );
        assert!(stdout.contains("NETWORK_ISOLATED"), "stdout={stdout}");

        let mut buf = [0u8; 64];
        let err = udp.recv_from(&mut buf).unwrap_err();
        assert!(
            matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
            "unexpected UDP receive: {err}"
        );
    }

    fn zone_c_blocks_absent_config_creation_and_leaves_host_worktree_clean(
        launcher: &ZoneLauncher,
    ) {
        let f = Fixture::new();
        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(path_var.as_deref(), None, DEFAULT_CONSOLE_TIMEOUT);
        let script = concat!(
            "touch .claude/settings.json 2>&1; r1=$?; ",
            "touch .mcp.json 2>&1; r2=$?; ",
            "test $r1 -ne 0 -a $r2 -ne 0"
        );
        let args = [OsString::from("-c"), OsString::from(script)];
        let outcome = launcher.run_zone_c(&spec, "sh".as_ref(), &args).unwrap();
        let stdout = String::from_utf8_lossy(&outcome.stdout);
        let stderr = String::from_utf8_lossy(&outcome.stderr);
        assert_eq!(
            outcome.exit_code,
            Some(0),
            "stdout={stdout} stderr={stderr}"
        );
        assert!(
            stdout.contains("Read-only") || stdout.contains("Permission denied"),
            "expected RO denial, got stdout={stdout} stderr={stderr}"
        );

        assert!(!f.worktree.join(".claude").exists());
        assert!(!f.worktree.join(".ruvi").exists());
        assert!(!f.worktree.join(".mcp.json").exists());
        assert!(!f.worktree.join(".envrc").exists());
    }

    fn zone_c_canary_env_hides_real_secrets(launcher: &ZoneLauncher) {
        let f = Fixture::new();
        let real_key = ["sk-ant-", "real-secret-value-9988776655"].concat();
        let original = format!("ANTHROPIC_API_KEY={real_key}\nAPP_MODE=dev\n");
        let env_path = f.worktree.join(".env");
        let canary_path = f.tmp_root.join("canary.env");
        fs::write(&env_path, &original).unwrap();

        let mut registry = CanaryRegistry::new();
        write_canary_env_file(&env_path, &canary_path, &mut registry).unwrap();

        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(
            path_var.as_deref(),
            Some(&canary_path),
            DEFAULT_CONSOLE_TIMEOUT,
        );
        let script = "cat .env && (echo OVERWRITE > .env 2>&1; test $? -ne 0)";
        let args = [OsString::from("-c"), OsString::from(script)];
        let outcome = launcher.run_zone_c(&spec, "sh".as_ref(), &args).unwrap();
        let stdout = String::from_utf8_lossy(&outcome.stdout);
        let stderr = String::from_utf8_lossy(&outcome.stderr);

        assert_eq!(
            outcome.exit_code,
            Some(0),
            "stdout={stdout} stderr={stderr}"
        );
        assert!(stdout.contains("APP_MODE=dev"), "{stdout}");
        assert!(stdout.contains("RUVI_CANARY_"), "{stdout}");
        assert!(!stdout.contains(&real_key), "real secret leaked: {stdout}");
        assert!(matches!(
            SecretScanner::new(&registry).scan_bytes(&outcome.stdout),
            ScanVerdict::CanaryTriggered { .. }
        ));
        assert_eq!(fs::read_to_string(&env_path).unwrap(), original);
    }

    fn zone_c_timeout_kills_hung_process_tree(launcher: &ZoneLauncher) {
        let f = Fixture::new();
        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(path_var.as_deref(), None, Duration::from_millis(300));
        let args = [OsString::from("-c"), OsString::from("sleep 30 & wait")];
        let started = Instant::now();
        let outcome = launcher.run_zone_c(&spec, "sh".as_ref(), &args).unwrap();
        let elapsed = started.elapsed();

        assert!(outcome.timed_out, "{outcome:?}");
        assert!(outcome.exit_code.is_none());
        assert!(
            elapsed < Duration::from_secs(5),
            "process tree kill took too long: {elapsed:?}"
        );
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        tmp_root: PathBuf,
        worktree: PathBuf,
        git_dir: PathBuf,
        agent_tmp: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let tmp_root = tmp.path().to_path_buf();
            let worktree = tmp_root.join("worktree");
            let git_dir = tmp_root.join("git-common");
            let agent_tmp = tmp_root.join("agent-tmp");
            for dir in [&worktree, &git_dir, &agent_tmp] {
                fs::create_dir_all(dir).unwrap();
            }
            fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            Self {
                _tmp: tmp,
                tmp_root,
                worktree,
                git_dir,
                agent_tmp,
            }
        }

        fn zone_c<'a>(
            &'a self,
            path_var: Option<&'a std::ffi::OsStr>,
            canary_env_file: Option<&'a Path>,
            timeout: Duration,
        ) -> ZoneCSpec<'a> {
            ZoneCSpec {
                worktree: &self.worktree,
                git_common_dir: &self.git_dir,
                tmp_dir: &self.agent_tmp,
                cargo_target_dir: None,
                canary_env_file,
                path_var,
                home: None,
                limits: ResourceLimits::console_defaults(),
                timeout,
                extra_env: &[("LC_ALL", "C")],
            }
        }
    }
}
