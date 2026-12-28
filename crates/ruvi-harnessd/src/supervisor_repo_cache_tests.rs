//! Regression, invalidation, concurrency, and instrumentation tests for
//! [`RepoRootCache`], [`crate::supervisor::Supervisor::open_store`], and
//! per-repository `own` locking.

use std::fs;
use std::io::Write as _;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::backend::{
    AgentBackend, BackendCapabilities, BackendError, CancelHandle, PromptRequest, SessionHandle,
    SessionOpenRequest, TurnHooks, TurnReport,
};
use crate::supervisor::{REVIEW_ERROR, WORKTREE_ERROR};
use crate::test_agent::fixture;
use crate::worktrees::{WorktreeStore, own};

/// Minimal backend that completes every turn immediately without I/O.
struct InstantBackend;

impl AgentBackend for InstantBackend {
    fn provider_id(&self) -> &'static str {
        "instant"
    }

    fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn open_session(&mut self, _: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn cancel_handle(&mut self, _: &str) -> Result<CancelHandle, BackendError> {
        Err(BackendError::TransportClosed)
    }

    fn shutdown(&mut self) -> Result<(), BackendError> {
        Ok(())
    }

    fn send_prompt_hooked(
        &mut self,
        _: &PromptRequest,
        _: &mut dyn TurnHooks,
    ) -> Result<TurnReport, BackendError> {
        Ok(TurnReport::default())
    }
}

#[test]
fn steady_state_worktree_list_review_prepare_and_agent_prompt_hit_cache() {
    let fx = fixture();
    let _slot = fx.attach_working_agent(Box::new(InstantBackend));
    assert_eq!(fx.sup.repo_cache.open_count(), 0);

    // Cold open via worktree/list populates the cache.
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 1);
    assert_eq!(fx.sup.repo_cache.len(), 1);

    // Steady-state worktree/list, review/prepare, and agent/prompt must not
    // re-open WorktreeStore.
    for _ in 0..3 {
        assert!(fx.call("worktree/list", &Value::Null).is_ok());
        let prepared = fx.call("review/prepare", &Value::Null);
        assert!(
            prepared.is_ok() || prepared == Err(REVIEW_ERROR),
            "review/prepare failed unexpectedly: {prepared:?}"
        );
        let prompted = fx.call("agent/prompt", &json!({ "prompt": "hi" }));
        assert!(prompted.is_ok(), "agent/prompt failed: {prompted:?}");
    }
    assert_eq!(
        fx.sup.repo_cache.open_count(),
        1,
        "steady-state worktree/list, review/prepare, and agent/prompt must trigger 0 opens"
    );
}

#[test]
fn editing_config_synced_files_alternates_or_removing_common_dir_invalidates_cache() {
    let fx = fixture();
    let git_dir = fx.repo.join(".git");

    // Cold open.
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 1);
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 1);

    let store = fx.sup.open_store(&fx.repo).unwrap();
    let common_dir = store.common_dir().to_path_buf();
    assert_eq!(fx.sup.repo_cache.open_count(), 1);

    // 1. Editing `.git/config` invalidates cache.
    let mut cfg = fs::OpenOptions::new()
        .append(true)
        .open(git_dir.join("config"))
        .unwrap();
    writeln!(cfg, "\n# benign comment").unwrap();
    cfg.sync_all().unwrap();
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 2);

    // 2. Editing `.git/info/exclude` invalidates cache and syncs to common_dir.
    fs::write(git_dir.join("info/exclude"), "*.tmp-cache-test\n").unwrap();
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 3);
    assert!(
        fs::read_to_string(common_dir.join("info/exclude"))
            .unwrap()
            .contains("*.tmp-cache-test")
    );

    // 3. Editing `.git/info/attributes` invalidates cache and syncs to common_dir.
    fs::write(git_dir.join("info/attributes"), "*.bin binary\n").unwrap();
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 4);
    assert!(
        fs::read_to_string(common_dir.join("info/attributes"))
            .unwrap()
            .contains("*.bin binary")
    );

    // 4. Editing `.git/shallow` invalidates cache.
    fs::write(git_dir.join("shallow"), "not-a-commit\n").unwrap();
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 5);

    // 5. Adding `.git/objects/info/alternates` invalidates cache and is refused.
    let alternates = git_dir.join("objects/info/alternates");
    fs::create_dir_all(alternates.parent().unwrap()).unwrap();
    fs::write(&alternates, "/nonexistent/objects\n").unwrap();
    assert_eq!(fx.call("worktree/list", &Value::Null), Err(WORKTREE_ERROR));
    assert_eq!(fx.sup.repo_cache.open_count(), 6);
    assert_eq!(fx.sup.repo_cache.len(), 0);
    fs::remove_file(&alternates).unwrap();

    // Re-populate cache.
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 7);
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 7);

    // 6. Removing `<common_dir>` invalidates cache and recreates it on next open.
    fs::remove_dir_all(&common_dir).unwrap();
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 8);
    assert!(common_dir.is_dir());
}

