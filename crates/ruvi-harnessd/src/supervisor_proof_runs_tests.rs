use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::thread::{self, JoinHandle};

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::symbol::SymbolKind;

use super::*;
use crate::connection::serve_connection;
use crate::proofs::GATES;
use crate::proofs::run::TestProof;
use crate::quotas::GlobalQuotas;

fn id(digit: char) -> ObjectId {
    ObjectId::parse(&digit.to_string().repeat(40)).unwrap()
}

fn trees(before: char, after: char) -> Trees {
    [id(before), id(after)]
}

/// A place that no other test takes.
fn dir(name: &str) -> PathBuf {
    Path::new("/proof-runs-tests").join(name)
}

#[test]
fn a_stop_ends_the_run_it_names_and_no_other() {
    let one = RunSlot::take_for(&dir("one"), Some("names-1")).unwrap();
    let two = RunSlot::take_for(&dir("two"), Some("names-2")).unwrap();

    assert!(stop("names-1"));

    assert_eq!(one.check().unwrap_err().0, CANCELLED);
    assert!(two.check().is_ok());
}

/// The map can close before the daemon has read the call that tests it.
#[test]
fn a_stop_that_comes_first_ends_the_run_when_it_comes() {
    assert!(!stop("early-1"));

    let slot = RunSlot::take_for(&dir("early"), Some("early-1")).unwrap();
    assert!(slot.check().is_err());
    drop(slot);
    let next = RunSlot::take_for(&dir("early"), Some("early-2")).unwrap();
    assert!(next.check().is_ok());
}

#[test]
fn a_run_on_the_same_files_goes_on() {
    let dir = dir("same");
    let slot = RunSlot::take_for(&dir, Some("same-1")).unwrap();
    slot.tests(trees('a', 'b'));

    assert!(!stop_unless(&dir, "same-1", Some(trees('a', 'b'))));
    assert!(!stop_unless(&dir, "same-0", Some(trees('a', 'c'))));
    assert!(slot.check().is_ok());
    assert!(stop_unless(&dir, "same-1", Some(trees('a', 'c'))));
    assert!(slot.check().is_err());
}

#[test]
fn a_run_ends_when_its_files_are_unknown_or_join_no_more() {
    let dir = dir("unknown");
    let slot = RunSlot::take_for(&dir, Some("unknown-1")).unwrap();
    assert!(stop_unless(&dir, "unknown-1", Some(trees('a', 'b'))));
    drop(slot);

    let slot = RunSlot::take_for(&dir, Some("unknown-2")).unwrap();
    slot.tests(trees('a', 'b'));
    assert!(stop_unless(&dir, "unknown-2", None));
}

fn key(review: Trees, trees: Trees) -> ProvenKey {
    ProvenKey {
        dir: dir("proven"),
        review,
        trees,
    }
}

fn report(proof: Proof, gate: GateResult) -> ProofReport {
    let key = SymbolKey {
        path: "src/a_tests.rs".into(),
        qualname: "adds".into(),
        kind: SymbolKind::Fn,
    };
    ProofReport {
        proofs: vec![TestProof { key, proof }],
        gates: vec![(GATES[0], gate)],
        errors: Vec::new(),
    }
}

#[test]
fn a_result_is_only_for_its_own_review_and_files() {
    let proven = Proven::default();
    let own = key(trees('a', 'b'), trees('c', 'd'));
    let passed = report(Proof::RedGreen, GateResult::Passed);

    proven.keep(own.clone(), &passed, &json!("passed"));

    assert_eq!(proven.get(&own), Some(json!("passed")));
    let mut agent = own.clone();
    agent.dir = dir("another agent");
    let review = key(trees('a', 'e'), trees('c', 'd'));
    let files = key(trees('a', 'b'), trees('e', 'd'));
    for other in [agent, review, files] {
        assert_eq!(proven.get(&other), None, "{other:?}");
    }
}

