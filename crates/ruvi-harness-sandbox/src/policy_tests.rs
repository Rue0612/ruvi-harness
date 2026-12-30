//! What both zones may read, change and run.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::*;

fn agent() -> SandboxPolicy {
    ZoneCSpec {
        worktree: Path::new("/data/worktrees/p/a-1"),
        git: ZoneGit {
            dir: Path::new("/data/agents/a-1/git"),
            link: Path::new("/data/agents/a-1/link"),
        },
        tmp_dir: Path::new("/data/agent-tmp/a-1"),
        cargo_target_dir: None,
        canary_env_file: None,
        fixed_files: &[],
        path_var: Some(OsStr::new("/usr/bin:relative:/home/u/bin:/usr/bin")),
        home: Some(Path::new("/home/u")),
        limits: ResourceLimits::default(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
        secret_index: None,
    }
    .policy()
}

#[test]
fn the_agent_writes_only_its_worktree_tmp_and_dev_null() {
    let policy = agent();
    assert_eq!(
        policy.write,
        [
            PathBuf::from("/dev/null"),
            PathBuf::from("/data/worktrees/p/a-1"),
            PathBuf::from("/data/agent-tmp/a-1"),
        ]
    );
    assert!(
        policy.read.contains(&PathBuf::from("/data/agents/a-1/git")),
        "git dir readable"
    );
}

#[test]
fn path_dirs_and_toolchains_are_runnable_once_each() {
    let policy = agent();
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
