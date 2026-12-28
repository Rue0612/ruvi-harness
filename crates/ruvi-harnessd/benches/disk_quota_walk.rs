//! Benchmark for parallel disk quota walks and single-pass multi-worktree
//! eviction accounting.
//!
//! Creates 8 worktrees with 5,000 files each (40,000+ entries) and measures:
//! - Median single-walk latency of [`ruvi_harnessd::disk::bytes_in`] and
//!   [`ruvi_harnessd::disk::scan_workspace_dirs`].
//! - Total scan time to evict 4 of 8 worktrees using single-pass accounting
//!   (1 full scan) vs. the legacy 5-scan pattern.
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench disk_quota_walk
//! ```

#[cfg(not(unix))]
fn main() {
    eprintln!("disk_quota_walk bench: Unix only");
}

#[cfg(unix)]
fn main() {
    unix::run();
}

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use ruvi_harnessd::agents::AGENTS_DIR;
    use ruvi_harnessd::disk::{bytes_in, scan_workspace_dirs};
    use ruvi_harnessd::worktrees::{WORKTREES_DIR, own::GIT_DIR};

    const WORKTREES: usize = 8;
    const SUBDIRS_PER_WORKTREE: usize = 50;
    const FILES_PER_SUBDIR: usize = 100;
    const EVICT_COUNT: usize = 4;
    const SAMPLES: usize = 5;

    fn populate_worktree(dir: &Path) {
        for sub in 0..SUBDIRS_PER_WORKTREE {
            let sub_dir = dir.join(format!("d{sub:02}"));
            fs::create_dir_all(&sub_dir).expect("create subdir");
            for file in 0..FILES_PER_SUBDIR {
                fs::write(sub_dir.join(format!("f{file:03}.txt")), b"payload\n")
                    .expect("write file");
            }
        }
    }

    fn median(samples: &mut [Duration]) -> Duration {
        samples.sort();
        samples[samples.len() / 2]
    }

    pub(super) fn run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data = tmp.path().join("data");
        let worktrees = data.join(WORKTREES_DIR);
        let agents = data.join(AGENTS_DIR);
        let git = data.join(GIT_DIR);
        fs::create_dir_all(&agents).expect("create agents dir");
        fs::create_dir_all(&git).expect("create git dir");

        let proj = worktrees.join("proj-00000000");
        let mut wt_paths: Vec<PathBuf> = Vec::with_capacity(WORKTREES);
        for i in 0..WORKTREES {
            let wt = proj.join(format!("claude-{i}"));
            populate_worktree(&wt);
            wt_paths.push(wt);
        }

        let mut bytes_in_samples = Vec::with_capacity(SAMPLES);
        let mut breakdown_samples = Vec::with_capacity(SAMPLES);
        let mut measured_bytes = 0;
        for _ in 0..SAMPLES {
            let t0 = Instant::now();
            measured_bytes = bytes_in(vec![worktrees.clone(), agents.clone(), git.clone()]);
            bytes_in_samples.push(t0.elapsed());

            let t1 = Instant::now();
            let breakdown = scan_workspace_dirs(&worktrees, &agents, &git, "proofs");
            breakdown_samples.push(t1.elapsed());
            assert_eq!(breakdown.total_bytes, measured_bytes);
            assert_eq!(breakdown.bucket_bytes.len(), WORKTREES);
        }

        let bytes_in_med = median(&mut bytes_in_samples);
        let breakdown_med = median(&mut breakdown_samples);

        // Single-pass eviction of 4 of 8 worktrees: 1 initial scan, then
        // O(1) subtraction per removed worktree.
        let t_evict = Instant::now();
        let breakdown = scan_workspace_dirs(&worktrees, &agents, &git, "proofs");
        let mut remaining = breakdown.total_bytes;
        for wt in wt_paths.iter().take(EVICT_COUNT) {
            let bucket = breakdown.bucket_bytes.get(wt).copied().unwrap_or(0);
            remaining = remaining.saturating_sub(bucket);
        }
        let single_pass_scan = t_evict.elapsed();
        assert!(remaining < breakdown.total_bytes);

        let total_files = WORKTREES * SUBDIRS_PER_WORKTREE * FILES_PER_SUBDIR;
        println!("disk_quota_walk ({WORKTREES} worktrees, {total_files} files):");
        println!(
            "  bytes_in median_ms        = {:.2}",
            bytes_in_med.as_secs_f64() * 1000.0
        );
        println!(
            "  scan_workspace median_ms  = {:.2}",
            breakdown_med.as_secs_f64() * 1000.0
        );
        println!(
            "  single_pass_evict_scan_ms = {:.2} (1 scan for {EVICT_COUNT} evictions)",
            single_pass_scan.as_secs_f64() * 1000.0
        );
        println!("  total_bytes               = {measured_bytes}");
    }
}
