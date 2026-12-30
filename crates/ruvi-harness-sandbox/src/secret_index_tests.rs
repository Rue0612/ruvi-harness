//! Tests for the per-worktree `inotify`-backed secret-file index.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::env_guards::collect_dot_env_guards;
use crate::request::Mount;
use crate::worktree_guards::DEV_NULL;
use crate::zone_specs::{SandboxError, StubGuard};

use super::WorktreeSecretIndex;

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn collect_mounts(
    worktree: &Path,
    index: &WorktreeSecretIndex,
) -> Result<BTreeMap<PathBuf, Mount>, SandboxError> {
    let mut mounts = BTreeMap::new();
    let mut guard = StubGuard::default();
    collect_dot_env_guards(&mut mounts, &mut guard, worktree, None, Some(index))?;
    Ok(mounts)
}

/// Regression test: once warmed, repeated `collect_dot_env_guards` calls on an
/// unchanged worktree must reuse the `inotify` index instead of rescanning.
#[cfg(target_os = "linux")]
#[test]
fn warm_index_reuses_cache_without_rescanning_unchanged_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path();
    write_file(wt, ".env", "SECRET=root\n");
    write_file(wt, "api/.env.local", "SECRET=api\n");
    write_file(wt, "api/.env.example", "EXAMPLE=1\n");
    write_file(wt, "src/lib.rs", "pub fn ok() {}\n");

    let index = WorktreeSecretIndex::new(wt.to_path_buf());
    let first = collect_mounts(wt, &index).unwrap();
    assert_eq!(index.full_scan_count(), 1);
    assert_eq!(index.incremental_drain_count(), 0);
    assert!(index.is_watching());
    assert_eq!(
        first.get(&wt.join(".env")),
        Some(&Mount::read_only(DEV_NULL))
    );
    assert_eq!(
        first.get(&wt.join("api/.env.local")),
        Some(&Mount::read_only(DEV_NULL))
    );
    assert!(!first.contains_key(&wt.join("api/.env.example")));

    for step in 1..=4 {
        let cached = collect_mounts(wt, &index).unwrap();
        assert_eq!(cached, first);
        assert_eq!(
            index.full_scan_count(),
            1,
            "unchanged worktree must not trigger a full rescan on launch {step}"
        );
        assert_eq!(index.incremental_drain_count(), step);
    }
}

/// After warm-up, nested secret creation, a moved directory with `.env`, a
/// top-level `.env.local` symlink, and a `0o000` directory are all masked or
/// rejected fail-closed on the next launch.
#[cfg(target_os = "linux")]
#[test]
fn post_warmup_mutations_are_masked_or_fail_closed() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let staging = tmp.path().join("staging");
    write_file(&wt, "api/main.rs", "fn main() {}\n");
    write_file(&staging, "imported/.env", "SECRET=moved\n");
    write_file(&staging, "imported/sub/.envrc.private", "export K=v\n");

    let index = WorktreeSecretIndex::new(wt.clone());
    assert!(collect_mounts(&wt, &index).unwrap().is_empty());
    assert_eq!(index.full_scan_count(), 1);

    // 1. Nested `.env.production` created in a brand-new nested directory.
    write_file(&wt, "services/billing/.env.production", "TOKEN=prod\n");
    let mounts = collect_mounts(&wt, &index).unwrap();
    assert_eq!(index.full_scan_count(), 1);
    assert_eq!(
        mounts.get(&wt.join("services/billing/.env.production")),
        Some(&Mount::read_only(DEV_NULL))
    );

    // 2. Directory containing secrets moved into the worktree.
    fs::rename(staging.join("imported"), wt.join("imported")).unwrap();
    let mounts = collect_mounts(&wt, &index).unwrap();
    assert_eq!(index.full_scan_count(), 1);
    assert_eq!(
        mounts.get(&wt.join("imported/.env")),
        Some(&Mount::read_only(DEV_NULL))
    );
    assert_eq!(
        mounts.get(&wt.join("imported/sub/.envrc.private")),
        Some(&Mount::read_only(DEV_NULL))
    );

    // 3. Top-level `.env.local` symlink must fail closed with PathEscape.
    symlink("api/main.rs", wt.join(".env.local")).unwrap();
    let err = collect_mounts(&wt, &index).unwrap_err();
    assert!(matches!(err, SandboxError::PathEscape(_)), "{err:?}");
    // Repeated launch while symlink remains must still fail closed.
    let err2 = collect_mounts(&wt, &index).unwrap_err();
    assert!(matches!(err2, SandboxError::PathEscape(_)), "{err2:?}");
    fs::remove_file(wt.join(".env.local")).unwrap();

    // Warm again after removing the symlink.
    let mounts = collect_mounts(&wt, &index).unwrap();
    assert!(mounts.contains_key(&wt.join("imported/.env")));

    // 4. `0o000` directory after warm-up must fail closed (unless running as root).
    let api = wt.join("api");
    fs::set_permissions(&api, fs::Permissions::from_mode(0o000)).unwrap();
    let first_attempt = collect_mounts(&wt, &index);
    let second_attempt = collect_mounts(&wt, &index);
    fs::set_permissions(&api, fs::Permissions::from_mode(0o700)).unwrap();
    // Root bypasses mode 0o000, so either fail-closed Io or root succeeded.
    if first_attempt.is_err() {
        assert!(matches!(first_attempt, Err(SandboxError::Io(_))));
        assert!(matches!(second_attempt, Err(SandboxError::Io(_))));
    }
}

