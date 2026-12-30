use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use super::shim_mounts;
use crate::place::Sandboxes;
use crate::policy::ResourceLimits;
use crate::request::{Mount, Network};
use crate::zone_specs::{SandboxError, ZoneASpec, ZoneGit};

/// Mode of a file anyone may run.
const EXECUTABLE: u32 = 0o755;
/// Mode of a file nobody may run.
const NOT_EXECUTABLE: u32 = 0o644;

fn program(dir: &Path, name: &str, mode: u32) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn spec<'a>(
    root: &'a Path,
    path_var: &'a OsString,
    shims: &'a [&'a str],
    hidden: &'a [&'a Path],
    mcp: Option<&'a Path>,
) -> ZoneASpec<'a> {
    ZoneASpec {
        read_only_worktree: false,
        worktree: root,
        git: ZoneGit {
            dir: root,
            link: root,
        },
        tmp_dir: root,
        proxy_socket_dir: root,
        mcp_socket_dir: mcp,
        callback_dir: None,
        path_var: Some(path_var.as_os_str()),
        home: None,
        limits: ResourceLimits::console_defaults(),
        extra_env: &[],
        tool_paths: &[],
        read_only_files: &[],
        writable_dirs: &[],
        shimmed_programs: shims,
        hidden_dirs: hidden,
        canary_env_file: None,
        secret_index: None,
    }
}

/// Without shims nothing is mounted and the MCP socket is not needed, so
/// agents that never asked for shims start as before.
#[test]
fn no_shims_mount_nothing() {
    let root = tempfile::tempdir().unwrap();
    let path_var = OsString::from("/usr/bin");
    let spec = spec(root.path(), &path_var, &[], &[], None);
    assert_eq!(shim_mounts(&spec, &[]).unwrap(), Vec::<PathBuf>::new());
}

/// The shim reaches the daemon only through the MCP socket, so a launch that
/// asks for shims without one fails instead of leaving git uncovered.
#[test]
fn shims_need_the_mcp_socket() {
    let root = tempfile::tempdir().unwrap();
    let path_var = OsString::from("/usr/bin");
    let spec = spec(root.path(), &path_var, &["git"], &[], None);
    assert!(matches!(
        shim_mounts(&spec, &[]),
        Err(SandboxError::ShimWithoutMcp)
    ));
}

/// Every copy on PATH is covered, not only the first: an agent could name
/// the second by its full path. A symlink to a covered copy needs no mount
/// of its own, and files nobody may run are not programs.
#[test]
fn every_copy_on_path_is_covered_once() {
    let root = tempfile::tempdir().unwrap();
    let first = program(&root.path().join("a"), "git", EXECUTABLE);
    let second = program(&root.path().join("b"), "git", EXECUTABLE);
    fs::create_dir_all(root.path().join("c")).unwrap();
    symlink(&first, root.path().join("c/git")).unwrap();
    program(&root.path().join("d"), "git", NOT_EXECUTABLE);
    let path_var = std::env::join_paths(["a", "b", "c", "d"].map(|d| root.path().join(d))).unwrap();
    let mcp = root.path().join("mcp");
    let spec = spec(root.path(), &path_var, &["git"], &[], Some(&mcp));
    let mut expected = vec![
        fs::canonicalize(first).unwrap(),
        fs::canonicalize(second).unwrap(),
    ];
    expected.sort();
    assert_eq!(shim_mounts(&spec, &[]).unwrap(), expected);
}

/// A copy the agent can write to (directly or through a symlink) cannot be
/// hidden by a mount, so the launch fails closed.
#[test]
fn a_writable_copy_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let writable = root.path().join("worktree");
    let real = program(&writable.join("bin"), "git", EXECUTABLE);
    fs::create_dir_all(root.path().join("bin")).unwrap();
    symlink(&real, root.path().join("bin/git")).unwrap();
    let path_var = OsString::from(root.path().join("bin"));
    let mcp = root.path().join("mcp");
    let spec = spec(root.path(), &path_var, &["git"], &[], Some(&mcp));
    let err = shim_mounts(&spec, &[writable]).unwrap_err();
    assert!(
        matches!(err, SandboxError::ShimUncoverable { ref program, .. } if program == "git"),
        "{err}"
    );
}

/// A copy inside a hidden directory needs no mount: the empty directory
/// replaces it, and a mount inside that read-only directory could not be made.
#[test]
fn copies_in_hidden_dirs_are_left_to_the_empty_dir() {
    let root = tempfile::tempdir().unwrap();
    let helpers = root.path().join("git-core");
    program(&helpers, "git", EXECUTABLE);
    let path_var = OsString::from(&helpers);
    let mcp = root.path().join("mcp");
    let hidden = [helpers.as_path()];
    let spec = spec(root.path(), &path_var, &["git"], &hidden, Some(&mcp));
    assert_eq!(shim_mounts(&spec, &[]).unwrap(), Vec::<PathBuf>::new());
}