#[test]
fn per_repository_own_lock_does_not_block_unrelated_repo() {
    let fx_a = fixture();
    let fx_b = fixture();

    let store_a = fx_a.sup.open_store(&fx_a.repo).unwrap();
    let lock_a = own::repo_lock_for_test(store_a.common_dir());
    let _held_a = lock_a.lock().unwrap();

    // Same repo lock is contended.
    assert!(
        own::repo_lock_for_test(store_a.common_dir())
            .try_lock()
            .is_err()
    );

    // Unrelated repo B can run `prepare`, `copy_start` (`create`), and `keep`
    // (`checkpoint`) without waiting on repo A's lock.
    let repo_b = fx_b.repo.clone();
    let data_b = fx_b.sup.collective.data_dir().to_path_buf();
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let store_b = WorktreeStore::open(&repo_b, &data_b).unwrap();
        let wt = store_b.create("claude").unwrap();
        fs::write(wt.path.join("hello.txt"), "world\n").unwrap();
        let identity = crate::worktrees::Identity {
            name: "test".to_owned(),
            email: "test@example.invalid".to_owned(),
        };
        let commit = store_b.checkpoint(&wt.id, "checkpoint", &identity).unwrap();
        assert!(commit.is_some());
        done_tx.send(()).unwrap();
    });

    assert!(
        done_rx.recv_timeout(Duration::from_secs(10)).is_ok(),
        "holding own lock for repo A must not block prepare/copy_start/keep for repo B"
    );
    worker.join().unwrap();
}

#[test]
fn steady_state_latency_and_open_count_instrumentation() {
    let fx = fixture();
    let _slot = fx.attach_working_agent(Box::new(InstantBackend));

    // Measure uncached cold WorktreeStore::open (4 git subprocesses).
    let cold_start = Instant::now();
    let _ = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
    let cold_open = cold_start.elapsed();

    // Populate supervisor cache via worktree/list.
    assert!(fx.call("worktree/list", &Value::Null).is_ok());
    assert_eq!(fx.sup.repo_cache.open_count(), 1);

    // Measure steady-state cached open_store across 10 calls.
    let cached_start = Instant::now();
    for _ in 0..10 {
        let _ = fx.sup.open_store(&fx.repo).unwrap();
    }
    let cached_per_call = cached_start.elapsed() / 10;

    // Measure steady-state agent/prompt turn.
    let opens_before = fx.sup.repo_cache.open_count();
    let turn_start = Instant::now();
    assert!(
        fx.call("agent/prompt", &json!({ "prompt": "ping" }))
            .is_ok()
    );
    let turn_elapsed = turn_start.elapsed();
    let opens_during_turn = fx.sup.repo_cache.open_count() - opens_before;

    eprintln!(
        "instrumentation: cold_open={cold_open:?}, cached_open_store={cached_per_call:?}, \
         agent_prompt_turn={turn_elapsed:?}, opens_during_turn={opens_during_turn}"
    );
    assert_eq!(opens_during_turn, 0);
    assert_eq!(fx.sup.repo_cache.open_count(), 1);
}