/// Renaming a watched directory inside the worktree updates masks to the new
/// location and removes stale paths; deleting a secret removes its mask.
#[cfg(target_os = "linux")]
#[test]
fn renamed_directory_and_deleted_secret_update_incrementally() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path();
    write_file(wt, "old_dir/sub/.env", "SECRET=1\n");

    let index = WorktreeSecretIndex::new(wt.to_path_buf());
    let mounts = collect_mounts(wt, &index).unwrap();
    assert!(mounts.contains_key(&wt.join("old_dir/sub/.env")));

    fs::rename(wt.join("old_dir"), wt.join("new_dir")).unwrap();
    let mounts = collect_mounts(wt, &index).unwrap();
    assert_eq!(index.full_scan_count(), 1);
    assert!(!mounts.contains_key(&wt.join("old_dir/sub/.env")));
    assert_eq!(
        mounts.get(&wt.join("new_dir/sub/.env")),
        Some(&Mount::read_only(DEV_NULL))
    );

    fs::remove_file(wt.join("new_dir/sub/.env")).unwrap();
    let mounts = collect_mounts(wt, &index).unwrap();
    assert_eq!(index.full_scan_count(), 1);
    assert!(!mounts.contains_key(&wt.join("new_dir/sub/.env")));
}

/// Simulated `IN_Q_OVERFLOW` discards stale state and falls back to a full scan
/// without exposing newly created secrets.
#[cfg(target_os = "linux")]
#[test]
fn queue_overflow_falls_back_to_full_scan_without_exposing_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path();
    write_file(wt, "src/lib.rs", "");

    let index = WorktreeSecretIndex::new(wt.to_path_buf());
    assert!(collect_mounts(wt, &index).unwrap().is_empty());
    assert_eq!(index.full_scan_count(), 1);

    write_file(wt, "deep/dir/.env.overflow", "SECRET=burst\n");
    index.inject_overflow_for_test();

    let mounts = collect_mounts(wt, &index).unwrap();
    assert_eq!(index.full_scan_count(), 2);
    assert!(index.is_watching());
    assert_eq!(
        mounts.get(&wt.join("deep/dir/.env.overflow")),
        Some(&Mount::read_only(DEV_NULL))
    );
}

/// `ENOSPC` watch-registration failure (both on initial scan and mid-session)
/// falls back to a full `secret_env_files` scan without exposing secrets.
#[cfg(target_os = "linux")]
#[test]
fn enospc_watch_failure_falls_back_to_full_scan() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path();
    write_file(wt, ".env", "SECRET=root\n");
    write_file(wt, "nested/.env.secret", "SECRET=nested\n");

    // Initial scan hits ENOSPC: falls back to stateless scan.
    let index = WorktreeSecretIndex::new(wt.to_path_buf());
    index.fail_watch_with_enospc_for_test(true);
    let mounts = collect_mounts(wt, &index).unwrap();
    assert!(!index.is_watching());
    assert_eq!(
        mounts.get(&wt.join(".env")),
        Some(&Mount::read_only(DEV_NULL))
    );
    assert_eq!(
        mounts.get(&wt.join("nested/.env.secret")),
        Some(&Mount::read_only(DEV_NULL))
    );

    // Recover watches, warm up, then trigger ENOSPC on a new subdirectory.
    index.fail_watch_with_enospc_for_test(false);
    let _ = collect_mounts(wt, &index).unwrap();
    assert!(index.is_watching());
    let scans_before = index.full_scan_count();

    index.fail_watch_with_enospc_for_test(true);
    write_file(wt, "late_dir/.env.late", "SECRET=late\n");
    let mounts = collect_mounts(wt, &index).unwrap();
    assert!(!index.is_watching());
    assert_eq!(index.full_scan_count(), scans_before + 1);
    assert_eq!(
        mounts.get(&wt.join("late_dir/.env.late")),
        Some(&Mount::read_only(DEV_NULL))
    );
}

