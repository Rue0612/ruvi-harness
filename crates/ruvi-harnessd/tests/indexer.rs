//! The indexer runner against misbehaving helpers and the real one.
//!
//! `harness = false`: this binary also plays the misbehaving helpers (one
//! role per probe, chosen by [`ROLE_ENV`]), so libtest output must not reach
//! the probes' stdout. The real-helper and tree checks run the confined
//! `ruvi-harness-indexer` that `cargo test --workspace` builds.

mod indexer {
    pub mod probe;
    pub mod real;
}

use std::cell::Cell;
use std::process::Command;
use std::time::{Duration, Instant};

use collective::cartography::wire::SkipReason;
use ruvi_harnessd::cartography::{BlobIndex, IndexerError, SkipCause, index_blobs};

use indexer::probe::{self, ROLE_ENV, Role};

/// Deadline of one answer in these checks (the hang check waits for it).
const TEST_TIMEOUT: Duration = Duration::from_millis(500);
/// The hang check must end well before this.
const HANG_BOUND: Duration = Duration::from_secs(5);

fn main() {
    if let Ok(role) = std::env::var(ROLE_ENV) {
        probe::run(&role);
        return;
    }
    crash_skips_one_blob_and_retries_the_rest();
    hang_is_stopped_at_the_deadline();
    malformed_and_oversized_answers_are_skipped();
    invalid_symbols_are_refused();
    helper_skips_pass_through();
    incompatible_or_silent_helpers_fail_the_batch();
    indexer::real::run_all();
    println!("indexer: all checks passed");
}

/// A probe command for `role`, unconfined (the probes are this binary).
fn probe_command(role: Role) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command.env(ROLE_ENV, role.name());
    command
}

/// Runs `blobs` through probes playing `role`; answers the results and how
/// many processes were started.
fn run_probe(role: Role, blobs: &[&[u8]]) -> (Result<Vec<BlobIndex>, IndexerError>, usize) {
    let launches = Cell::new(0);
    let launch = || {
        launches.set(launches.get() + 1);
        probe_command(role)
    };
    let result = index_blobs(&launch, blobs, TEST_TIMEOUT);
    (result, launches.get())
}

/// A helper that dies on the second blob costs only that blob: the answer
/// before it is kept and the third blob goes to a fresh process.
fn crash_skips_one_blob_and_retries_the_rest() {
    let (result, launches) = run_probe(Role::CrashOnSecond, &[b"a", b"b", b"c"]);
    let answers = result.expect("batch");
    assert_eq!(
        answers,
        vec![
            probe::ok_answer(),
            BlobIndex::Skipped(SkipCause::Crashed),
            probe::ok_answer(),
        ]
    );
    assert_eq!(launches, 2);
}

/// A helper that stops answering is killed at the deadline; each blob is
/// skipped as timed out, one process each, and nothing blocks.
fn hang_is_stopped_at_the_deadline() {
    let started = Instant::now();
    let (result, launches) = run_probe(Role::Hang, &[b"a", b"b"]);
    assert_eq!(
        result.expect("batch"),
        vec![BlobIndex::Skipped(SkipCause::TimedOut); 2]
    );
    assert_eq!(launches, 2);
    assert!(
        started.elapsed() < HANG_BOUND,
        "took {:?}",
        started.elapsed()
    );
}

/// An answer that does not decode, or announces more than the cap, skips
/// its blob and ends that process.
fn malformed_and_oversized_answers_are_skipped() {
    for role in [Role::Garbage, Role::Oversized] {
        let (result, launches) = run_probe(role, &[b"a", b"b"]);
        assert_eq!(
            result.expect("batch"),
            vec![BlobIndex::Skipped(SkipCause::Malformed); 2],
            "{role:?}"
        );
        assert_eq!(launches, 2, "{role:?}");
    }
}

/// A symbol or reference list that breaks the record rules is refused
/// whole, and the same
/// process goes on with the next blob.
fn invalid_symbols_are_refused() {
    for role in [Role::InvalidSymbols, Role::InvalidRefs] {
        let (result, launches) = run_probe(role, &[b"a", b"b"]);
        assert_eq!(
            result.expect("batch"),
            vec![BlobIndex::Skipped(SkipCause::InvalidSymbols); 2],
            "{role:?}"
        );
        assert_eq!(launches, 1, "{role:?}");
    }
}

/// The helper's own skip reasons reach the caller unchanged.
fn helper_skips_pass_through() {
    let (result, launches) = run_probe(Role::SkipAll, &[b"a", b"b", b"c"]);
    assert_eq!(
        result.expect("batch"),
        vec![BlobIndex::Skipped(SkipCause::Helper(SkipReason::ParseError)); 3]
    );
    assert_eq!(launches, 1);
}

/// A helper of another version, or one that dies before its hello, fails the
/// whole batch: that is about the helper, not about any blob.
fn incompatible_or_silent_helpers_fail_the_batch() {
    let (result, launches) = run_probe(Role::WrongHello, &[b"a"]);
    assert!(
        matches!(result, Err(IndexerError::Incompatible)),
        "{result:?}"
    );
    assert_eq!(launches, 1);
    let (result, launches) = run_probe(Role::Silent, &[b"a"]);
    assert!(
        matches!(result, Err(IndexerError::NoHello(_))),
        "{result:?}"
    );
    assert_eq!(launches, 1);
    let (result, launches) = run_probe(Role::Silent, &[]);
    assert_eq!(result.expect("empty batch"), Vec::new());
    assert_eq!(launches, 0);
}
