//! Before-and-after benchmark comparing `home/facts` against the legacy
//! multi-RPC sequence on a real repository with 50 saved chats and 10 worktrees.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ruvi_harnessd::chats::{Chat, ChatKey, Chats, Talk, WhyUnread, WorksFor, now};
use ruvi_harnessd::config::HarnessConfig;
use ruvi_harnessd::socket::{DEFAULT_SOCKET_NAME, DaemonSocket};
use ruvi_harnessd::supervisor::Supervisor;
use ruvi_harnessd::worktrees::WorktreeStore;
use serde_json::Value;

use super::{Place, facts, legacy_facts};
use crate::daemon::DaemonClient;
use crate::home::About;
use crate::other_ruvis::OtherRuvis;

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn serve_counting(socket: std::path::PathBuf, sup: Supervisor) -> Arc<AtomicUsize> {
    let listener = DaemonSocket::bind(socket).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&count);
    std::thread::spawn(move || {
        while let Ok(mut stream) = listener.accept() {
            seen.fetch_add(1, Ordering::Relaxed);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok()
                && let Ok(request) = serde_json::from_str::<Value>(&line)
                && let Some(reply) = sup.handle_request(&request)
            {
                let _ = writeln!(stream, "{reply}");
            }
        }
    });
    count
}

#[test]
fn home_facts_benchmark_50_chats_10_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("project");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &repo,
        &[
            "-c",
            "user.name=bench",
            "-c",
            "user.email=bench@example.invalid",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    let repo = repo.canonicalize().unwrap();
    let data = tmp.path().join("data");
    let sup = Supervisor::with_config(data.clone(), HarnessConfig::default());
    let chats = Chats::new(&data);

    for idx in 1..=50 {
        let id = format!("claude-{idx}");
        let key = ChatKey::new(&repo, &id).unwrap();
        let chat = Chat {
            id,
            backend: "claude".to_owned(),
            session_id: format!("s-{idx}"),
            title: Some(format!("Task {idx}")),
            last_used: now(),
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
        chats.store(&chats.hold(&key).unwrap(), &chat).unwrap();
    }

    let store = WorktreeStore::open(&repo, &data).unwrap();
    for _ in 0..10 {
        store.create("codex").unwrap();
    }

    let socket = tmp.path().join(DEFAULT_SOCKET_NAME);
    let connections = serve_counting(socket.clone(), sup);
    let place = Place {
        root: Some(repo),
        data_dir: tmp.path().to_owned(),
        socket: socket.into(),
        others: OtherRuvis::default(),
    };

    // Warm up repo_cache once before timing.
    let warmup = facts(&place, About::Agent).unwrap();
    assert_eq!((warmup.chats, warmup.worktrees), (Some(50), Some(10)));

    let iterations = 10;

    connections.store(0, Ordering::Relaxed);
    let t_new = Instant::now();
    for _ in 0..iterations {
        let got = facts(&place, About::Agent).unwrap();
        assert_eq!((got.chats, got.worktrees), (Some(50), Some(10)));
    }
    let new_elapsed = t_new.elapsed();
    let new_rpcs = connections.load(Ordering::Relaxed);

    connections.store(0, Ordering::Relaxed);
    let client = DaemonClient::new(&place.socket);
    let t_old = Instant::now();
    for _ in 0..iterations {
        let got = legacy_facts(&client, &place, About::Agent).unwrap();
        assert_eq!((got.chats, got.worktrees), (Some(50), Some(10)));
    }
    let old_elapsed = t_old.elapsed();
    let old_rpcs = connections.load(Ordering::Relaxed);

    eprintln!(
        "home_facts benchmark ({iterations} runs, 50 chats, 10 worktrees): \
         new={new_elapsed:?} ({new_rpcs} RPCs), legacy={old_elapsed:?} ({old_rpcs} RPCs)"
    );
    assert_eq!(new_rpcs, iterations, "home_facts::facts must issue 1 RPC");
    assert_eq!(old_rpcs, iterations * 9, "legacy path issues 9 RPCs");
    assert!(
        new_elapsed < old_elapsed,
        "expected home/facts ({new_elapsed:?}) to be faster than legacy ({old_elapsed:?})"
    );
}
