//! The agent's allow list, resource caps, and the trampoline arguments.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::*;

fn agent(network: bool) -> SandboxPolicy {
    AgentSandbox {
        worktree: Path::new("/data/worktrees/p/a-1"),
        git_common_dir: Path::new("/src/p/.git"),
        tmp_dir: Path::new("/data/agent-tmp/a-1"),
        path_var: Some(std::ffi::OsStr::new(
            "/usr/bin:relative:/home/u/bin:/usr/bin",
        )),
        home: Some(Path::new("/home/u")),
        network,
    }
    .policy()
}

#[test]
fn the_agent_writes_only_its_worktree_tmp_and_dev_null() {
    let policy = agent(false);
    assert_eq!(
        policy.write,
        [
            PathBuf::from("/dev/null"),
            PathBuf::from("/data/worktrees/p/a-1"),
            PathBuf::from("/data/agent-tmp/a-1"),
        ]
    );
    assert!(
        policy.read.contains(&PathBuf::from("/src/p/.git")),
        "git dir readable"
    );
    assert!(
        !policy.write.iter().any(|p| p.starts_with("/src")),
        "never the project"
    );
    assert!(!policy.network);
}

#[test]
fn path_dirs_and_toolchains_are_runnable_once_each() {
    let policy = agent(false);
    for dir in [
        "/home/u/bin",
        "/home/u/.cargo/bin",
        "/home/u/.cargo/registry",
        "/home/u/.cargo/git",
        "/home/u/.rustup",
    ] {
        assert!(policy.execute.contains(&PathBuf::from(dir)), "{dir}");
        assert!(policy.read.contains(&PathBuf::from(dir)), "{dir}");
    }
    for hidden in ["/home/u/.cargo", "/home/u/.cargo/credentials.toml"] {
        assert!(!policy.read.contains(&PathBuf::from(hidden)), "{hidden}");
    }
    assert!(
        !policy.execute.contains(&PathBuf::from("relative")),
        "relative PATH entries skipped"
    );
    let usr_bin = policy
        .execute
        .iter()
        .filter(|p| *p == Path::new("/usr/bin"))
        .count();
    assert_eq!(usr_bin, 1, "duplicates removed");
}

#[test]
fn args_round_trip_including_resource_limits() {
    let mut policy = agent(true);
    policy.limits = ResourceLimits {
        cpu_secs: Some(60),
        fsize_bytes: Some(4096),
        nofile: Some(128),
        address_space_bytes: Some(1024 * 1024),
    };
    policy.proxy_socket = Some(PathBuf::from("/data/agents/a-1/proxy.sock"));
    let mut args = policy.to_args();
    args.extend(["cargo", "test", "--", "x"].map(OsString::from));
    let parsed = SandboxPolicy::parse_args(args).unwrap();
    assert_eq!(parsed.policy, policy);
    assert_eq!(parsed.program, "cargo");
    assert_eq!(
        parsed.args,
        ["test", "--", "x"],
        "later `--` belong to the program"
    );
}

#[test]
fn bad_args_are_refused() {
    let parse = |args: &[&str]| SandboxPolicy::parse_args(args.iter().map(OsString::from));
    assert_eq!(
        parse(&["--read"]),
        Err(ArgsError::MissingPath("--read".into()))
    );
    assert_eq!(
        parse(&["--rlimit-cpu"]),
        Err(ArgsError::MissingValue("--rlimit-cpu".into()))
    );
    assert_eq!(
        parse(&["--rlimit-cpu", "abc", "--", "sh"]),
        Err(ArgsError::InvalidNumber {
            flag: "--rlimit-cpu".into(),
            value: "abc".into(),
        })
    );
    assert_eq!(
        parse(&["--root", "/"]),
        Err(ArgsError::Unknown("--root".into()))
    );
    assert_eq!(
        parse(&["--proxy-socket"]),
        Err(ArgsError::MissingPath("--proxy-socket".into()))
    );
    assert_eq!(parse(&["--read", "/a"]), Err(ArgsError::NoProgram));
    assert_eq!(parse(&["--"]), Err(ArgsError::NoProgram));
}

#[test]
fn the_command_goes_through_the_trampoline_in_the_worktree() {
    let sandbox = AgentSandbox {
        worktree: Path::new("/w"),
        git_common_dir: Path::new("/g"),
        tmp_dir: Path::new("/t"),
        path_var: None,
        home: None,
        network: false,
    };
    let command = sandbox.command(
        Path::new("/bin/ruvi-harness"),
        "sh".as_ref(),
        &["-c".into()],
    );
    assert_eq!(command.get_program(), "/bin/ruvi-harness");
    let args: Vec<_> = command.get_args().collect();
    assert_eq!(args.first().copied(), Some(SANDBOX_EXEC_ARG.as_ref()));
    assert_eq!(&args[args.len() - 3..], ["--", "sh", "-c"]);
    assert_eq!(command.get_current_dir(), Some(Path::new("/w")));
}
