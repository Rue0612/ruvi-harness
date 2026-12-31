//! Benchmark for `WorktreeStore::work_since` on a large dirty worktree.
//!
//! Run manually with:
//! `cargo test -p ruvi-harnessd --test work_since_bench -- --ignored --nocapture`

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use ruvi_harnessd::git::NO_GLOBAL_CONFIG;
use ruvi_harnessd::worktrees::WorktreeStore;

const TRACKED_FILES: usize = 10_000;
const DIRTY_FILES: usize = 5;
const DIRTY_FILE_BYTES: usize = 10 * 1024 * 1024;

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=bench",
            "-c",
            "user.email=bench@example.invalid",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", NO_GLOBAL_CONFIG)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    let mut total = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            total += dir_size(&entry.path());
        }
    }
    total
}

#[test]
#[ignore = "large-repo benchmark; run with -- --ignored --nocapture"]
fn benchmark_work_since_large_dirty_worktree() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    let data = tmp.path().join("data");
    fs::create_dir_all(&repo).expect("create repo");
    run_git(&repo, &["init", "--quiet", "--initial-branch=main"]);

    // Create 10,000 tracked files across 100 directories.
    for dir_idx in 0..100 {
        let sub = repo.join(format!("pkg_{dir_idx:03}"));
        fs::create_dir_all(&sub).expect("create subdir");
        for file_idx in 0..(TRACKED_FILES / 100) {
            fs::write(
                sub.join(format!("mod_{file_idx:03}.rs")),
                format!("pub fn f_{dir_idx}_{file_idx}() -> usize {{ {file_idx} }}\n"),
            )
            .expect("write tracked file");
        }
    }
    run_git(&repo, &["add", "--all"]);
    run_git(&repo, &["commit", "--quiet", "-m", "initial 10k files"]);

    let store = WorktreeStore::open(&repo, &data).expect("open store");
    let agent = store.create("bench").expect("create worktree");
    let head = store.tip(&agent.path).expect("tip");
    let base = store.tree_of(&head).expect("tree_of");
    let record = store.git_dir_of(&agent).expect("git_dir_of");

    // Write 50 MB of uncommitted files (5 x 10 MB) + 1 modified tracked file.
    let mut payload = vec![0_u8; DIRTY_FILE_BYTES];
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    for chunk in payload.chunks_mut(8) {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        chunk.copy_from_slice(&state.to_le_bytes());
    }
    for idx in 0..DIRTY_FILES {
        fs::write(agent.path.join(format!("dirty_{idx}.bin")), &payload).expect("write dirty file");
    }
    fs::write(
        agent.path.join("pkg_000/mod_000.rs"),
        "pub fn f_0_0() -> usize { 42 }\n",
    )
    .expect("modify tracked file");

    let index_bytes = dir_size(&record.join("index"));
    eprintln!("BENCH_START index_bytes={index_bytes}");
    let start = Instant::now();
    let work = store.work_since(&agent.id, &base).expect("work_since");
    let elapsed = start.elapsed();
    let look_bytes = dir_size(&record.join("objects.look"));
    let next_index_bytes = dir_size(&record.join("index.next"));
    eprintln!(
        "BENCH_END elapsed_ms={:.2} changed={} look_bytes_after={look_bytes} next_index_bytes_after={next_index_bytes}",
        elapsed.as_secs_f64() * 1000.0,
        work.changed.len()
    );
    assert_eq!(work.changed.len(), DIRTY_FILES + 1);
}
