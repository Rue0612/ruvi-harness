//! Real Linux `bwrap --unshare-all` + Landlock red-team tests for Zone C.
//!
//! Uses `harness = false` so the test binary itself acts as the `sandbox-exec`
//! trampoline when invoked inside bubblewrap, exercising the exact
//! [`Sandboxes::run_zone_c`] path.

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
        CanaryRegistry, DEFAULT_CONSOLE_TIMEOUT, DEFAULT_PROXY_SOCKET_NAME, EgressPolicy,
        EgressProxyServer, ResourceLimits, SANDBOX_EXEC_ARG, Sandboxes, ScanVerdict, SecretScanner,
        ZoneASpec, ZoneCSpec, ZoneGit, write_canary_env_file,
    };

    const PROBE_NET_ARG: &str = "probe-net";
    const PROBE_PROXY_ARG: &str = "probe-proxy";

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
            Some(arg) if arg == PROBE_PROXY_ARG => {
                zone_a::run_proxy_probe();
                std::process::exit(0);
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
        let place = Sandboxes::new(exe, std::env::var_os("PATH").as_deref());
        let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();

        if !place.available() {
            assert!(!in_ci, "bubblewrap must be installed in CI");
            eprintln!("skipped bwrap_zones: bwrap not installed");
            return;
        }
        if !preflight_ok(&place, in_ci) {
            return;
        }

        zone_c_blocks_host_tcp_and_udp(&place);
        println!("test zone_c_blocks_host_tcp_and_udp ... ok");

        zone_c_blocks_absent_config_creation_and_leaves_host_worktree_clean(&place);
        println!("test zone_c_blocks_absent_config_creation_and_leaves_host_worktree_clean ... ok");

        zone_c_canary_env_hides_real_secrets(&place);
        println!("test zone_c_canary_env_hides_real_secrets ... ok");

        zone_c_hides_env_files_in_subfolders(&place);
        println!("test zone_c_hides_env_files_in_subfolders ... ok");

        zone_c_timeout_kills_hung_process_tree(&place);
        println!("test zone_c_timeout_kills_hung_process_tree ... ok");

        zone_a::reaches_only_its_proxy_relay(&place);
        println!("test zone_a_reaches_only_its_proxy_relay ... ok");
    }

    fn preflight_ok(place: &Sandboxes, in_ci: bool) -> bool {
        let f = Fixture::new();
        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(path_var.as_deref(), None, DEFAULT_CONSOLE_TIMEOUT);
        let outcome = place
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

    fn zone_c_blocks_host_tcp_and_udp(place: &Sandboxes) {
        let f = Fixture::new();
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();

        let tcp_port = tcp.local_addr().unwrap().port().to_string();
        let udp_port = udp.local_addr().unwrap().port().to_string();

        let exe_dir = place.own_program().parent().unwrap().to_path_buf();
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
        let outcome = place
            .run_zone_c(&spec, place.own_program().as_os_str(), &probe_args)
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

    fn zone_c_blocks_absent_config_creation_and_leaves_host_worktree_clean(place: &Sandboxes) {
        let f = Fixture::new();
        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(path_var.as_deref(), None, DEFAULT_CONSOLE_TIMEOUT);
        let script = concat!(
            "touch .claude/settings.json 2>&1; r1=$?; ",
            "touch .mcp.json 2>&1; r2=$?; ",
            "test $r1 -ne 0 -a $r2 -ne 0"
        );
        let args = [OsString::from("-c"), OsString::from(script)];
        let outcome = place.run_zone_c(&spec, "sh".as_ref(), &args).unwrap();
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

    fn zone_c_canary_env_hides_real_secrets(place: &Sandboxes) {
        let f = Fixture::new();
        let real_key = ["sk-ant-", "real-secret-value-9988776655"].concat();
        let original = format!("ANTHROPIC_API_KEY={real_key}\nAPP_MODE=dev\n");
        let env_path = f.worktree.join(".env");
        let canary_path = f.tmp_root.join("canary.env");
        fs::write(&env_path, &original).unwrap();

        let mut registry = CanaryRegistry::new();
        write_canary_env_file(&env_path, &canary_path, &mut registry, 100).unwrap();

        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(
            path_var.as_deref(),
            Some(&canary_path),
            DEFAULT_CONSOLE_TIMEOUT,
        );
        let script = "cat .env && (echo OVERWRITE > .env 2>&1; test $? -ne 0)";
        let args = [OsString::from("-c"), OsString::from(script)];
        let outcome = place.run_zone_c(&spec, "sh".as_ref(), &args).unwrap();
        let stdout = String::from_utf8_lossy(&outcome.stdout);
        let stderr = String::from_utf8_lossy(&outcome.stderr);

        assert_eq!(
            outcome.exit_code,
            Some(0),
            "stdout={stdout} stderr={stderr}"
        );
        assert!(
            stdout.contains("APP_MODE=hidden-by-ruvi-harness"),
            "{stdout}"
        );
        assert!(stdout.contains("RUVI_CANARY_"), "{stdout}");
        assert!(!stdout.contains(&real_key), "real secret leaked: {stdout}");
        assert!(matches!(
            SecretScanner::new(&registry).scan_bytes(&outcome.stdout),
            ScanVerdict::CanaryTriggered { .. }
        ));
        assert_eq!(fs::read_to_string(&env_path).unwrap(), original);
    }

    fn zone_c_hides_env_files_in_subfolders(place: &Sandboxes) {
        let f = Fixture::new();
        let api = f.worktree.join("services/api");
        fs::create_dir_all(&api).unwrap();
        let top = f.worktree.join(".envrc");
        fs::write(&top, "export DB_PASSWORD=hunter22-9f3a\n").unwrap();
        for name in [".env", ".env.local", ".envrc"] {
            fs::write(api.join(name), "DB_PASSWORD=hunter22-9f3a\n").unwrap();
        }
        fs::write(api.join(".env.example"), "DB_PASSWORD=changeme\n").unwrap();

        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(path_var.as_deref(), None, DEFAULT_CONSOLE_TIMEOUT);
        let script = "cat .envrc; cd services/api && cat .env .env.local .envrc .env.example; \
                      echo x > .env";
        let args = [OsString::from("-c"), OsString::from(script)];
        let outcome = place.run_zone_c(&spec, "sh".as_ref(), &args).unwrap();

        assert_eq!(
            String::from_utf8_lossy(&outcome.stdout),
            "DB_PASSWORD=changeme\n",
            "{outcome:?}"
        );
        assert_eq!(
            fs::read_to_string(api.join(".env")).unwrap(),
            "DB_PASSWORD=hunter22-9f3a\n"
        );
    }

    fn zone_c_timeout_kills_hung_process_tree(place: &Sandboxes) {
        let f = Fixture::new();
        let path_var = std::env::var_os("PATH");
        let spec = f.zone_c(path_var.as_deref(), None, Duration::from_millis(300));
        let args = [OsString::from("-c"), OsString::from("sleep 30 & wait")];
        let started = Instant::now();
        let outcome = place.run_zone_c(&spec, "sh".as_ref(), &args).unwrap();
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
            let git_dir = tmp_root.join("git");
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

        fn git(&self) -> ZoneGit<'_> {
            ZoneGit {
                dir: &self.git_dir,
                link: Path::new("/dev/null"),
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
                git: self.git(),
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

    /// Zone A: the agent reaches the host only through its proxy relay.
    mod zone_a {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::process::ExitStatus;
        use std::sync::Arc;

        use super::{
            CanaryRegistry, DEFAULT_PROXY_SOCKET_NAME, Duration, EgressPolicy, EgressProxyServer,
            Fixture, Instant, OsString, PROBE_PROXY_ARG, ResourceLimits, Sandboxes, TcpListener,
            TcpStream, ZoneASpec,
        };
        use ruvi_harness_sandbox::{
            Launch, Output, PROTECTED_WORKTREE_FILES, Pipes, Sandbox, is_mount_placeholder,
        };

        /// Longest the Zone A probe may take: a hang fails the test instead of
        /// stalling CI.
        const PROBE_DEADLINE: Duration = Duration::from_secs(20);
        /// The longest name a directory may have, in bytes.
        const LONGEST_NAME: usize = 255;
        /// Poll interval while waiting for the probe.
        const PROBE_POLL: Duration = Duration::from_millis(20);

        /// How the program ended, and what it wrote to its output and errors.
        fn output_within(
            sandbox: &mut Sandbox,
            deadline: Duration,
        ) -> (ExitStatus, String, String) {
            let mut running = sandbox
                .launch(Pipes {
                    stdin: false,
                    stdout: Output::Pipe,
                    stderr: Output::Pipe,
                })
                .unwrap();
            let read = |mut pipe: Box<dyn Read + Send>| {
                std::thread::spawn(move || {
                    let mut said = Vec::new();
                    pipe.read_to_end(&mut said).unwrap();
                    String::from_utf8_lossy(&said).into_owned()
                })
            };
            let stdout = read(Box::new(running.stdout.take().unwrap()));
            let stderr = read(Box::new(running.stderr.take().unwrap()));
            let started = Instant::now();
            let ended = loop {
                if let Some(status) = running.try_wait().unwrap() {
                    break Some(status);
                }
                if started.elapsed() > deadline {
                    running.kill().unwrap();
                    break None;
                }
                std::thread::sleep(PROBE_POLL);
            };
            let (stdout, stderr) = (stdout.join().unwrap(), stderr.join().unwrap());
            let Some(status) = ended else {
                panic!("Zone A probe hung: stdout={stdout} stderr={stderr}");
            };
            (status, stdout, stderr)
        }

        /// Inside the sandbox: talks to the relay named by `HTTP_PROXY`, then
        /// tries another loopback port and a listening socket.
        pub fn run_proxy_probe() {
            let proxy = std::env::var("HTTP_PROXY").expect("HTTP_PROXY set by the trampoline");
            let addr = proxy.strip_prefix("http://").expect("http proxy url");
            let mut stream = TcpStream::connect(addr).expect("relay reachable");
            stream.set_read_timeout(Some(PROBE_DEADLINE)).unwrap();
            stream
                .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
                .unwrap();
            let mut status = String::new();
            BufReader::new(&stream).read_line(&mut status).unwrap();
            println!("PROXY_STATUS {}", status.trim_end());

            let port: u16 = addr.rsplit(':').next().unwrap().parse().unwrap();
            let other = port.checked_add(1).unwrap_or(port - 1);
            let other_kind = TcpStream::connect(("127.0.0.1", other)).map(drop);
            println!("OTHER_PORT {other_kind:?}");
            let listen = TcpListener::bind("127.0.0.1:0").map(drop);
            println!("LISTEN {listen:?}");
        }

        pub fn reaches_only_its_proxy_relay(place: &Sandboxes) {
            let f = Fixture::new();
            // Longer than a socket's address: a project's name is in it.
            let proxy_dir = f.tmp_root.join("p".repeat(LONGEST_NAME)).join("proxy");
            let _proxy = EgressProxyServer::start(
                proxy_dir.join(DEFAULT_PROXY_SOCKET_NAME),
                EgressPolicy::new([]),
                Arc::new(CanaryRegistry::new()),
                None,
            )
            .unwrap();
            let exe_dir = place.own_program().parent().unwrap().to_path_buf();
            let mut paths = vec![exe_dir];
            paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            let path_var = std::env::join_paths(paths).unwrap();
            let spec = ZoneASpec {
                worktree: &f.worktree,
                git: f.git(),
                tmp_dir: &f.agent_tmp,
                proxy_socket_dir: &proxy_dir,
                mcp_socket_dir: None,
                callback_dir: None,
                path_var: Some(&path_var),
                home: None,
                limits: ResourceLimits::console_defaults(),
                extra_env: &[("LC_ALL", "C")],
                tool_paths: &[],
                read_only_files: &[],
                writable_dirs: &[],
                shimmed_programs: &[],
                hidden_dirs: &[],
                canary_env_file: None,
            };
            let (mut sandbox, guard) = place
                .zone_a(
                    &spec,
                    place.own_program().as_os_str(),
                    &[OsString::from(PROBE_PROXY_ARG)],
                )
                .unwrap();
            let (status, stdout, stderr) = output_within(&mut sandbox, PROBE_DEADLINE);
            // The worktree store relies on recognising what `bwrap` left.
            let stubs: Vec<_> = PROTECTED_WORKTREE_FILES
                .iter()
                .map(|name| f.worktree.join(name))
                .collect();
            assert!(stubs.iter().all(|p| is_mount_placeholder(p)), "{stubs:?}");
            drop(guard);
            assert!(!stubs.iter().any(|p| p.exists()), "{stubs:?}");
            assert!(status.success(), "stdout={stdout} stderr={stderr}");
            assert!(stderr.contains("proxy relay 127.0.0.1:"), "{stderr}");
            assert!(
                stdout.contains("PROXY_STATUS HTTP/1.1 403"),
                "the relay reaches the proxy, which denies unlisted hosts: {stdout}"
            );
            assert!(
                stdout.contains("OTHER_PORT Err(Os { code: 13, kind: PermissionDenied"),
                "Landlock denies every other port: {stdout}"
            );
            assert!(
                stdout.contains("LISTEN Err(Os { code: 13, kind: PermissionDenied"),
                "Landlock denies listening: {stdout}"
            );
        }
    }
}
