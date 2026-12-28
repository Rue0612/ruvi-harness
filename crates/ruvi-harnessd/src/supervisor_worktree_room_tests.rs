//! Unit and regression tests for single-pass eviction accounting and
//! coalesced disk scans in [`Supervisor::make_room`].

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use serde_json::json;

use crate::chats::ChatKey;
use crate::config::HarnessConfig;
use crate::supervisor::Supervisor;
use crate::supervisor_proofs::PROOFS_DIR;
use crate::worktrees::WorktreeStore;

const CHUNK_BYTES: usize = 256 * 1024;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", crate::git::NO_GLOBAL_CONFIG)
        .output()
        .unwrap();
    let problem = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{problem}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct RoomFixture {
    _tmp: tempfile::TempDir,
    sup: Supervisor,
    store: WorktreeStore,
}

struct FinishedWorktree {
    id: String,
    path: PathBuf,
}

impl RoomFixture {
    fn new(max_disk_bytes: u64) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        std::fs::write(repo.join("lib.rs"), "pub fn v() {}\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "*.bin\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--quiet", "-m", "init"]);
        let config = HarnessConfig {
            max_disk_bytes,
            ..HarnessConfig::default()
        };
        let sup = Supervisor::with_config(root.join("data"), config);
        let store = WorktreeStore::open(&repo, sup.collective.data_dir()).unwrap();
        Self {
            _tmp: tmp,
            sup,
            store,
        }
    }

    fn finished_agent(&self, last_used: u64) -> FinishedWorktree {
        let made = self.store.create("claude").unwrap();
        let key = ChatKey::new(self.store.repo_root(), &made.id).unwrap();
        let chat = json!({
            "id": made.id,
            "backend": "claude",
            "sessionId": "s",
            "title": "Done",
            "lastUsed": last_used
        });
        let hold = self.sup.chats.hold(&key).unwrap();
        let chat = serde_json::from_value(chat).unwrap();
        self.sup.chats.store(&hold, &chat).unwrap();
        FinishedWorktree {
            id: made.id,
            path: made.path,
        }
    }

    fn add_proof_payload(&self, wt: &FinishedWorktree, bytes: usize) {
        let dir = self
            .sup
            .agents_dir(&self.store)
            .join(&wt.id)
            .join(PROOFS_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("build.bin"), vec![1; bytes]).unwrap();
    }

    fn with_limit(&mut self, max_disk_bytes: u64) {
        let config = HarnessConfig {
            max_disk_bytes,
            ..HarnessConfig::default()
        };
        self.sup = Supervisor::with_config(self.sup.collective.data_dir(), config);
    }
}

/// Regression test: evicting 4 of 8 finished worktrees performs 1 full scan
/// instead of 5 full scans.
#[test]
fn multi_worktree_eviction_scans_disk_once() {
    let mut fx = RoomFixture::new(u64::MAX);
    let mut worktrees = Vec::new();
    for i in 0_u64..8 {
        let wt = fx.finished_agent(i + 1);
        fx.add_proof_payload(&wt, CHUNK_BYTES);
        worktrees.push(wt);
    }

    let total = fx.sup.own_disk_breakdown().total_bytes;
    let chunk = u64::try_from(CHUNK_BYTES).unwrap();
    // Require evicting 4 worktrees (~4 * CHUNK_BYTES freed) to drop below limit.
    let limit = total.saturating_sub(chunk * 3 + chunk / 2);
    fx.with_limit(limit);

    let before = fx.sup.quotas.disk().scan_count();
    fx.sup.make_room(&fx.store).unwrap();
    let scans = fx.sup.quotas.disk().scan_count() - before;

    assert_eq!(scans, 1, "expected single-pass eviction with 1 scan");
    for wt in &worktrees[..4] {
        assert!(
            !wt.path.exists(),
            "oldest worktree {} should be evicted",
            wt.id
        );
    }
    for wt in &worktrees[4..] {
        assert!(wt.path.exists(), "newer worktree {} should remain", wt.id);
    }
}

