//! Unit tests for Zone A / Zone C bubblewrap argument generation and guards.

use std::fs;

use crate::bwrap_args::{
    BindSource, DEV_NULL, collect_worktree_guards, collect_worktree_guards_for_test,
};
use crate::policy::ResourceLimits;

use super::*;

/// The git directory `dir` of a worktree whose `.git` doesn't matter.
fn no_link(dir: &Path) -> ZoneGit<'_> {
    ZoneGit {
        dir,
        link: Path::new(DEV_NULL),
    }
}

/// Both zones mount the link they are given over the worktree's `.git`,
/// read-only: that file names the directory every worktree shares.
#[test]
fn the_worktrees_git_file_is_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let (wt, link) = (tmp.path().join("wt"), tmp.path().join("link"));
    fs::create_dir(&wt).unwrap();
    fs::write(wt.join(".git"), "gitdir: /shared\n").unwrap();
    let mut binds = std::collections::BTreeMap::new();
    let guard = collect_worktree_guards(&mut binds, &wt, &link, tmp.path(), None).unwrap();
    assert_eq!(
        binds.get(&wt.join(".git")),
        Some(&BindSource::ExactReadOnly(link))
    );
    assert!(!guard.absent_files().contains(&wt.join(".git")));
}

#[test]
fn zone_a_and_c_never_emit_share_net_and_always_isolate_namespaces() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let git_dir = tmp.path().join("git");
    let agent_tmp = tmp.path().join("tmp");
    let proxy_dir = tmp.path().join("proxy");
    let empty_ro = tmp.path().join("empty");
    let canary_env = tmp.path().join("canary.env");
    for d in [&wt, &git_dir, &agent_tmp, &proxy_dir, &empty_ro] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(wt.join(".env"), "SECRET=real\n").unwrap();
    fs::write(&canary_env, "SECRET=RUVI_CANARY_deadbeef\n").unwrap();

    let launcher = ZoneLauncher {
        trampoline: PathBuf::from("/usr/bin/ruvi-harnessd"),
        bubblewrap: Some(Bubblewrap::at(PathBuf::from("/usr/bin/bwrap"))),
    };

    let zone_a = ZoneASpec {
        worktree: &wt,
        git: no_link(&git_dir),
        tmp_dir: &agent_tmp,
        proxy_socket_dir: &proxy_dir,
        mcp_socket_dir: None,
        callback_dir: None,
        path_var: Some(OsStr::new("/usr/bin")),
        home: None,
        limits: ResourceLimits::console_defaults(),
        extra_env: &[("HTTP_PROXY", "http://127.0.0.1:8080")],
        tool_paths: &[],
        read_only_files: &[],
        writable_dirs: &[],
        shimmed_programs: &[],
        hidden_dirs: &[],
        canary_env_file: None,
    };
    let (a_args, a_guard) = launcher
        .build_zone_a_args(&zone_a, &empty_ro, OsStr::new("claude"), &[])
        .unwrap();
    assert!(!a_args.iter().any(|a| a == "--share-net"));
    assert!(a_args.iter().any(|a| a == "--unshare-all"));
    assert!(a_args.iter().any(|a| a == "--clearenv"));
    let relayed = Path::new(crate::ZONE_A_PROXY_DIR).join(crate::DEFAULT_PROXY_SOCKET_NAME);
    assert!(
        a_args
            .windows(2)
            .any(|w| w[0] == crate::PROXY_SOCKET_FLAG && w[1] == relayed.as_os_str()),
        "Zone A relays its proxy socket: {a_args:?}"
    );
    let mount = [
        OsStr::new("--ro-bind"),
        proxy_dir.as_os_str(),
        OsStr::new(crate::ZONE_A_PROXY_DIR),
    ];
    assert!(a_args.windows(mount.len()).any(|w| w == mount));
    assert_eq!(
        a_args
            .iter()
            .filter(|a| *a == proxy_dir.as_os_str())
            .count(),
        1,
        "the zone never sees where it is on the host: {a_args:?}"
    );
    assert_eq!(a_guard.absent_dirs().len(), PROTECTED_WORKTREE_DIRS.len());
    // Absent `.git` is guarded alongside every entry in `PROTECTED_WORKTREE_FILES`.
    assert_eq!(
        a_guard.absent_files().len(),
        PROTECTED_WORKTREE_FILES.len() + 1
    );

    let zone_c = ZoneCSpec {
        worktree: &wt,
        git: no_link(&git_dir),
        tmp_dir: &agent_tmp,
        cargo_target_dir: None,
        canary_env_file: Some(&canary_env),
        path_var: Some(OsStr::new("/usr/bin")),
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
    };
    let (c_args, _c_guard) = launcher
        .build_zone_c_args(
            &zone_c,
            &empty_ro,
            OsStr::new("cargo"),
            &[OsString::from("test")],
        )
        .unwrap();
    assert!(!c_args.iter().any(|a| a == "--share-net"));
    assert!(!c_args.iter().any(|a| a == "--network"));

    // Canary .env overlay must appear after the worktree RW bind.
    let wt_pos = c_args.iter().position(|a| a == wt.as_os_str()).unwrap();
    let env_pos = c_args
        .iter()
        .position(|a| a == wt.join(".env").as_os_str())
        .unwrap();
    assert!(env_pos > wt_pos);
}

