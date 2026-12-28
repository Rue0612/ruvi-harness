//! Unit tests for disk usage measurement, parallel hard-link deduplication,
//! per-worktree breakdown, and single-flight scan coalescing.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

use super::*;
use crate::disk_accounting::EvictionAccounting;

const FILE_BYTES: usize = 1 << 20;

#[test]
fn counts_each_file_once_and_follows_no_link() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, outside) = (tmp.path().join("in"), tmp.path().join("out"));
    std::fs::create_dir_all(dir.join("deep")).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let file = dir.join("deep/file");
    for path in [&file, &outside.join("file")] {
        std::fs::write(path, vec![1; FILE_BYTES]).unwrap();
    }
    std::fs::hard_link(&file, dir.join("again")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();

    let file_bytes = u64::try_from(FILE_BYTES).unwrap();
    let bytes = bytes_in(vec![dir, tmp.path().join("missing")]);
    assert!((file_bytes..file_bytes * 2).contains(&bytes), "{bytes}");
}

#[test]
fn each_service_knows_what_the_others_use() {
    let tmp = tempfile::tempdir().unwrap();
    let shared = SharedDir::new(tmp.path());
    let of = |name: &str| DiskUse::new(&shared, Path::new(name));
    let (one, other) = (of("/data/projects/one"), of("/data/projects/two"));
    assert_eq!(one.elsewhere().unwrap(), 0);
    one.tell(5).unwrap();
    other.tell(70).unwrap();
    other.tell(7).unwrap();
    assert_eq!(one.elsewhere().unwrap(), 7);
    assert_eq!(other.elsewhere().unwrap(), 5);
    assert_eq!(of("/elsewhere/two").elsewhere().unwrap(), 12);

    // Then nobody knows how much is left.
    std::fs::write(tmp.path().join("disk/x.bytes"), "-1").unwrap();
    assert!(one.elsewhere().is_err());
}

#[test]
fn a_folder_with_the_longest_name_is_told_about() {
    let tmp = tempfile::tempdir().unwrap();
    let shared = SharedDir::new(tmp.path());
    let of = |name: &str| DiskUse::new(&shared, &tmp.path().join(name.repeat(255)));
    of("d").tell(3).unwrap();
    of("e").tell(4).unwrap();
    assert_eq!(of("d").elsewhere().unwrap(), 4);
}

#[test]
fn parallel_bytes_in_deduplicates_hard_links_across_many_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("worktrees/proj");
    let mut dirs = Vec::new();
    let shared_src = root.join("wt-0/shared.bin");
    std::fs::create_dir_all(shared_src.parent().unwrap()).unwrap();
    std::fs::write(&shared_src, vec![7; FILE_BYTES]).unwrap();
    dirs.push(root.join("wt-0"));

    for i in 1..8 {
        let dir = root.join(format!("wt-{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::hard_link(&shared_src, dir.join("shared.bin")).unwrap();
        dirs.push(dir);
    }

    let file_bytes = u64::try_from(FILE_BYTES).unwrap();
    let via_root = bytes_in(vec![tmp.path().join("worktrees")]);
    let via_children = bytes_in(dirs);
    assert!(
        (file_bytes..file_bytes * 2).contains(&via_root),
        "shared file counted more than once: {via_root}"
    );
    assert!(
        (file_bytes..file_bytes * 2).contains(&via_children),
        "shared file counted more than once: {via_children}"
    );
}

#[test]
fn scan_workspace_dirs_tracks_worktrees_proofs_and_shared_inodes() {
    let tmp = tempfile::tempdir().unwrap();
    let worktrees = tmp.path().join("worktrees");
    let agents = tmp.path().join("agents");
    let git = tmp.path().join("git");

    let wt_a = worktrees.join("proj/agent-1");
    let wt_b = worktrees.join("proj/agent-2");
    let proof_a = agents.join("proj/agent-1/proofs");
    std::fs::create_dir_all(&wt_a).unwrap();
    std::fs::create_dir_all(&wt_b).unwrap();
    std::fs::create_dir_all(&proof_a).unwrap();
    std::fs::create_dir_all(&git).unwrap();

    let file_bytes = u64::try_from(FILE_BYTES).unwrap();
    std::fs::write(wt_a.join("only_a"), vec![1; FILE_BYTES]).unwrap();
    std::fs::write(proof_a.join("build"), vec![2; FILE_BYTES]).unwrap();
    let shared = wt_a.join("shared");
    std::fs::write(&shared, vec![3; FILE_BYTES]).unwrap();
    std::fs::hard_link(&shared, wt_b.join("shared")).unwrap();

    let breakdown = scan_workspace_dirs(&worktrees, &agents, &git, "proofs");
    let direct = bytes_in(vec![worktrees.clone(), agents.clone(), git.clone()]);
    assert_eq!(breakdown.total_bytes, direct);

    let mut acct = EvictionAccounting::new(&breakdown);
    acct.remove_bucket(&wt_a);
    acct.remove_bucket(&proof_a);
    // `shared` still lives in `wt_b`, so remaining bytes are ~1 MiB and margin is ~1 MiB.
    assert!(
        (file_bytes..file_bytes * 2).contains(&acct.estimated_own_bytes()),
        "expected ~1 MiB remaining, got {}",
        acct.estimated_own_bytes()
    );
    assert!(
        acct.shared_margin() >= file_bytes,
        "expected shared margin >= 1 MiB, got {}",
        acct.shared_margin()
    );

    // Removing `wt_b` releases the shared inode too; margin drops to 0.
    acct.remove_bucket(&wt_b);
    assert!(acct.estimated_own_bytes() < file_bytes);
    assert_eq!(acct.shared_margin(), 0);
}

#[test]
fn single_flight_coalesces_concurrent_scans_without_caching_after_completion() {
    let tmp = tempfile::tempdir().unwrap();
    let shared = SharedDir::new(tmp.path());
    let disk = DiskUse::new(&shared, tmp.path());
    let ran = Arc::new(AtomicUsize::new(0));
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let (first, second) = thread::scope(|scope| {
        let d1 = disk.clone();
        let r1 = Arc::clone(&ran);
        let h1 = scope.spawn(move || {
            d1.measure(|| {
                r1.fetch_add(1, Ordering::SeqCst);
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                DiskBreakdown {
                    total_bytes: 42,
                    ..DiskBreakdown::default()
                }
            })
        });

        started_rx.recv().unwrap();
        let d2 = disk.clone();
        let r2 = Arc::clone(&ran);
        let h2 = scope.spawn(move || {
            d2.measure(|| {
                r2.fetch_add(1, Ordering::SeqCst);
                DiskBreakdown {
                    total_bytes: 99,
                    ..DiskBreakdown::default()
                }
            })
        });

        // Give waiter a moment to enter the condvar wait before releasing leader.
        thread::sleep(std::time::Duration::from_millis(20));
        release_tx.send(()).unwrap();
        (h1.join().unwrap(), h2.join().unwrap())
    });

    assert_eq!(ran.load(Ordering::SeqCst), 1);
    assert_eq!(disk.scan_count(), 1);
    assert_eq!(first.generation, second.generation);
    assert_eq!(first.breakdown.total_bytes, 42);
    assert_eq!(second.breakdown.total_bytes, 42);

    // A subsequent call after completion must run a fresh scan (no persistent cache).
    let third = disk.measure(|| {
        ran.fetch_add(1, Ordering::SeqCst);
        DiskBreakdown {
            total_bytes: 77,
            ..DiskBreakdown::default()
        }
    });
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    assert_eq!(disk.scan_count(), 2);
    assert_eq!(third.breakdown.total_bytes, 77);
}
