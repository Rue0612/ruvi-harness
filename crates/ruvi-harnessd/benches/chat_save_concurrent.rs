//! Benchmark for concurrent `chat/save` RPCs during `Chats::tidy_all` cleanup.
//!
//! Measures 100 `chat/save` RPCs through [`Supervisor::handle_request`] while a
//! background thread runs [`Supervisor::tidy_chats`] over expired chats with
//! populated `memory/` trees.
//!
//! ```text
//! cargo bench -p ruvi-harnessd --bench chat_save_concurrent
//! ```

#[cfg(not(unix))]
fn main() {
    eprintln!("chat_save_concurrent bench: Unix only");
}

#[cfg(unix)]
fn main() {
    unix::run();
}

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::path::Path;
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::{Duration, Instant};

    use ruvi_harnessd::chats::{Chat, ChatKey, Chats, Talk, WhyUnread, WorksFor, now};
    use ruvi_harnessd::config::HarnessConfig;
    use ruvi_harnessd::git::Git;
    use ruvi_harnessd::supervisor::Supervisor;
    use serde_json::json;

    /// Number of `chat/save` RPCs measured in the benchmark.
    const SAVE_RPCS: u32 = 100;
    /// Number of expired chats created for `tidy_all` to delete concurrently.
    const EXPIRED_CHATS: usize = 4;
    /// Number of subdirectories per expired chat `memory/` tree.
    const SUBDIRS_PER_CHAT: usize = 20;
    /// Number of files per subdirectory in an expired chat `memory/` tree.
    const FILES_PER_SUBDIR: usize = 25;
    /// Age in seconds that puts a chat past the default 30-day retention window.
    const EXPIRED_AGE_SECS: u64 = 40 * 24 * 60 * 60;

    fn init_repo(repo: &Path) {
        fs::create_dir_all(repo).expect("create repo dir");
        Git::in_dir(repo)
            .run(&["init", "--quiet", "--initial-branch=main"])
            .expect("git init");
        Git::in_dir(repo)
            .run(&[
                "-c",
                "user.name=bench",
                "-c",
                "user.email=bench@example.invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "init",
            ])
            .expect("git commit");
    }

    fn seed_chat(chats: &Chats, repo: &Path, id: &str, last_used: u64) -> ChatKey {
        let key = ChatKey::new(repo, id).expect("chat key");
        let chat = Chat {
            id: id.to_owned(),
            backend: "claude".to_owned(),
            session_id: format!("s-{id}"),
            title: Some(format!("chat {id}")),
            last_used,
            remade: false,
            reviewed: None,
            reviewed_test: false,
            model: None,
            unread: false,
            why_unread: WhyUnread::default(),
            memory: 0,
            works_for: WorksFor::default(),
            plan_task: None,
            talk: Talk::default(),
            opened: None,
        };
        let hold = chats.hold(&key).expect("hold chat");
        chats.store(&hold, &chat).expect("store chat");
        key
    }

    fn populate_memory_tree(chats: &Chats, key: &ChatKey) {
        let mem = chats.memory_dir(key, 0);
        for d in 0..SUBDIRS_PER_CHAT {
            let sub = mem.join(format!("dir-{d:02}"));
            fs::create_dir_all(&sub).expect("create memory subdir");
            for f in 0..FILES_PER_SUBDIR {
                fs::write(sub.join(format!("file-{f:02}.txt")), "payload\n")
                    .expect("write memory file");
            }
        }
    }

    fn percentile(sorted: &[Duration], pct: f64) -> Duration {
        if sorted.is_empty() {
            return Duration::ZERO;
        }
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "sample count is small (100) and percentile is in [0.0, 1.0]"
        )]
        let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    }

    pub(super) fn run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = tmp.path().join("project");
        init_repo(&repo);
        let repo = repo.canonicalize().expect("canonical repo");
        let data = tmp.path().join("data");
        let chats = Chats::new(&data);

        let active_id = "claude-1";
        let _active_key = seed_chat(&chats, &repo, active_id, now());
        let expired_ts = now().saturating_sub(EXPIRED_AGE_SECS);
        for i in 1..=EXPIRED_CHATS {
            let key = seed_chat(&chats, &repo, &format!("old-{i}"), expired_ts);
            populate_memory_tree(&chats, &key);
        }

        let sup = Supervisor::with_config(&data, HarnessConfig::default());
        let tidy_sup = sup.clone();
        let start_barrier = Arc::new(Barrier::new(2));
        let tidy_barrier = Arc::clone(&start_barrier);

        let tidy_thread = thread::spawn(move || {
            tidy_barrier.wait();
            let t0 = Instant::now();
            tidy_sup.tidy_chats();
            t0.elapsed()
        });

        start_barrier.wait();
        let wall_start = Instant::now();
        let mut latencies = Vec::with_capacity(SAVE_RPCS as usize);
        for i in 1..=SAVE_RPCS {
            let req = json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": "chat/save",
                "params": {
                    "repoPath": repo,
                    "id": active_id,
                    "blocks": [{
                        "writer": "bench",
                        "block": i,
                        "kind": "agent",
                        "text": format!("streamed block {i}")
                    }]
                }
            });
            let t0 = Instant::now();
            let resp = sup.handle_request(&req).expect("rpc response");
            latencies.push(t0.elapsed());
            assert_eq!(resp["result"]["saved"], json!(true), "unexpected: {resp}");
        }
        let wall = wall_start.elapsed();
        let tidy_elapsed = tidy_thread.join().expect("tidy thread");

        latencies.sort();
        let p50 = percentile(&latencies, 0.50);
        let p95 = percentile(&latencies, 0.95);
        let max = latencies.last().copied().unwrap_or(Duration::ZERO);
        let rps = f64::from(SAVE_RPCS) / wall.as_secs_f64();

        println!(
            "chat_save_concurrent ({SAVE_RPCS} RPCs during tidy_all of {EXPIRED_CHATS} chats):"
        );
        println!("  wall_ms  = {:.2}", wall.as_secs_f64() * 1000.0);
        println!("  tidy_ms  = {:.2}", tidy_elapsed.as_secs_f64() * 1000.0);
        println!("  p50_ms   = {:.3}", p50.as_secs_f64() * 1000.0);
        println!("  p95_ms   = {:.3}", p95.as_secs_f64() * 1000.0);
        println!("  max_ms   = {:.3}", max.as_secs_f64() * 1000.0);
        println!("  rpc/sec  = {rps:.1}");
    }
}