#[test]
fn stub_guard_removes_only_empty_absent_stubs() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let empty_dir = tmp.path().join("empty_guard");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&empty_dir).unwrap();

    // Pre-existing config dir must NOT be touched by StubGuard.
    fs::create_dir_all(wt.join(".claude")).unwrap();
    fs::write(wt.join(".claude/keep.json"), "{}").unwrap();

    let guard =
        collect_worktree_guards_for_test(&wt, Path::new(DEV_NULL), &empty_dir, None).unwrap();
    assert_eq!(guard.absent_dirs(), &[wt.join(".ruvi"), wt.join(".cargo")]);
    assert_eq!(
        guard.absent_files(),
        &[
            wt.join(".git"),
            wt.join(".mcp.json"),
            wt.join(".envrc"),
            wt.join(".gitattributes"),
            wt.join(".gitmodules"),
        ]
    );

    // Simulate mount-point stubs created by bwrap on the host.
    fs::create_dir_all(wt.join(".ruvi")).unwrap();
    fs::create_dir_all(wt.join(".cargo")).unwrap();
    for file in [
        ".git",
        ".mcp.json",
        ".envrc",
        ".gitattributes",
        ".gitmodules",
    ] {
        fs::write(wt.join(file), b"").unwrap();
    }
    drop(guard);

    assert!(wt.join(".claude/keep.json").exists());
    assert!(!wt.join(".ruvi").exists());
    assert!(!wt.join(".cargo").exists());
    for file in [
        ".git",
        ".mcp.json",
        ".envrc",
        ".gitattributes",
        ".gitmodules",
    ] {
        assert!(!wt.join(file).exists(), "{file} stub should be removed");
    }
}

#[cfg(unix)]
#[test]
fn symlinked_protected_path_in_worktree_is_rejected() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let outside = tmp.path().join("outside");
    let empty_dir = tmp.path().join("empty");
    for d in [&wt, &outside, &empty_dir] {
        fs::create_dir_all(d).unwrap();
    }
    symlink(&outside, wt.join(".claude")).unwrap();

    let err =
        collect_worktree_guards_for_test(&wt, Path::new(DEV_NULL), &empty_dir, None).unwrap_err();
    assert!(matches!(err, SandboxError::PathEscape(_)));
}

#[test]
fn run_zone_c_fails_closed_when_bwrap_missing_on_linux() {
    let tmp = tempfile::tempdir().unwrap();
    let launcher = ZoneLauncher {
        trampoline: PathBuf::from("/nonexistent/trampoline"),
        bubblewrap: None,
    };
    let spec = ZoneCSpec {
        worktree: tmp.path(),
        git: no_link(tmp.path()),
        tmp_dir: tmp.path(),
        cargo_target_dir: None,
        canary_env_file: None,
        path_var: None,
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
    };
    let err = launcher
        .run_zone_c(&spec, OsStr::new("true"), &[])
        .unwrap_err();
    #[cfg(target_os = "linux")]
    assert!(matches!(err, SandboxError::BubblewrapMissing));
    #[cfg(not(target_os = "linux"))]
    assert!(matches!(err, SandboxError::UnsupportedPlatform));
}

