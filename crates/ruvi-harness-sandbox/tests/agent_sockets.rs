//! Who reaches the sockets between the daemon and its agents, in the
//! sandboxes that Ruvi's service makes.
//!
//! Uses `harness = false`: the test binary is also what runs in them.

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use ruvi_harness_sandbox::{
        CanaryRegistry, DEFAULT_PROXY_SOCKET_NAME, EgressPolicy, EgressProxyServer, Launch, Output,
        Pipes, ResourceLimits, SERVICES_ENV, Sandboxes, ZONE_RELAY_ARG, ZoneASpec, ZoneGit,
    };
    use ruvi_plugin_sdk::services::{Files, Sandbox, SandboxRequest};

    const SERVE_ARG: &str = "serve-proxy";
    const KNOCK_ARG: &str = "knock";
    /// Where an agent sees its own sockets.
    const OWN_PROXY: &str = "/run/ruvi-harness/proxy/proxy.sock";
    const OWN_TOOLS: &str = "/run/ruvi-harness/mcp/mcp.sock";
    const LONGEST: Duration = Duration::from_secs(20);
    const POLL: Duration = Duration::from_millis(20);

    pub fn main() {
        let mut args = std::env::args_os().skip(1);
        match args.next().as_deref().and_then(|arg| arg.to_str()) {
            Some(ZONE_RELAY_ARG) => {
                std::process::exit(ruvi_harness_sandbox::zone_relay::run(args));
            }
            Some(SERVE_ARG) => {
                let _proxy = proxy(&PathBuf::from(args.next().unwrap()));
                std::thread::sleep(LONGEST);
            }
            Some(KNOCK_ARG) => args.for_each(|socket| {
                let answer = UnixStream::connect(&socket).map(drop).map_err(|e| e.kind());
                println!("{} {answer:?}", Path::new(&socket).display());
            }),
            _ => run_tests(),
        }
    }

    fn run_tests() {
        let Some(service) = std::env::var_os(SERVICES_ENV).map(PathBuf::from) else {
            let in_ci = std::env::var_os("GITHUB_ACTIONS").is_some();
            assert!(!in_ci, "Ruvi's service must run in CI");
            eprintln!("skipped agent_sockets: no service of Ruvi");
            return;
        };
        a_daemon_in_a_sandbox_answers_programs_of_others(&service);
        println!("test a_daemon_in_a_sandbox_answers_programs_of_others ... ok");
        a_sign_in_never_changes_where_its_answer_goes();
        println!("test a_sign_in_never_changes_where_its_answer_goes ... ok");
        an_agent_never_reaches_the_sockets_of_another();
        println!("test an_agent_never_reaches_the_sockets_of_another ... ok");
    }

    fn proxy(dir: &Path) -> EgressProxyServer {
        let registry = Arc::new(CanaryRegistry::new());
        let socket = dir.join(DEFAULT_PROXY_SOCKET_NAME);
        EgressProxyServer::start(socket, EgressPolicy::new([]), registry, None).unwrap()
    }

    /// Why: the kernel gives the daemon no process number for a program of
    /// another sandbox. A check that needs one refuses every agent.
    fn a_daemon_in_a_sandbox_answers_programs_of_others(service: &Path) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("proxy");
        fs::create_dir(&dir).unwrap();
        let own_program = std::env::current_exe().unwrap();
        let system = ["/usr", "/lib", "/lib64", "/bin", "/nix/store"].map(PathBuf::from);
        let mut execute = system.to_vec();
        execute.push(own_program.clone());
        let request = SandboxRequest {
            program: own_program.to_str().unwrap().to_owned(),
            args: vec![SERVE_ARG.to_owned(), dir.to_str().unwrap().to_owned()],
            env: BTreeMap::new(),
            working_dir: dir.clone(),
            read: execute.clone(),
            write: vec![dir.clone()],
            execute,
            sockets: vec![dir.clone()],
            ..SandboxRequest::default()
        };
        let mut daemon = Sandbox::start(service, request, &Files::default()).unwrap();
        let socket = dir.join(DEFAULT_PROXY_SOCKET_NAME);
        let start = Instant::now();
        let mut agent = loop {
            if let Ok(agent) = UnixStream::connect(&socket) {
                break agent;
            }
            assert_eq!(daemon.try_wait().unwrap(), None, "the daemon ended");
            assert!(start.elapsed() < LONGEST, "no socket");
            std::thread::sleep(POLL);
        };
        agent.set_read_timeout(Some(LONGEST)).unwrap();
        agent
            .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
            .unwrap();
        let mut status = String::new();
        BufReader::new(agent).read_line(&mut status).unwrap();
        assert!(status.starts_with("HTTP/1.1 403"), "{status:?}");
    }

    /// The directories of one agent, as the daemon lays them out.
    struct Agent {
        root: PathBuf,
        _proxy: EgressProxyServer,
        _tools: UnixListener,
    }

    impl Agent {
        fn new(agents: &Path, name: &str) -> Self {
            let root = agents.join(name);
            for dir in ["worktree", "git", "tmp", "mcp"] {
                fs::create_dir_all(root.join(dir)).unwrap();
            }
            fs::write(root.join("git/HEAD"), "ref: refs/heads/main\n").unwrap();
            Self {
                _proxy: proxy(&root.join("proxy")),
                _tools: UnixListener::bind(root.join("mcp/mcp.sock")).unwrap(),
                root,
            }
        }

        fn sockets(&self) -> [PathBuf; 2] {
            ["proxy/proxy.sock", "mcp/mcp.sock"].map(|socket| self.root.join(socket))
        }

        /// What this agent says when it knocks at each of `sockets`.
        fn knocks(&self, sockets: &[PathBuf]) -> String {
            let place = Sandboxes::new(std::env::current_exe().unwrap());
            let mut args = vec![OsString::from(KNOCK_ARG)];
            args.extend(sockets.iter().map(OsString::from));
            self.says(&place, None, place.own_program().as_os_str(), &args)
        }

        /// What `program` says in this agent's sandbox.
        fn says(
            &self,
            place: &Sandboxes,
            callback_dir: Option<&Path>,
            program: &OsStr,
            args: &[OsString],
        ) -> String {
            let dir = |name: &str| self.root.join(name);
            let (worktree, git, tmp) = (dir("worktree"), dir("git"), dir("tmp"));
            let (proxy, mcp) = (dir("proxy"), dir("mcp"));
            let programs = place.own_program().parent().unwrap().to_path_buf();
            let spec = ZoneASpec {
                read_only_worktree: false,
                worktree: &worktree,
                git: ZoneGit {
                    dir: &git,
                    link: Path::new("/dev/null"),
                },
                tmp_dir: &tmp,
                proxy_socket_dir: &proxy,
                mcp_socket_dir: Some(&mcp),
                callback_dir,
                path_var: Some(programs.as_os_str()),
                home: None,
                limits: ResourceLimits::console_defaults(),
                extra_env: &[],
                tool_paths: &[],
                read_only_files: &[],
                writable_dirs: &[],
                shimmed_programs: &[],
                hidden_dirs: &[],
                canary_env_file: None,
                secret_index: None,
            };
            let (mut sandbox, _guard) = place.zone_a(&spec, program, args).unwrap();
            let mut running = sandbox
                .launch(Pipes {
                    stdin: false,
                    stdout: Output::Pipe,
                    stderr: Output::Discard,
                })
                .unwrap();
            let mut said = String::new();
            let mut stdout = running.stdout.take().unwrap();
            stdout.read_to_string(&mut said).unwrap();
            assert!(running.wait().unwrap().success(), "{said}");
            said
        }
    }

    /// Why: the daemon connects to that socket and follows links. A program
    /// that could replace it would choose what the daemon talks to.
    fn a_sign_in_never_changes_where_its_answer_goes() {
        let tmp = tempfile::tempdir().unwrap();
        let agent = Agent::new(tmp.path(), "one");
        let callback = tmp.path().join("callback");
        fs::create_dir(&callback).unwrap();
        let place = Sandboxes::new(std::env::current_exe().unwrap());
        let tries = "cd /run/ruvi-harness/callback || exit 1
            test -S callback.sock && echo there
            for try in 'echo > file' 'rm callback.sock' 'mv callback.sock other' \
                'ln -sf /run/ruvi-harness/mcp/mcp.sock callback.sock' 'mkdir folder'; do
                sh -c \"$try\" 2> /dev/null && echo \"could: $try\"
            done
            echo done";
        let args = ["-c", tries].map(OsString::from);
        let said = agent.says(&place, Some(&callback), "/bin/sh".as_ref(), &args);
        assert_eq!(said, "there\ndone\n");
        let left: Vec<_> = fs::read_dir(&callback).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    /// Why: every agent runs as the same user, so nothing but its sandbox
    /// keeps one from the internet and the tools of another.
    fn an_agent_never_reaches_the_sockets_of_another() {
        let tmp = tempfile::tempdir().unwrap();
        let (one, other) = (
            Agent::new(tmp.path(), "one"),
            Agent::new(tmp.path(), "other"),
        );
        let own = [OWN_PROXY, OWN_TOOLS].map(PathBuf::from);
        let mut sockets = own.to_vec();
        sockets.extend(other.sockets());
        // Out of its own folder too.
        let up = Path::new("/run/ruvi-harness/proxy/../../../..");
        sockets.extend(
            other
                .sockets()
                .map(|s| up.join(s.strip_prefix("/").unwrap())),
        );
        let said = one.knocks(&sockets);
        let answers: Vec<&str> = said.lines().collect();
        assert_eq!(answers.len(), sockets.len(), "{said}");
        let (own, others) = answers.split_at(own.len());
        assert!(own.iter().all(|line| line.ends_with("Ok(())")), "{said}");
        let closed = |line: &&str| {
            line.ends_with("Err(NotFound)") || line.ends_with("Err(PermissionDenied)")
        };
        assert!(others.iter().all(closed), "{said}");
    }
}
