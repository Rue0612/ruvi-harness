//! Tests of a review that nobody waits for stop, and a review tested again on
//! the same files uses its own result (`docs/test-proofs-design.md` §7). Needs
//! Ruvi's service, cargo, clippy and rustfmt, so it runs in Linux CI and is
//! skipped elsewhere.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ruvi_harnessd::supervisor::{CANCELLED, GlobalQuotas, Supervisor};
use serde_json::{Value, json};

mod service;

const MANIFEST: &str = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB: &str = "pub fn answer() -> u32 {\n    42\n}\n";
const LIB_NEW: &str = "pub fn answer() -> u32 {\n    43\n}\n";
/// A test that no one waits for to the end.
const ENDLESS: &str =
    "#[test]\nfn endless() {\n    std::thread::sleep(std::time::Duration::from_secs(3600));\n}\n";
/// How often to look, and how long at most.
const LOOK: Duration = Duration::from_millis(10);
const PATIENCE: Duration = Duration::from_secs(120);

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn write(dir: &Path, path: &str, text: &str) {
    let file = dir.join(path);
    fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
    fs::write(file, text).expect("write");
}

struct Fixture {
    repo: tempfile::TempDir,
    data: tempfile::TempDir,
    supervisor: Supervisor,
    /// What `review/proofs` needs.
    review: Value,
}

impl Fixture {
    /// The review of an agent that wrote `files`.
    fn new(files: &[(&str, &str)]) -> Self {
        let repo = tempfile::tempdir().expect("repo dir");
        let data = tempfile::tempdir().expect("data dir");
        git(repo.path(), &["init", "-q", "-b", "main"]);
        write(repo.path(), "Cargo.toml", MANIFEST);
        write(repo.path(), "src/lib.rs", LIB);
        git(repo.path(), &["add", "-A"]);
        git(repo.path(), &["commit", "-q", "--no-verify", "-m", "base"]);
        let supervisor = Supervisor::new(data.path(), GlobalQuotas::default())
            .with_own_program(PathBuf::from(env!("CARGO_BIN_EXE_ruvi-harnessd")));
        let mut fx = Self {
            repo,
            data,
            supervisor,
            review: Value::Null,
        };
        let new = json!({ "repoPath": fx.repo.path(), "agent": "test" });
        let worktree = fx.call("worktree/new", &new)["result"]["worktree"].clone();
        for (path, text) in files {
            write(Path::new(worktree["path"].as_str().unwrap()), path, text);
        }
        let mut review = json!({ "repoPath": fx.repo.path(), "id": worktree["id"] });
        let answer = fx.call("review/prepare", &review);
        let prepared = answer.get("result").unwrap_or_else(|| panic!("{answer}"));
        review["base"] = prepared["base"].clone();
        review["head"] = prepared["head"].clone();
        fx.review = review;
        fx
    }

    fn call(&self, method: &str, params: &Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        self.supervisor.handle_request(&request).expect("an answer")
    }

    fn proofs(&self, run: &str) -> Value {
        let mut params = self.review.clone();
        params["run"] = json!(run);
        self.call("review/proofs", &params)
    }

    /// Stops `run`, unless it tests the files as they are now.
    fn stop_unless(&self, run: &str) -> bool {
        let answer = self.call(
            "review/proofs_stop",
            &json!({ "run": run, "unless": self.review }),
        );
        let stopped = answer["result"]["stopped"].as_bool();
        stopped.unwrap_or_else(|| panic!("{answer}"))
    }

    fn builds(&self) -> bool {
        has_build(self.data.path())
    }

    /// The answer of `run`, and whether it built anything.
    fn watched(&self, run: &str) -> (Value, bool) {
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let built = scope.spawn(|| {
                let mut built = false;
                while !done.load(Ordering::Acquire) {
                    built |= self.builds();
                    std::thread::sleep(LOOK);
                }
                built
            });
            let answer = self.proofs(run);
            done.store(true, Ordering::Release);
            (answer, built.join().unwrap())
        })
    }
}

