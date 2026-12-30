//! Unit tests for what Zones A and C ask of Ruvi's service, and their guards.

use std::fs;

use ruvi_plugin_sdk::services;

use crate::ask::wire;
use crate::policy::ResourceLimits;
use crate::worktree_guards::{DEV_NULL, collect_worktree_guards_for_test};

use super::*;

/// The git directory `dir` of a worktree whose `.git` doesn't matter.
fn no_link(dir: &Path) -> ZoneGit<'_> {
    ZoneGit {
        dir,
        link: Path::new(DEV_NULL),
    }
}

fn place() -> Sandboxes {
    Sandboxes {
        own_program: PathBuf::from("/usr/bin/ruvi-harnessd"),
        service: None,
    }
}

/// What is asked for `program` in Zone A.
fn zone_a(spec: &ZoneASpec<'_>, program: &str) -> (services::SandboxRequest, StubGuard) {
    let place = place();
    let (request, guard) = place
        .zone_a_request(spec, OsStr::new(program), &[])
        .unwrap();
    (wire(&place.own_program, &request).unwrap(), guard)
}

/// What is asked for `cargo` in Zone C.
fn zone_c(spec: &ZoneCSpec<'_>, args: &[&str]) -> (services::SandboxRequest, StubGuard) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (request, guard) = zone_c_request(spec, OsStr::new("cargo"), &args).unwrap();
    (wire(&place().own_program, &request).unwrap(), guard)
}

/// What stands at `dest`: its source, and whether it can be changed.
fn mounted(
    asked: &services::SandboxRequest,
    dest: impl AsRef<Path>,
) -> Option<(Option<&Path>, bool)> {
    let mut mounts = asked.mounts.iter();
    let mount = mounts.find(|mount| mount.dest == dest.as_ref())?;
    Some((mount.source.as_deref(), mount.write))
}

/// Both zones mount the link they are given over the worktree's `.git`,
/// read-only: that file names the directory every worktree shares.
#[test]
fn the_worktrees_git_file_is_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let (wt, link) = (tmp.path().join("wt"), tmp.path().join("link"));
    fs::create_dir(&wt).unwrap();
    fs::write(wt.join(".git"), "gitdir: /shared\n").unwrap();
    let mut mounts = BTreeMap::new();
    let guard = collect_worktree_guards(&mut mounts, &wt, &link, None, None).unwrap();
    assert_eq!(mounts.get(&wt.join(".git")), Some(&Mount::read_only(link)));
    assert!(!guard.absent_files().contains(&wt.join(".git")));
}

#[test]
fn an_agent_reaches_only_its_proxy_and_a_command_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let git_dir = tmp.path().join("git");
    let agent_tmp = tmp.path().join("tmp");
    let proxy_dir = tmp.path().join("proxy");
    let canary_env = tmp.path().join("canary.env");
    for d in [&wt, &git_dir, &agent_tmp, &proxy_dir] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(wt.join(".env"), "SECRET=real\n").unwrap();
    fs::write(&canary_env, "SECRET=RUVI_CANARY_deadbeef\n").unwrap();

    let spec_a = ZoneASpec {
        read_only_worktree: false,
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
        secret_index: None,
    };
    let (asked, a_guard) = zone_a(&spec_a, "agent");
    let relayed = Path::new(crate::ZONE_A_PROXY_DIR).join(crate::DEFAULT_PROXY_SOCKET_NAME);
    assert_eq!(asked.program, "/usr/bin/ruvi-harnessd");
    let through = [crate::ZONE_RELAY_ARG, crate::PROXY_SOCKET_FLAG];
    assert_eq!(asked.args[..2], through);
    assert_eq!(
        asked.args[2..],
        [relayed.to_str().unwrap(), "--", "agent"],
        "Zone A relays its proxy socket"
    );
    assert!(asked.loopback && asked.sockets.is_empty());
    let mount = mounted(&asked, crate::ZONE_A_PROXY_DIR);
    assert_eq!(mount, Some((Some(proxy_dir.as_path()), false)));
    let text = serde_json::to_string(&asked).unwrap();
    assert_eq!(
        text.matches(proxy_dir.to_str().unwrap()).count(),
        1,
        "the zone never sees where it is on the host: {text}"
    );
    assert_eq!(a_guard.absent_dirs().len(), PROTECTED_WORKTREE_DIRS.len());
    // Absent `.git` is guarded alongside every entry in `PROTECTED_WORKTREE_FILES`.
    assert_eq!(
        a_guard.absent_files().len(),
        PROTECTED_WORKTREE_FILES.len() + 1
    );

    let spec_c = ZoneCSpec {
        worktree: &wt,
        git: no_link(&git_dir),
        tmp_dir: &agent_tmp,
        cargo_target_dir: None,
        canary_env_file: Some(&canary_env),
        fixed_files: &[],
        path_var: Some(OsStr::new("/usr/bin")),
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
        secret_index: None,
    };
    let (asked, _guard) = zone_c(&spec_c, &["test"]);
    assert_eq!((asked.program.as_str(), asked.loopback), ("cargo", false));
    let env = mounted(&asked, wt.join(".env"));
    assert_eq!(env, Some((Some(canary_env.as_path()), false)));
}

