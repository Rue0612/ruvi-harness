use std::path::Component;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;

use super::*;

fn test_sign_in(data_dir: &Path, agent: &str) -> SignIn {
    let config: BackendConfig = serde_json::from_value(json!({
        "kind": "driver",
        "command": ["/opt/driver"],
        "egress_hosts": ["login.example.com"],
        "sign_in": {
            "name": "Tool",
            "program": "Tool CLI",
            "dir_env": "TOOL_DIR",
            "file": "login",
            "target": ".tool/login",
            "hosts": ["login.example.com"],
        },
    }))
    .unwrap();
    SignIn::new(data_dir, agent, &config, Path::new("/opt/daemon")).unwrap()
}

fn ok_account(name: &str) -> Ended {
    Ended::Well(format!(
        r#"{{"account":{{"name":"{name}","plan":null,"endsAt":null}}}}"#
    ))
}

#[test]
fn an_account_is_read_whatever_its_date_looks_like() {
    for (date, ends_at) in [(r#""2027-01-01""#, Some("2027-01-01")), ("17", None)] {
        let line = format!(r#"{{"account":{{"name":"me","endsAt":{date}}}}}"#);
        let account = serde_json::from_str::<Answer>(&line).unwrap().account;
        assert_eq!(account.unwrap().ends_at.as_deref(), ends_at);
    }
}

#[test]
fn no_agent_name_leaves_the_directory() {
    for name in ["claude", "", ".", "..", "../x", "/etc", "a/b"] {
        let dir = dir_name(name);
        let mut parts = Path::new(&dir).components();
        assert!(matches!(parts.next(), Some(Component::Normal(_))), "{name}");
        assert_eq!(parts.next(), None, "{name}");
    }
    assert_ne!(dir_name("a/b"), dir_name("a%2Fb"));
}

#[test]
fn blocked_probe_on_agent_a_does_not_block_agent_b() {
    let tmp = tempfile::tempdir().unwrap();
    let agent_a = test_sign_in(tmp.path(), "alpha");
    let agent_b = test_sign_in(tmp.path(), "beta");
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    thread::scope(|scope| {
        let first = scope.spawn(move || {
            agent_a.step_with(|| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(ok_account("alpha"))
            })
        });

        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let b_account = agent_b
            .step_with(|| Ok(ok_account("beta")))
            .unwrap()
            .unwrap();
        assert_eq!(b_account.name.as_deref(), Some("beta"));

        release_tx.send(()).unwrap();
        let a_account = first.join().unwrap().unwrap().unwrap();
        assert_eq!(a_account.name.as_deref(), Some("alpha"));
    });
}

#[test]
fn same_agent_name_in_distinct_data_dirs_do_not_contend() {
    let tmp_a = tempfile::tempdir().unwrap();
    let tmp_b = tempfile::tempdir().unwrap();
    let agent_a = test_sign_in(tmp_a.path(), "claude");
    let agent_b = test_sign_in(tmp_b.path(), "claude");
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    thread::scope(|scope| {
        let first = scope.spawn(move || {
            agent_a.step_with(|| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(ok_account("dir-a"))
            })
        });

        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let b_account = agent_b
            .step_with(|| Ok(ok_account("dir-b")))
            .unwrap()
            .unwrap();
        assert_eq!(b_account.name.as_deref(), Some("dir-b"));

        release_tx.send(()).unwrap();
        let a_account = first.join().unwrap().unwrap().unwrap();
        assert_eq!(a_account.name.as_deref(), Some("dir-a"));
    });
}

#[test]
fn concurrent_steps_for_same_agent_serialize() {
    let tmp = tempfile::tempdir().unwrap();
    let sign_in = test_sign_in(tmp.path(), "claude");
    let in_flight = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);

    thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    sign_in
                        .step_with(|| {
                            let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                            peak.fetch_max(now, Ordering::SeqCst);
                            thread::sleep(Duration::from_millis(50));
                            in_flight.fetch_sub(1, Ordering::SeqCst);
                            Ok(ok_account("claude"))
                        })
                        .unwrap()
                })
            })
            .collect();
        for handle in handles {
            assert_eq!(
                handle.join().unwrap().unwrap().name.as_deref(),
                Some("claude")
            );
        }
    });
    assert_eq!(peak.load(Ordering::SeqCst), 1);
}

#[test]
fn lock_key_matches_before_and_after_directory_creation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("sign-in").join("agent-claude");
    let before = lock_key(&dir);
    fs::create_dir_all(&dir).unwrap();
    let after = lock_key(&dir);
    assert_eq!(before, after);
}

#[test]
fn poisoned_per_agent_lock_recovers() {
    let tmp = tempfile::tempdir().unwrap();
    let sign_in = test_sign_in(tmp.path(), "poisoned");
    let poisoned = thread::spawn({
        let sign_in = sign_in.clone();
        move || {
            let _ = sign_in.step_with(|| -> Result<Ended, LaunchError> {
                panic!("simulated panic while holding per-agent lock");
            });
        }
    });
    assert!(poisoned.join().is_err());

    let account = sign_in
        .step_with(|| Ok(ok_account("recovered")))
        .unwrap()
        .unwrap();
    assert_eq!(account.name.as_deref(), Some("recovered"));
}