/// Hard-link reconciliation triggers at most one verification scan when
/// hard-linked files are shared across removed and remaining directories and
/// the subtracted estimate sits within the shared-inode margin of the limit.
#[test]
fn hard_link_reconciliation_triggers_only_at_budget_boundary() {
    let mut fx = RoomFixture::new(u64::MAX);
    let older = fx.finished_agent(10);
    let newer = fx.finished_agent(20);
    let chunk = u64::try_from(CHUNK_BYTES).unwrap();

    // Unique payload in `older` (freed on eviction) plus a hard-linked file
    // shared between `older` and `newer` (still present after `older` goes).
    std::fs::write(older.path.join("unique.bin"), vec![1; CHUNK_BYTES]).unwrap();
    let shared_src = older.path.join("shared.bin");
    std::fs::write(&shared_src, vec![2; CHUNK_BYTES]).unwrap();
    std::fs::hard_link(&shared_src, newer.path.join("shared.bin")).unwrap();

    let total = fx.sup.own_disk_breakdown().total_bytes;
    // After evicting `older`, remaining is `total - chunk`. Setting `limit`
    // just above `total - chunk` puts the estimate within `shared_margin`
    // (`chunk`) of `limit`.
    let limit = total.saturating_sub(chunk / 2);
    fx.with_limit(limit);

    let before = fx.sup.quotas.disk().scan_count();
    fx.sup.make_room(&fx.store).unwrap();
    let scans = fx.sup.quotas.disk().scan_count() - before;

    assert_eq!(
        scans, 2,
        "expected 1 initial scan + 1 boundary verification scan"
    );
    assert!(!older.path.exists() && newer.path.exists());
}

/// When hard-linked files are shared across removed and remaining directories
/// but the subtracted estimate sits safely outside the shared-inode margin of
/// the limit, no second verification scan is needed.
#[test]
fn hard_link_reconciliation_skips_when_outside_margin() {
    let mut fx = RoomFixture::new(u64::MAX);
    let older = fx.finished_agent(10);
    let newer = fx.finished_agent(20);
    let chunk = u64::try_from(CHUNK_BYTES).unwrap();

    // Large unique payload in `older`, small shared file across `older` & `newer`.
    std::fs::write(older.path.join("unique.bin"), vec![1; CHUNK_BYTES * 2]).unwrap();
    let shared_src = older.path.join("shared.bin");
    std::fs::write(&shared_src, vec![2; 4096]).unwrap();
    std::fs::hard_link(&shared_src, newer.path.join("shared.bin")).unwrap();

    let total = fx.sup.own_disk_breakdown().total_bytes;
    // After evicting `older`, remaining drops by `2 * chunk`. With `limit` at
    // `total - chunk`, the estimate is ~`chunk` below `limit` (far outside the
    // ~4 KiB shared-inode margin).
    let limit = total.saturating_sub(chunk);
    fx.with_limit(limit);

    let before = fx.sup.quotas.disk().scan_count();
    fx.sup.make_room(&fx.store).unwrap();
    let scans = fx.sup.quotas.disk().scan_count() - before;

    assert_eq!(
        scans, 1,
        "should not rescan when outside shared-inode margin"
    );
    assert!(!older.path.exists() && newer.path.exists());
}

/// A launch (`make_room`) arriving while `tell_disk` is mid-scan shares the
/// in-flight scan result instead of running a second full walk.
#[test]
fn make_room_joins_in_flight_tell_disk_scan() {
    let fx = RoomFixture::new(u64::MAX);
    let _wt = fx.finished_agent(1);

    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let started_tx = Mutex::new(Some(started_tx));
    let release_rx = Mutex::new(Some(release_rx));

    fx.sup.quotas.disk().set_leader_hook(Some(Arc::new(move || {
        if let Some(tx) = started_tx.lock().unwrap().take() {
            tx.send(()).unwrap();
        }
        if let Some(rx) = release_rx.lock().unwrap().take() {
            rx.recv().unwrap();
        }
    })));

    let before = fx.sup.quotas.disk().scan_count();
    thread::scope(|scope| {
        let tell_sup = fx.sup.clone();
        let tell = scope.spawn(move || tell_sup.tell_disk());

        started_rx.recv().unwrap();
        let room_sup = fx.sup.clone();
        let room_store = fx.store.clone();
        let room = scope.spawn(move || room_sup.make_room(&room_store));

        thread::sleep(Duration::from_millis(25));
        release_tx.send(()).unwrap();

        tell.join().unwrap();
        room.join().unwrap().unwrap();
    });
    fx.sup.quotas.disk().set_leader_hook(None);

    let scans = fx.sup.quotas.disk().scan_count() - before;
    assert_eq!(
        scans, 1,
        "make_room should reuse in-flight tell_disk scan instead of rescanning"
    );
}