#[test]
fn stub_guard_removes_only_empty_absent_stubs() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    fs::create_dir_all(&wt).unwrap();

    // Pre-existing config dir must NOT be touched by StubGuard.
    fs::create_dir_all(wt.join(".claude")).unwrap();
    fs::write(wt.join(".claude/keep.json"), "{}").unwrap();

    let guard = collect_worktree_guards_for_test(&wt, Path::new(DEV_NULL), None).unwrap();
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

    // Simulate mount-point stubs created by a sandbox on the host.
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
    for d in [&wt, &outside] {
        fs::create_dir_all(d).unwrap();
    }
    symlink(&outside, wt.join(".claude")).unwrap();

    let err = collect_worktree_guards_for_test(&wt, Path::new(DEV_NULL), None).unwrap_err();
    assert!(matches!(err, SandboxError::PathEscape(_)));
}

#[test]
fn run_zone_c_fails_closed_with_nobody_to_ask() {
    let tmp = tempfile::tempdir().unwrap();
    let spec = ZoneCSpec {
        worktree: tmp.path(),
        git: no_link(tmp.path()),
        tmp_dir: tmp.path(),
        cargo_target_dir: None,
        canary_env_file: None,
        fixed_files: &[],
        path_var: None,
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
        secret_index: None,
    };
    let err = place()
        .run_zone_c(&spec, OsStr::new("true"), &[])
        .unwrap_err();
    #[cfg(target_os = "linux")]
    assert!(matches!(err, SandboxError::NoService));
    #[cfg(not(target_os = "linux"))]
    assert!(matches!(err, SandboxError::UnsupportedPlatform));
}

#[test]
fn zone_a_mounts_tool_paths_and_read_only_files() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let agent_tmp = tmp.path().join("tmp");
    let proxy_dir = tmp.path().join("proxy");
    for d in [&wt, &agent_tmp, &proxy_dir] {
        fs::create_dir_all(d).unwrap();
    }
    let tool = tmp.path().join("tools");
    let login = tmp.path().join("login.json");
    let placed = agent_tmp.join("home/login.json");
    let spec = ZoneASpec {
        read_only_worktree: false,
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
        secret_index: None,
    };
    let policy = spec.policy();
    assert!(policy.execute.contains(&tool) && policy.read.contains(&tool));
    assert!(policy.read.contains(&placed) && !policy.write.contains(&placed));
    let (asked, _guard) = zone_a(&spec, "agent");
    let file = mounted(&asked, &placed);
    assert_eq!(file, Some((Some(login.as_path()), false)));
}

/// A read-only home inside the writable temporary directory, a file placed in
/// it, and the one directory of it that stays writable.
#[test]
fn zone_a_mounts_a_read_only_home_with_a_writable_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let agent_tmp = tmp.path().join("tmp");
    let home = agent_tmp.join("home");
    let sessions = home.join(".agent/sessions");
    for d in [&wt, &sessions] {
        fs::create_dir_all(d).unwrap();
    }
    let (login, placed) = (tmp.path().join("login"), home.join(".agent/login"));
    let kept = tmp.path().join("kept");
    let spec = ZoneASpec {
        read_only_worktree: false,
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
        secret_index: None,
    };
    let (asked, _guard) = zone_a(&spec, "agent");
    assert!(asked.write.contains(&agent_tmp));
    for (source, dest, write) in [
        (&home, &home, false),
        (&login, &placed, false),
        (&kept, &sessions, true),
    ] {
        let mount = mounted(&asked, dest);
        assert_eq!(mount, Some((Some(source.as_path()), write)), "{dest:?}");
    }
}

/// The agent's MCP directory is mounted read-only at the fixed in-zone path,
/// so its MCP config can name one constant socket and the agent cannot unlink
/// or replace the daemon's socket. Without a directory nothing is mounted.
#[test]
fn zone_a_mounts_the_mcp_dir_read_only_at_a_fixed_path() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    let agent_tmp = tmp.path().join("tmp");
    let proxy_dir = tmp.path().join("proxy");
    let mcp_dir = tmp.path().join("mcp");
    for d in [&wt, &agent_tmp, &proxy_dir, &mcp_dir] {
        fs::create_dir_all(d).unwrap();
    }
    let mut spec = ZoneASpec {
        read_only_worktree: false,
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
        secret_index: None,
    };
    let (asked, _guard) = zone_a(&spec, "agent");
    let mount = mounted(&asked, crate::ZONE_A_MCP_DIR);
    assert_eq!(mount, Some((Some(mcp_dir.as_path()), false)));
    assert!(
        !spec.policy().write.iter().any(|p| p == &mcp_dir),
        "the agent gets no write right on its MCP directory"
    );

    spec.mcp_socket_dir = None;
    let (asked, _guard) = zone_a(&spec, "agent");
    assert_eq!(mounted(&asked, crate::ZONE_A_MCP_DIR), None);
}