/// Whether a build directory of a review (`target-*`) is under `dir`.
fn has_build(dir: &Path) -> bool {
    // A run may delete what this looks at.
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.into_iter().any(|entry| {
        entry.file_name().to_string_lossy().starts_with("target-")
            || (entry.file_type().is_ok_and(|kind| kind.is_dir()) && has_build(&entry.path()))
    })
}

fn gates(answer: &Value) -> &Value {
    let nodes = answer["result"]["nodes"].as_array();
    let mut nodes = nodes.unwrap_or_else(|| panic!("{answer}")).iter();
    nodes.find(|node| node["id"] == "gates").expect("the gates")
}

/// The run goes on while the files are the same, and ends as soon as they
/// changed. Without the stop this takes the 20 minutes of a command's limit.
#[test]
fn a_run_stops_once_the_files_changed() {
    if !service::is_there("review_proofs_stopped") {
        return;
    }
    let fx = Fixture::new(&[("tests/endless.rs", ENDLESS)]);
    std::thread::scope(|scope| {
        let run = scope.spawn(|| fx.proofs("changed-1"));
        let start = Instant::now();
        while !fx.builds() {
            assert!(start.elapsed() < PATIENCE, "it never started");
            std::thread::sleep(LOOK);
        }
        let same = fx.stop_unless("changed-1");
        write(fx.repo.path(), "src/lib.rs", LIB_NEW);
        let changed = fx.stop_unless("changed-1");
        if !changed {
            // So that a failure doesn't wait for the test's end.
            fx.call("review/proofs_stop", &json!({ "run": "changed-1" }));
        }
        let start = Instant::now();
        let answer = run.join().unwrap();
        assert_eq!((same, changed), (false, true));
        assert!(start.elapsed() < PATIENCE);
        assert_eq!(answer["error"]["code"], CANCELLED, "{answer}");
    });
    assert!(!fx.builds(), "its build is deleted");
}

/// The review is over before its run is there: nothing is built.
#[test]
fn a_run_stopped_before_it_starts_builds_nothing() {
    if !service::is_there("review_proofs_stopped") {
        return;
    }
    let fx = Fixture::new(&[("src/lib.rs", LIB_NEW)]);
    fx.call("review/proofs_stop", &json!({ "run": "before-1" }));
    let (answer, built) = fx.watched("before-1");
    assert_eq!(answer["error"]["code"], CANCELLED, "{answer}");
    assert!(!built);

    // "Test the tests" stops the same way.
    fx.call("review/proofs_stop", &json!({ "run": "before-2" }));
    let mut params = fx.review.clone();
    params["run"] = json!("before-2");
    let answer = fx.call("review/mutants", &params);
    assert_eq!(answer["error"]["code"], CANCELLED, "{answer}");
}

/// The same review on the same files is not built again. Any other file is
/// enough to test it whole, and so is a result that did not pass.
#[test]
fn the_same_files_are_tested_once() {
    if !service::is_there("review_proofs_stopped") {
        return;
    }
    let fx = Fixture::new(&[("src/lib.rs", LIB_NEW)]);
    let (first, built) = fx.watched("same-1");
    assert!(built);
    assert_eq!(gates(&first)["kind"], "tip", "{first}");
    let (again, built) = fx.watched("same-2");
    assert_eq!(again["result"], first["result"]);
    assert!(!built, "built again");

    write(fx.repo.path(), "src/bad.rs", "fn  bad( ){}\n");
    write(
        fx.repo.path(),
        "tests/red.rs",
        "#[test]\nfn red() {\n    panic!();\n}\n",
    );
    for run in ["same-3", "same-4"] {
        let (red, built) = fx.watched(run);
        assert!(built, "{run}");
        assert_eq!(gates(&red)["kind"], "risk", "{red}");
    }
    fs::remove_file(fx.repo.path().join("src/bad.rs")).unwrap();
    fs::remove_file(fx.repo.path().join("tests/red.rs")).unwrap();
    let (back, built) = fx.watched("same-5");
    assert_eq!(back["result"], first["result"]);
    assert!(!built, "it was tested on these files");
}
