use std::cell::RefCell;

use super::*;

const PATH: &str = "src/lib.rs";
const OK: &str = "test ruvi_finding::it_holds ... ok\n";
const FAILED: &str = "test ruvi_finding::it_holds ... FAILED\n\n\
    ---- ruvi_finding::it_holds stdout ----\n\n\
    thread 'ruvi_finding::it_holds' (7) panicked at src/lib.rs:11:5:\n\
    assertion `left == right` failed\n  left: 2\n right: 1\n";

/// Answers the runs on each side, in order: an exit code and the output.
struct FakeTree {
    old: Vec<(Option<i32>, &'static str)>,
    new: Vec<(Option<i32>, &'static str)>,
    side: RefCell<Side>,
    prepared: RefCell<Vec<Side>>,
    ran: RefCell<Vec<Side>>,
    text: RefCell<String>,
}

impl ProvingTree for FakeTree {
    fn prepare(&self, side: Side, path: &str, text: &str) -> Result<(), String> {
        assert_eq!(path, PATH);
        *self.side.borrow_mut() = side;
        self.prepared.borrow_mut().push(side);
        text.clone_into(&mut self.text.borrow_mut());
        Ok(())
    }

    fn cargo(&self, args: &[String]) -> Result<ConsoleRun, String> {
        assert_eq!(args.last().unwrap(), "ruvi_finding::it_holds");
        let side = *self.side.borrow();
        let before = self.ran.borrow().iter().filter(|ran| **ran == side).count();
        self.ran.borrow_mut().push(side);
        let runs = match side {
            Side::Old => &self.old,
            Side::New => &self.new,
        };
        let (exit_code, stdout) = runs.get(before).ok_or("no sandbox")?;
        Ok(ConsoleRun {
            exit_code: *exit_code,
            stdout: (*stdout).to_owned(),
            timed_out: exit_code.is_none(),
            ..ConsoleRun::default()
        })
    }
}

fn tree(old: &[(Option<i32>, &'static str)], new: &[(Option<i32>, &'static str)]) -> FakeTree {
    FakeTree {
        old: old.to_vec(),
        new: new.to_vec(),
        side: RefCell::new(Side::New),
        prepared: RefCell::default(),
        ran: RefCell::default(),
        text: RefCell::default(),
    }
}

fn claim() -> Claim {
    Claim {
        path: PATH.to_owned(),
        test: "let words = words(\"a\\tb\");\nassert_eq!(words, 1);\n".to_owned(),
        old: Some("fn words() {}".to_owned()),
        new: Some("fn words() {}".to_owned()),
    }
}

fn crates() -> BTreeMap<String, CrateInfo> {
    let info = CrateInfo {
        package: Some("probe".to_owned()),
        has_lib: true,
        has_bins: false,
    };
    [(String::new(), info)].into()
}

fn outcome(tree: &FakeTree) -> Outcome {
    prove(&[claim()], &crates(), tree, &CanaryRegistry::new()).0[0].outcome
}

const PASS: (Option<i32>, &str) = (Some(0), OK);
const FAIL: (Option<i32>, &str) = (Some(101), FAILED);
const NO_BUILD: (Option<i32>, &str) = (Some(101), "");
const STOPPED: (Option<i32>, &str) = (None, "");

#[test]
fn a_test_that_passed_before_and_fails_now_says_where() {
    let tree = tree(&[PASS, PASS], &[FAIL, FAIL]);
    let (verdicts, errors) = prove(&[claim()], &crates(), &tree, &CanaryRegistry::new());

    let text = tree.text.borrow().clone();
    let line = text.lines().nth(10).unwrap();
    assert_eq!(line, "assert_eq!(words, 1);", "{text}");
    assert_eq!(
        verdicts,
        [Verdict {
            outcome: Outcome::FailsNow,
            failed: Some("assert_eq!(words, 1); (left: 2, right: 1)".to_owned()),
        }]
    );
    assert_eq!(errors, [] as [String; 0]);
}

#[test]
fn only_two_equal_runs_on_each_side_say_something() {
    for (old, new, expected) in [
        (&[NO_BUILD][..], &[FAIL, FAIL][..], Outcome::FailsOnNew),
        (&[FAIL, FAIL], &[FAIL, FAIL], Outcome::NotFromChange),
        (&[PASS, FAIL], &[FAIL, FAIL], Outcome::Unproven),
        (&[STOPPED], &[FAIL, FAIL], Outcome::Unproven),
        (&[], &[FAIL, PASS], Outcome::Unproven),
        (&[], &[PASS, PASS], Outcome::Passes),
        (&[], &[NO_BUILD], Outcome::Unproven),
        (&[], &[STOPPED], Outcome::Unproven),
    ] {
        let tree = tree(old, new);
        assert_eq!(outcome(&tree), expected, "{old:?} {new:?}");
        let runs = old.len() + new.len();
        assert_eq!(tree.ran.borrow().len(), runs, "no build is wasted");
    }
}

#[test]
fn a_new_file_has_no_old_code_to_run() {
    let tree = tree(&[], &[FAIL, FAIL]);
    let claim = Claim {
        old: None,
        ..claim()
    };
    let verdict = &prove(&[claim], &crates(), &tree, &CanaryRegistry::new()).0[0];
    assert_eq!(verdict.outcome, Outcome::FailsOnNew);
}

#[test]
fn a_deleted_file_has_no_code_to_test() {
    let tree = tree(&[], &[]);
    let claim = Claim {
        new: None,
        ..claim()
    };
    let (verdicts, errors) = prove(&[claim], &crates(), &tree, &CanaryRegistry::new());
    assert_eq!(verdicts[0].outcome, Outcome::Unproven);
    assert_eq!(errors, [] as [String; 0]);
}

#[test]
fn a_run_that_cannot_start_proves_nothing_and_says_why() {
    let empty = CanaryRegistry::new();
    let (verdicts, errors) = prove(&[claim()], &crates(), &tree(&[], &[]), &empty);
    assert_eq!(verdicts[0].outcome, Outcome::Unproven);
    assert_eq!(errors, ["no sandbox"]);
    // Nor does a file in no crate, and then nothing runs.
    let (verdicts, errors) = prove(&[claim()], &BTreeMap::new(), &tree(&[], &[]), &empty);
    assert_eq!(verdicts[0].outcome, Outcome::Unproven);
    assert_eq!(errors, [] as [String; 0]);
}

#[test]
fn a_panic_outside_of_the_test_names_no_line() {
    let empty = CanaryRegistry::new();
    let elsewhere = "thread 'x' panicked at src/lib.rs:1:5:\nboom\n";
    assert_eq!(failed_line(elsewhere, &claim(), &empty), None);
    let other = "thread 'x' panicked at src/other.rs:11:5:\nboom\n";
    assert_eq!(failed_line(other, &claim(), &empty), None);
}

#[test]
fn failed_line_redacts_registered_project_secret() {
    let mut secrets = CanaryRegistry::new();
    secrets.register_secret("top-secret-value-123");
    let leaked =
        "thread 'x' panicked at src/lib.rs:11:5:\nleft: \"top-secret-value-123\"\nright: \"ok\"\n";
    assert_eq!(failed_line(leaked, &claim(), &secrets), None);
}

#[test]
fn batches_all_new_checks_before_old_with_at_most_one_transition() {
    let claims = [claim(), claim(), claim()];
    let tree = tree(
        &[PASS, PASS, PASS, PASS, PASS, PASS],
        &[FAIL, FAIL, FAIL, FAIL, FAIL, FAIL],
    );
    let (verdicts, errors) = prove(&claims, &crates(), &tree, &CanaryRegistry::new());

    assert_eq!(errors, [] as [String; 0]);
    assert_eq!(verdicts.len(), 3);
    assert!(verdicts.iter().all(|v| v.outcome == Outcome::FailsNow));

    let prepared = tree.prepared.borrow();
    assert_eq!(
        *prepared,
        vec![
            Side::New,
            Side::New,
            Side::New,
            Side::Old,
            Side::Old,
            Side::Old,
        ]
    );
    let transitions = prepared
        .windows(2)
        .filter(|pair| pair[0] != pair[1])
        .count();
    assert_eq!(transitions, 1);

    // When no claim fails on Side::New, Side::Old is never prepared.
    let passing = tree_passing_three();
    let (verdicts, errors) = prove(&claims, &crates(), &passing, &CanaryRegistry::new());
    assert_eq!(errors, [] as [String; 0]);
    assert!(verdicts.iter().all(|v| v.outcome == Outcome::Passes));
    assert_eq!(
        *passing.prepared.borrow(),
        vec![Side::New, Side::New, Side::New]
    );
}

fn tree_passing_three() -> FakeTree {
    tree(&[], &[PASS, PASS, PASS, PASS, PASS, PASS])
}

#[test]
fn mixed_outcomes_preserve_original_claim_order() {
    let claim_with = |body: &str| Claim {
        test: format!("let x = 0;\n{body}\n"),
        ..claim()
    };
    let claims = [
        claim_with("assert_eq!(x, 0);"),
        claim_with("assert_eq!(x, 1);"),
        claim_with("assert_eq!(x, 2);"),
        claim_with("assert_eq!(x, 3);"),
        claim_with("assert_eq!(x, 4);"),
    ];
    // Phase 1 (New): 0=Passes, 1=Failed, 2=Failed, 3=Failed, 4=BuildFailed(Unproven)
    // Phase 2 (Old): 1=Passed(FailsNow), 2=BuildFailed(FailsOnNew), 3=Failed(NotFromChange)
    let tree = tree(
        &[PASS, PASS, NO_BUILD, FAIL, FAIL],
        &[PASS, PASS, FAIL, FAIL, FAIL, FAIL, FAIL, FAIL, NO_BUILD],
    );
    let (verdicts, errors) = prove(&claims, &crates(), &tree, &CanaryRegistry::new());

    assert_eq!(errors, [] as [String; 0]);
    assert_eq!(
        verdicts,
        vec![
            Verdict {
                outcome: Outcome::Passes,
                failed: None,
            },
            Verdict {
                outcome: Outcome::FailsNow,
                failed: Some("assert_eq!(x, 1); (left: 2, right: 1)".to_owned()),
            },
            Verdict {
                outcome: Outcome::FailsOnNew,
                failed: Some("assert_eq!(x, 2); (left: 2, right: 1)".to_owned()),
            },
            Verdict {
                outcome: Outcome::NotFromChange,
                failed: Some("assert_eq!(x, 3); (left: 2, right: 1)".to_owned()),
            },
            Verdict {
                outcome: Outcome::Unproven,
                failed: None,
            },
        ]
    );

    let prepared = tree.prepared.borrow();
    assert_eq!(
        *prepared,
        vec![
            Side::New,
            Side::New,
            Side::New,
            Side::New,
            Side::New,
            Side::Old,
            Side::Old,
            Side::Old,
        ]
    );
}
