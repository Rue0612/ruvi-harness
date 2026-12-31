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
    ran: RefCell<Vec<Side>>,
    text: RefCell<String>,
}

impl ProvingTree for FakeTree {
    fn prepare(&self, side: Side, path: &str, text: &str) -> Result<(), String> {
        assert_eq!(path, PATH);
        *self.side.borrow_mut() = side;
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
    prove(&[claim()], &crates(), tree).0[0].outcome
}

const PASS: (Option<i32>, &str) = (Some(0), OK);
const FAIL: (Option<i32>, &str) = (Some(101), FAILED);
const NO_BUILD: (Option<i32>, &str) = (Some(101), "");
const STOPPED: (Option<i32>, &str) = (None, "");

#[test]
fn a_test_that_passed_before_and_fails_now_says_where() {
    let tree = tree(&[PASS, PASS], &[FAIL, FAIL]);
    let (verdicts, errors) = prove(&[claim()], &crates(), &tree);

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
    let verdict = &prove(&[claim], &crates(), &tree).0[0];
    assert_eq!(verdict.outcome, Outcome::FailsOnNew);
}

#[test]
fn a_deleted_file_has_no_code_to_test() {
    let tree = tree(&[], &[]);
    let claim = Claim {
        new: None,
        ..claim()
    };
    let (verdicts, errors) = prove(&[claim], &crates(), &tree);
    assert_eq!(verdicts[0].outcome, Outcome::Unproven);
    assert_eq!(errors, [] as [String; 0]);
}

#[test]
fn a_run_that_cannot_start_proves_nothing_and_says_why() {
    let (verdicts, errors) = prove(&[claim()], &crates(), &tree(&[], &[]));
    assert_eq!(verdicts[0].outcome, Outcome::Unproven);
    assert_eq!(errors, ["no sandbox"]);
    // Nor does a file in no crate, and then nothing runs.
    let (verdicts, errors) = prove(&[claim()], &BTreeMap::new(), &tree(&[], &[]));
    assert_eq!(verdicts[0].outcome, Outcome::Unproven);
    assert_eq!(errors, [] as [String; 0]);
}

#[test]
fn a_panic_outside_of_the_test_names_no_line() {
    let elsewhere = "thread 'x' panicked at src/lib.rs:1:5:\nboom\n";
    assert_eq!(failed_line(elsewhere, &claim()), None);
    let other = "thread 'x' panicked at src/other.rs:11:5:\nboom\n";
    assert_eq!(failed_line(other, &claim()), None);
}