#[test]
fn only_a_whole_run_that_passed_is_kept() {
    let proven = Proven::default();
    let key = key(trees('a', 'b'), trees('c', 'd'));
    let mut broken = report(Proof::RedGreen, GateResult::Passed);
    broken.errors.push("cargo could not start".into());
    for bad in [
        report(Proof::Failing, GateResult::Passed),
        report(Proof::Unfinished, GateResult::Passed),
        report(
            Proof::NotProvable(Unprovable::MissingCrate),
            GateResult::Passed,
        ),
        report(Proof::RedGreen, GateResult::MissingCrate),
        report(Proof::RedGreen, GateResult::Failed),
        report(Proof::RedGreen, GateResult::AlreadyFailing),
        report(Proof::RedGreen, GateResult::Unfinished),
        broken,
    ] {
        proven.keep(key.clone(), &bad, &json!("bad"));
        assert_eq!(proven.get(&key), None, "{bad:?}");
    }
}

#[test]
fn old_results_make_place_for_new_ones() {
    let proven = Proven::default();
    let passed = report(Proof::RedGreen, GateResult::Passed);
    let of = |n: usize| {
        let mut key = key(trees('a', 'b'), trees('c', 'd'));
        key.dir = dir(&n.to_string());
        key
    };
    for n in 0..=MAX_PROVEN {
        proven.keep(of(n), &passed, &json!(n));
    }
    assert_eq!(proven.get(&of(0)), None);
    assert_eq!(proven.get(&of(MAX_PROVEN)), Some(json!(MAX_PROVEN)));
    assert_eq!(proven.lock().len(), MAX_PROVEN);
}

/// An open Ruvi: its connection, and the daemon's thread for it.
fn open_ruvi(sup: &Supervisor) -> (UnixStream, JoinHandle<()>) {
    let (mut ruvi, daemon) = UnixStream::pair().unwrap();
    let sup = sup.clone();
    let served = thread::spawn(move || serve_connection(&sup, daemon, None));
    writeln!(
        ruvi,
        r#"{{"jsonrpc":"2.0","id":1,"method":"daemon/attach"}}"#
    )
    .unwrap();
    let mut answer = String::new();
    BufReader::new(&ruvi).read_line(&mut answer).unwrap();
    assert!(answer.contains("version"), "{answer}");
    (ruvi, served)
}

fn close((ruvi, served): (UnixStream, JoinHandle<()>)) {
    drop(ruvi);
    served.join().unwrap();
}

/// Nobody is left who could see what it shows.
#[test]
fn every_run_of_the_project_stops_when_its_last_ruvi_closes() {
    let [here, elsewhere] = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let sup = Supervisor::new(here.path(), GlobalQuotas::default());
    let other = RunSlot::take_for(&elsewhere.path().join("a"), Some("left-other")).unwrap();
    let run = |name: &str| sup.take_run(&here.path().join(name), Some(name));
    let tests = run("left-1").unwrap();
    let mutants = run("left-2").unwrap();

    let [first, last] = [(); 2].map(|()| open_ruvi(&sup));
    close(first);
    assert!(tests.check().is_ok(), "one is still open");
    close(last);
    assert_eq!(tests.check().unwrap_err().0, CANCELLED);
    assert_eq!(mutants.check().unwrap_err().0, CANCELLED);
    assert!(other.check().is_ok(), "another project's run");

    // Asked for just before it closed.
    let late = run("left-3").unwrap();
    assert_eq!(late.check().unwrap_err().0, CANCELLED);

    let again = open_ruvi(&sup);
    assert!(run("left-4").unwrap().check().is_ok());
    close(again);
}

/// What asks without an open Ruvi, such as a test, waits for its own answer.
#[test]
fn a_run_goes_on_when_no_ruvi_was_open() {
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path(), GlobalQuotas::default());
    let slot = sup.take_run(&dir.path().join("none"), None).unwrap();
    assert!(slot.check().is_ok());
}