#[test]
fn zone_a_mounts_tool_paths_and_read_only_files() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let agent_tmp = tmp.path().join("tmp");
    let proxy_dir = tmp.path().join("proxy");
    let empty_ro = tmp.path().join("empty");
    for d in [&wt, &agent_tmp, &proxy_dir, &empty_ro] {
        fs::create_dir_all(d).unwrap();
    }
    let tool = tmp.path().join("tools");
    let login = tmp.path().join("login.json");
    let placed = agent_tmp.join("home/login.json");
    let launcher = ZoneLauncher {
        trampoline: PathBuf::from("/usr/bin/ruvi-harnessd"),
        bubblewrap: Some(Bubblewrap::at(PathBuf::from("/usr/bin/bwrap"))),
    };
    let spec = ZoneASpec {
        worktree: &wt,
        git: no_link(tmp.path()),
        tmp_dir: &agent_tmp,
        proxy_socket_dir: &proxy_dir,
        mcp_socket_dir: None,
        callback_dir: None,
        path_var: None,
        home: None,
        limits: ResourceLimits::console_defaults(),
        extra_env: &[],
        tool_paths: &[&tool],
        read_only_files: &[(&login, &placed)],
        writable_dirs: &[],
        shimmed_programs: &[],
        hidden_dirs: &[],
        canary_env_file: None,
    };
    let policy = spec.policy();
    assert!(policy.execute.contains(&tool) && policy.read.contains(&tool));
    assert!(policy.read.contains(&placed) && !policy.write.contains(&placed));
    let (args, _guard) = launcher
        .build_zone_a_args(&spec, &empty_ro, OsStr::new("agent"), &[])
        .unwrap();
    assert!(
        args.windows(3).any(|w| w[0] == "--ro-bind"
            && w[1] == login.as_os_str()
            && w[2] == placed.as_os_str()),
        "read-only file bind: {args:?}"
    );
    let bind_at = |dest: &Path| args.iter().position(|a| a == dest.as_os_str()).unwrap();
    assert!(
        bind_at(&agent_tmp) < bind_at(&placed),
        "the file is mounted over its writable parent: {args:?}"
    );
}

/// A read-only home inside the writable temporary directory, a file placed in
/// it, and the one directory of it that stays writable: each is mounted after
/// the directory around it.
#[test]
fn zone_a_mounts_a_read_only_home_with_a_writable_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let agent_tmp = tmp.path().join("tmp");
    let empty_ro = tmp.path().join("empty");
    let home = agent_tmp.join("home");
    let sessions = home.join(".agent/sessions");
    for d in [&wt, &sessions, &empty_ro] {
        fs::create_dir_all(d).unwrap();
    }
    let (login, placed) = (tmp.path().join("login"), home.join(".agent/login"));
    let kept = tmp.path().join("kept");
    let launcher = ZoneLauncher {
        trampoline: PathBuf::from("/usr/bin/ruvi-harnessd"),
        bubblewrap: Some(Bubblewrap::at(PathBuf::from("/usr/bin/bwrap"))),
    };
    let spec = ZoneASpec {
        worktree: &wt,
        git: no_link(tmp.path()),
        tmp_dir: &agent_tmp,
        proxy_socket_dir: tmp.path(),
        mcp_socket_dir: None,
        callback_dir: None,
        path_var: None,
        home: None,
        limits: ResourceLimits::console_defaults(),
        extra_env: &[],
        tool_paths: &[],
        read_only_files: &[(&home, &home), (&login, &placed)],
        writable_dirs: &[(&kept, &sessions)],
        shimmed_programs: &[],
        hidden_dirs: &[],
        canary_env_file: None,
    };
    let (args, _guard) = launcher
        .build_zone_a_args(&spec, &empty_ro, OsStr::new("agent"), &[])
        .unwrap();
    let mount = |flag: &str, dest: &Path| {
        args.windows(3)
            .position(|w| w[0] == flag && w[2] == dest.as_os_str())
            .unwrap_or_else(|| panic!("no {flag} at {}: {args:?}", dest.display()))
    };
    let around = mount("--bind-try", &agent_tmp);
    let read_only = mount("--ro-bind", &home);
    assert!(around < read_only, "{args:?}");
    assert!(read_only < mount("--ro-bind", &placed), "{args:?}");
    let writable = mount("--bind", &sessions);
    assert!(read_only < writable, "{args:?}");
    assert_eq!(
        args[writable + 1],
        kept.as_os_str(),
        "kept outside the home"
    );
}

