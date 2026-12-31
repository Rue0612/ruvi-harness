use collective::team::Failure;

use super::{Judged, failure, failure_together, stops_at_stub};
use crate::agent_zone_c::ConsoleRun;

const PATH: &str = "tests::counts";
const FILE: &str = "src/tests.rs";
const CODE: &str = "use super::count;\n\n#[test]\nfn counts() {\n    assert!(count().is_secret());\n    assert_eq!(count(), 3);\n}\n";

fn run(exit_code: i32, stdout: &str, stderr: &str) -> ConsoleRun {
    ConsoleRun {
        exit_code: Some(exit_code),
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
        timed_out: false,
        ..ConsoleRun::default()
    }
}

fn judge(run: &ConsoleRun) -> Option<Failure> {
    let test = Judged {
        path: PATH,
        file: FILE,
        code: CODE,
    };
    failure(run, &test)
}

/// A failed run whose test printed `output`.
fn failed(output: &str) -> Failure {
    let stdout = format!(
        "running 1 test\ntest {PATH} ... FAILED\n\nfailures:\n\n---- {PATH} stdout ----\n{output}\n\nfailures:\n    {PATH}\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n"
    );
    judge(&run(
        101,
        &stdout,
        "error: test failed, to rerun pass `--lib`",
    ))
    .unwrap()
}

#[test]
fn a_test_that_passed_has_no_failure() {
    let out = format!("running 1 test\ntest {PATH} ... ok\n");
    assert_eq!(judge(&run(0, &out, "")), None);
}

#[test]
fn a_pass_only_counts_when_cargo_ended_well() {
    let out = format!("running 1 test\ntest {PATH} ... ok\n");
    assert!(judge(&run(101, &out, "error: the other target broke")).is_some());
}

#[test]
fn a_panic_is_told_with_its_place_and_values() {
    let told = failed(
        "\nthread 'tests::counts' (4242) panicked at src/tests.rs:6:5:\nassertion `left == right` failed\n  left: 2\n right: 3\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
    );
    assert_eq!(told.at.as_deref(), Some("src/tests.rs:6:5"));
    assert_eq!(
        told.message,
        "assertion `left == right` failed\n  left: 2\n right: 3"
    );
}

#[test]
fn the_code_of_the_test_is_not_told() {
    let told = failed(
        "\nthread 'tests::counts' panicked at src/tests.rs:5:5:\nassertion failed: count().is_secret()",
    );
    assert_eq!(told.message, "an assertion of the test failed");
    let printed = failed(
        "\nthread 'tests::counts' panicked at src/lib.rs:5:5:\nI read assert_eq!(count(), 3); in the file",
    );
    assert!(!printed.message.contains("count()"), "{printed:?}");
}

#[test]
fn a_build_error_is_told_without_the_lines_it_quotes() {
    let stderr = "   Compiling probe v0.1.0\nerror[E0425]: cannot find function `count` in module `super`\n --> src/tests.rs:1:5\n  |\n1 | use super::count;\n  |     ^^^^^^^^^^^^ no `count` in the root\n\nwarning: unused\n --> src/lib.rs:1:1\n\nerror: could not compile `probe` (lib test) due to 1 previous error\n";
    let told = judge(&run(101, "", stderr)).unwrap();
    assert_eq!(told.at.as_deref(), Some("src/tests.rs:1:5"));
    assert_eq!(
        told.message,
        "the test does not build:\nerror[E0425]: cannot find function `count` in module `super`"
    );
}

#[test]
fn a_test_that_was_not_built_says_what_to_do() {
    let told = judge(&run(0, "running 0 tests\n", "")).unwrap();
    assert!(told.message.contains(FILE), "{told:?}");
}

#[test]
fn a_test_that_does_not_end_is_a_failure() {
    let run = ConsoleRun {
        timed_out: true,
        ..run(0, "running 1 test\n", "")
    };
    assert!(judge(&run).is_some());
}

#[test]
fn hidden_characters_and_long_messages_are_kept_short_and_seen() {
    let told = failed(&format!(
        "\nthread 'tests::counts' panicked at src/lib.rs:1:1:\na\u{200b}b{}",
        "x".repeat(10_000)
    ));
    assert!(told.message.starts_with("a\\u200bb"), "{told:?}");
    assert!(told.message.len() < 3_000);
}

/// How the test fails for each of the agents it is about.
fn together(run: &ConsoleRun) -> Failure {
    failure_together(
        run,
        PATH,
        ["src/lib.rs", "crates/a/src/tests.rs"].into_iter(),
    )
    .unwrap()
}

#[test]
fn what_both_sides_hear_has_no_word_of_the_output() {
    let stdout = |place: &str| {
        format!(
            "running 1 test\ntest {PATH} ... FAILED\n\nfailures:\n\n---- {PATH} stdout ----\n\nthread \
             'tests::counts' panicked at {place}:\nsecret words\n\nfailures:\n    {PATH}\n"
        )
    };
    let told = together(&run(101, &stdout("src/tests.rs:6:5"), ""));
    assert_eq!(told.message, "it panics");
    assert_eq!(told.at.as_deref(), Some("crates/a/src/tests.rs"));
    let elsewhere = together(&run(101, &stdout("secret words:6:5"), ""));
    assert_eq!(elsewhere.at, None);
    let stdout_of_root = stdout("src/lib.rs:6:5");
    let failure = |known: [&'static str; 2]| {
        failure_together(&run(101, &stdout_of_root, ""), PATH, known.into_iter()).unwrap()
    };
    // A member of the workspace may have a file of the same name.
    let root = failure(["crates/a/src/lib.rs", "src/lib.rs"]);
    assert_eq!(root.at.as_deref(), Some("src/lib.rs"));
    let part = together(&run(101, &stdout("ests.rs:6:5"), ""));
    assert_eq!(part.at, None, "only a whole name counts");

    let stderr = "error[E0308]: secret words\n --> src/lib.rs:1:5\nerror[E0308]: more\n\
                  error[Esecret]: x\nerror: secret\nerror[E0061]: y\n";
    let told = together(&run(101, "", stderr));
    assert_eq!(told.message, "it does not build (E0308, E0061)");
    assert_eq!(told.at.as_deref(), Some("src/lib.rs"));
    let ok = run(0, &format!("test {PATH} ... ok\n"), "");
    assert_eq!(failure_together(&ok, PATH, [].into_iter()), None);
}

#[test]
fn only_the_stub_of_another_agent_leaves_a_test_open() {
    let at = |place: &str, message: &str| {
        let stdout = format!(
            "test {PATH} ... FAILED\n\nfailures:\n\n---- {PATH} stdout ----\n\nthread 'tests::counts' \
             panicked at {place}:\n{message}\nnote: run with\n\nfailures:\n    {PATH}\n"
        );
        stops_at_stub(&run(101, &stdout, ""), PATH, &["src/count.rs"])
    };
    assert!(at("src/count.rs:2:5", "not yet implemented"));
    assert!(!at("src/show.rs:2:5", "not yet implemented"));
    assert!(!at("src/count.rs:2:5", "left: 1"));
}