/// Zone C must allow both writing and executing inside an isolated
/// `CARGO_TARGET_DIR` (the write right alone runs nothing), while keeping
/// `tmp_dir`, `git_common_dir`, and `canary_env_file` non-executable and
/// preserving offline isolation.
#[test]
fn zone_c_cargo_target_dir_is_writable_and_executable() {
    let tmp = tempfile::tempdir_in(COMMAND_TMP).unwrap();
    let wt = tmp.path().join("worktree");
    let git_dir = tmp.path().join("git");
    let cmd_tmp = tmp.path().join("tmp");
    let target_dir = tmp.path().join("target-head");
    let canary_env = tmp.path().join("canary.env");
    for d in [&wt, &git_dir, &cmd_tmp, &target_dir] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(&canary_env, "SECRET=RUVI_CANARY_deadbeef\n").unwrap();

    let spec = ZoneCSpec {
        worktree: &wt,
        git: no_link(&git_dir),
        tmp_dir: &cmd_tmp,
        cargo_target_dir: Some(&target_dir),
        canary_env_file: Some(&canary_env),
        fixed_files: &[],
        path_var: Some(OsStr::new("/usr/bin")),
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
        secret_index: None,
    };

    let policy = spec.policy();
    assert!(policy.write.contains(&target_dir), "{policy:?}");
    assert!(policy.execute.contains(&target_dir), "{policy:?}");
    assert!(!policy.execute.contains(&cmd_tmp), "{policy:?}");
    assert!(!policy.execute.contains(&git_dir), "{policy:?}");
    assert!(!policy.execute.contains(&canary_env), "{policy:?}");
    assert!(!policy.write.contains(&git_dir), "{policy:?}");
    assert!(!policy.write.contains(&canary_env), "{policy:?}");

    let (asked, _guard) = zone_c(&spec, &["test", "--offline"]);
    assert!(asked.write.contains(&target_dir) && asked.execute.contains(&target_dir));
    // The mount over `/tmp` would hide it otherwise.
    let there = Some((Some(target_dir.as_path()), true));
    assert_eq!(mounted(&asked, &target_dir), there);
    let set = asked.env.get("CARGO_TARGET_DIR").map(String::as_str);
    assert_eq!(set, target_dir.to_str());
    // Its own `TMPDIR` is `/tmp`, where it runs programs and creates sockets.
    let inside = Path::new(COMMAND_TMP);
    let tmp_mount = mounted(&asked, inside);
    assert_eq!(tmp_mount, Some((Some(cmd_tmp.as_path()), true)));
    for list in [&asked.write, &asked.execute, &asked.sockets] {
        assert!(list.iter().any(|path| path == inside));
    }
    assert_eq!(asked.sockets.len(), 1);
    assert!(asked.loopback);
}

/// A fixed file stands in the worktree, and never over or under what sandboxes
/// hide or protect there.
#[test]
fn a_fixed_file_uncovers_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("worktree");
    fs::create_dir_all(wt.join("sub")).unwrap();
    fs::write(wt.join("sub/.env"), "KEY=1\n").unwrap();
    let source = tmp.path().join("fixed");
    let ask = |dest: PathBuf| {
        let fixed = [(source.clone(), dest)];
        let spec = ZoneCSpec {
            worktree: &wt,
            git: no_link(tmp.path()),
            tmp_dir: tmp.path(),
            cargo_target_dir: None,
            canary_env_file: None,
            fixed_files: &fixed,
            path_var: None,
            home: None,
            limits: ResourceLimits::console_defaults(),
            timeout: DEFAULT_CONSOLE_TIMEOUT,
            extra_env: &[],
            secret_index: None,
        };
        zone_c_request(&spec, OsStr::new("true"), &[]).map(|(request, _guard)| request)
    };
    let script = wt.join("scripts/gen.sh");
    let asked = ask(script.clone()).unwrap();
    assert_eq!(asked.mounts[&script], Mount::read_only(&source));

    let guarded = [
        ".git",
        ".git/config",
        "sub/.git/config",
        ".claude/x",
        ".cargo/config.toml",
        ".ruvi",
        ".mcp.json",
        ".gitattributes",
        ".gitmodules",
        ".envrc",
        ".env",
        "sub/.env",
        "sub/.env.d/x",
        "..",
        "../fixed",
        "a/../../b",
    ];
    let outside = [
        wt.clone(),
        tmp.path().join("other"),
        PathBuf::from("/etc/passwd"),
    ];
    for dest in guarded.map(|path| wt.join(path)).into_iter().chain(outside) {
        let err = ask(dest.clone()).unwrap_err();
        assert!(matches!(err, SandboxError::FixedFile(_)), "{dest:?}: {err}");
    }
}

#[path = "zone_specs_only_reads_tests.rs"]
mod only_reads;