/// The agent's MCP directory is mounted read-only at the fixed in-zone path,
/// so its MCP config can name one constant socket and the agent cannot unlink
/// or replace the daemon's socket. Without a directory nothing is mounted.
/// With one, the trampoline is executable for the `mcp-bridge`.
#[test]
fn zone_a_mounts_the_mcp_dir_read_only_at_a_fixed_path() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let agent_tmp = tmp.path().join("tmp");
    let proxy_dir = tmp.path().join("proxy");
    let mcp_dir = tmp.path().join("mcp");
    let empty_ro = tmp.path().join("empty");
    for d in [&wt, &agent_tmp, &proxy_dir, &mcp_dir, &empty_ro] {
        fs::create_dir_all(d).unwrap();
    }
    let launcher = ZoneLauncher {
        trampoline: PathBuf::from("/usr/bin/ruvi-harnessd"),
        bubblewrap: Some(Bubblewrap::at(PathBuf::from("/usr/bin/bwrap"))),
    };
    let mut spec = ZoneASpec {
        worktree: &wt,
        git: no_link(tmp.path()),
        tmp_dir: &agent_tmp,
        proxy_socket_dir: &proxy_dir,
        mcp_socket_dir: Some(&mcp_dir),
        callback_dir: None,
        path_var: None,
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
    let (args, _guard) = launcher
        .build_zone_a_args(&spec, &empty_ro, OsStr::new("agent"), &[])
        .unwrap();
    assert!(
        args.windows(3).any(|w| w[0] == "--ro-bind"
            && w[1] == mcp_dir.as_os_str()
            && w[2] == crate::ZONE_A_MCP_DIR),
        "MCP dir bind: {args:?}"
    );
    assert!(
        !spec.policy().write.iter().any(|p| p == &mcp_dir),
        "the agent gets no write right on its MCP directory"
    );
    // The agent runs `<trampoline> mcp-bridge` as its MCP server, so Landlock
    // must let it execute the trampoline, and only when it has an MCP socket.
    let executes_trampoline = |args: &[std::ffi::OsString]| {
        args.windows(2)
            .any(|w| w[0] == crate::EXECUTE_FLAG && w[1] == launcher.trampoline.as_os_str())
    };
    assert!(executes_trampoline(&args), "{args:?}");

    spec.mcp_socket_dir = None;
    let (args, _guard) = launcher
        .build_zone_a_args(&spec, &empty_ro, OsStr::new("agent"), &[])
        .unwrap();
    assert!(!args.iter().any(|a| a == crate::ZONE_A_MCP_DIR), "{args:?}");
    assert!(!executes_trampoline(&args), "{args:?}");
}

/// Zone C must allow both writing and executing inside an isolated
/// `CARGO_TARGET_DIR` (Landlock strips `Execute` from `write`), while keeping
/// `tmp_dir`, `git_common_dir`, and `canary_env_file` non-executable and
/// preserving offline isolation.
#[test]
fn zone_c_cargo_target_dir_is_writable_and_executable() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let git_dir = tmp.path().join("git");
    let cmd_tmp = tmp.path().join("tmp");
    let target_dir = tmp.path().join("target-head");
    let empty_ro = tmp.path().join("empty");
    let canary_env = tmp.path().join("canary.env");
    for d in [&wt, &git_dir, &cmd_tmp, &target_dir, &empty_ro] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(&canary_env, "SECRET=RUVI_CANARY_deadbeef\n").unwrap();

    let launcher = ZoneLauncher {
        trampoline: PathBuf::from("/usr/bin/ruvi-harnessd"),
        bubblewrap: Some(Bubblewrap::at(PathBuf::from("/usr/bin/bwrap"))),
    };
    let spec = ZoneCSpec {
        worktree: &wt,
        git: no_link(&git_dir),
        tmp_dir: &cmd_tmp,
        cargo_target_dir: Some(&target_dir),
        canary_env_file: Some(&canary_env),
        path_var: Some(OsStr::new("/usr/bin")),
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
    };

    let policy = spec.policy();
    assert!(policy.write.contains(&target_dir), "{policy:?}");
    assert!(policy.execute.contains(&target_dir), "{policy:?}");
    assert!(!policy.execute.contains(&cmd_tmp), "{policy:?}");
    assert!(!policy.execute.contains(&git_dir), "{policy:?}");
    assert!(!policy.execute.contains(&canary_env), "{policy:?}");
    assert!(!policy.write.contains(&git_dir), "{policy:?}");
    assert!(!policy.write.contains(&canary_env), "{policy:?}");

    let (args, _guard) = launcher
        .build_zone_c_args(
            &spec,
            &empty_ro,
            OsStr::new("cargo"),
            &[OsString::from("test"), OsString::from("--offline")],
        )
        .unwrap();
    assert!(
        args.windows(3).any(|w| w[0] == "--bind-try"
            && w[1] == target_dir.as_os_str()
            && w[2] == target_dir.as_os_str()),
        "CARGO_TARGET_DIR must stay mounted RW: {args:?}"
    );
    assert!(
        !args.windows(3).any(|w| w[0] == "--ro-bind-try"
            && w[1] == target_dir.as_os_str()
            && w[2] == target_dir.as_os_str()),
        "CARGO_TARGET_DIR must not be downgraded to RO: {args:?}"
    );
    assert!(
        args.windows(3).any(|w| w[0] == "--setenv"
            && w[1] == "CARGO_TARGET_DIR"
            && w[2] == target_dir.as_os_str()),
        "CARGO_TARGET_DIR env var missing: {args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == crate::WRITE_FLAG && w[1] == target_dir.as_os_str()),
        "trampoline --write for CARGO_TARGET_DIR missing: {args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w[0] == crate::EXECUTE_FLAG && w[1] == target_dir.as_os_str()),
        "trampoline --execute for CARGO_TARGET_DIR missing: {args:?}"
    );
    assert!(!args.iter().any(|a| a == "--share-net"), "{args:?}");
    assert!(!args.iter().any(|a| a == crate::NETWORK_FLAG), "{args:?}");
}