/// The launch mounts the harness's program read-only over each copy and an
/// empty directory over each hidden one, so running `git` in Zone A starts the shim
/// and git's helper copy is not there to run instead.
#[test]
fn the_launch_mounts_the_shim_and_hides_the_helper_dir() {
    let root = tempfile::tempdir().unwrap();
    let git = fs::canonicalize(program(&root.path().join("bin"), "git", EXECUTABLE)).unwrap();
    let helpers = root.path().join("git-core");
    fs::create_dir_all(&helpers).unwrap();
    let (worktree, tmp, proxy, mcp) = (
        root.path().join("worktree"),
        root.path().join("tmp"),
        root.path().join("proxy"),
        root.path().join("mcp"),
    );
    for dir in [&worktree, &tmp, &proxy, &mcp] {
        fs::create_dir_all(dir).unwrap();
    }
    let path_var = OsString::from(root.path().join("bin"));
    let hidden = [helpers.as_path()];
    let spec = ZoneASpec {
        read_only_worktree: false,
        worktree: &worktree,
        tmp_dir: &tmp,
        proxy_socket_dir: &proxy,
        ..spec(root.path(), &path_var, &["git"], &hidden, Some(&mcp))
    };
    let place = Sandboxes {
        own_program: PathBuf::from("/usr/bin/ruvi-harnessd"),
        service: None,
    };
    let (request, _guard) = place
        .zone_a_request(&spec, std::ffi::OsStr::new("agent"), &[])
        .unwrap();
    let shown = |source: &Path, dest: &Path| request.mounts[dest] == Mount::read_only(source);
    assert!(shown(place.own_program(), &git), "shim over git");
    assert_eq!(request.mounts[&helpers], Mount::nothing());
}

/// A `cargo` that is a link to rustup puts the mount on rustup itself, so
/// one mount covers every name rustup serves (`rustc`, `rustfmt`, ...), all
/// of which the shim answers for.
#[test]
fn rustup_links_are_covered_through_rustup() {
    let root = tempfile::tempdir().unwrap();
    let rustup = program(&root.path().join("proxy"), "rustup", EXECUTABLE);
    fs::create_dir_all(root.path().join("bin")).unwrap();
    for name in ["cargo", "rustc"] {
        symlink(&rustup, root.path().join("bin").join(name)).unwrap();
    }
    let path_var = OsString::from(root.path().join("bin"));
    let mcp = root.path().join("mcp");
    let spec = spec(root.path(), &path_var, &["cargo", "rustc"], &[], Some(&mcp));
    assert_eq!(
        shim_mounts(&spec, &[]).unwrap(),
        vec![fs::canonicalize(rustup).unwrap()]
    );
}

/// With the toolchain home mounted, the real toolchains could be run by
/// their full path, so shims refuse to start rather than look covered. This
/// test fails if that guard goes away.
#[test]
fn shims_refuse_a_mounted_toolchain_home() {
    let root = tempfile::tempdir().unwrap();
    let path_var = OsString::from(root.path().join("bin"));
    let mcp = root.path().join("mcp");
    let home = root.path().join("home");
    let spec = ZoneASpec {
        home: Some(&home),
        ..spec(root.path(), &path_var, &["cargo"], &[], Some(&mcp))
    };
    let err = shim_mounts(&spec, &[]).unwrap_err();
    assert!(matches!(err, SandboxError::ShimWithToolchainHome), "{err}");
}

/// A sign-in's callback directory: only the relay writes there, and the
/// zone still shares no network.
#[test]
fn the_callback_directory_is_not_the_programs_to_write() {
    let root = tempfile::tempdir().unwrap();
    let path_var = OsString::from("/usr/bin");
    let callback = root.path().join("callback");
    let mut spec = spec(root.path(), &path_var, &[], &[], None);
    spec.callback_dir = Some(&callback);
    let place = Sandboxes {
        own_program: PathBuf::from("/usr/bin/ruvi-harnessd"),
        service: None,
    };
    let (request, _guard) = place
        .zone_a_request(&spec, OsStr::new("agent"), &[])
        .unwrap();
    let inside = Path::new(crate::ZONE_A_CALLBACK_DIR);
    assert_eq!(request.mounts[inside], Mount::writable(&callback));
    assert!(matches!(request.network, Network::Proxy { .. }));
    assert!(!request.write.iter().any(|path| path == inside));
}