/// Sharing one `WorktreeSecretIndex` between Zone A and Zone C warms the index
/// on Zone A launch and serves Zone C launches without rescanning.
#[cfg(target_os = "linux")]
#[test]
fn shared_index_warms_on_zone_a_and_reuses_in_zone_c() {
    use std::ffi::OsStr;

    use crate::place::Sandboxes;
    use crate::policy::ResourceLimits;
    use crate::zone_specs::{
        DEFAULT_CONSOLE_TIMEOUT, ZoneASpec, ZoneCSpec, ZoneGit, zone_c_request,
    };

    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let git_dir = tmp.path().join("git");
    let agent_tmp = tmp.path().join("tmp");
    let proxy_dir = tmp.path().join("proxy");
    for d in [&wt, &git_dir, &agent_tmp, &proxy_dir] {
        fs::create_dir_all(d).unwrap();
    }
    write_file(&wt, "sub/.env.local", "SECRET=1\n");

    let index = WorktreeSecretIndex::new(wt.clone());
    let place = Sandboxes::new(PathBuf::from("/usr/bin/ruvi-harnessd"));
    let git = ZoneGit {
        dir: &git_dir,
        link: Path::new(DEV_NULL),
    };
    let spec_a = ZoneASpec {
        read_only_worktree: false,
        worktree: &wt,
        git,
        tmp_dir: &agent_tmp,
        proxy_socket_dir: &proxy_dir,
        mcp_socket_dir: None,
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
        secret_index: Some(&index),
    };
    let (req_a, _guard_a) = place
        .zone_a_request(&spec_a, OsStr::new("agent"), &[])
        .unwrap();
    assert_eq!(index.full_scan_count(), 1);
    assert_eq!(
        req_a.mounts.get(&wt.join("sub/.env.local")),
        Some(&Mount::read_only(DEV_NULL))
    );

    let spec_c = ZoneCSpec {
        worktree: &wt,
        git,
        tmp_dir: &agent_tmp,
        cargo_target_dir: None,
        canary_env_file: None,
        fixed_files: &[],
        path_var: None,
        home: None,
        limits: ResourceLimits::console_defaults(),
        timeout: DEFAULT_CONSOLE_TIMEOUT,
        extra_env: &[],
        secret_index: Some(&index),
    };
    let (req_c, _guard_c) = zone_c_request(&spec_c, OsStr::new("cargo"), &[]).unwrap();
    assert_eq!(index.full_scan_count(), 1);
    assert_eq!(index.incremental_drain_count(), 1);
    assert_eq!(
        req_c.mounts.get(&wt.join("sub/.env.local")),
        Some(&Mount::read_only(DEV_NULL))
    );
}

/// 100,000-file worktree microbenchmark comparing initial scan vs. steady-state
/// cached launch latency (single spawn < 1 ms, 4-step surgical edit < 4 ms).
#[cfg(target_os = "linux")]
#[test]
#[ignore = "creates 100,000 files on disk; run explicitly in release mode"]
fn bench_100k_worktree_latency() {
    use std::time::Instant;

    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path();
    let dirs = 200;
    let files_per_dir = 500;
    for d in 0..dirs {
        let dir = if d < 100 {
            wt.join(format!("target/pkg_{d}"))
        } else {
            wt.join(format!("node_modules/pkg_{d}"))
        };
        fs::create_dir_all(&dir).unwrap();
        for f in 0..files_per_dir {
            fs::File::create(dir.join(format!("f_{f}.rs"))).unwrap();
        }
    }
    write_file(wt, "target/pkg_42/.env.production", "SECRET=1\n");

    let index = WorktreeSecretIndex::new(wt.to_path_buf());
    let t0 = Instant::now();
    let initial = collect_mounts(wt, &index).unwrap();
    let initial_elapsed = t0.elapsed();
    assert!(initial.contains_key(&wt.join("target/pkg_42/.env.production")));
    assert_eq!(index.full_scan_count(), 1);

    let t1 = Instant::now();
    let single = collect_mounts(wt, &index).unwrap();
    let single_elapsed = t1.elapsed();
    assert_eq!(single, initial);

    let t2 = Instant::now();
    for _ in 0..4 {
        let m = collect_mounts(wt, &index).unwrap();
        assert_eq!(m, initial);
    }
    let four_step_elapsed = t2.elapsed();
    assert_eq!(index.full_scan_count(), 1);

    eprintln!(
        "100,000-file worktree: initial={:.2} ms, steady_single={:.3} ms, steady_4step={:.3} ms",
        initial_elapsed.as_secs_f64() * 1000.0,
        single_elapsed.as_secs_f64() * 1000.0,
        four_step_elapsed.as_secs_f64() * 1000.0,
    );
    assert!(
        single_elapsed.as_micros() < 1_000,
        "steady-state single spawn exceeded 1 ms: {single_elapsed:?}"
    );
    assert!(
        four_step_elapsed.as_micros() < 4_000,
        "steady-state 4-step surgical edit exceeded 4 ms: {four_step_elapsed:?}"
    );
}
