//! Tests for hash-based `UNCHANGED` skips.

use super::ledger::*;
use super::read::read_slice;

const PATH: &str = "src/lib.rs";

#[test]
fn second_identical_read_is_unchanged() {
    // Verifies the core saving: the same bytes at the same place are sent
    // once, then answered with one line.
    let mut ledger = ReadLedger::new();
    let excerpt = read_slice(PATH, "a\nb\n", 1, 2).unwrap();
    assert_eq!(
        ledger.deliver(&excerpt, false),
        Delivery::Text(excerpt.render())
    );
    assert_eq!(
        ledger.deliver(&excerpt, false),
        Delivery::Unchanged(excerpt.render_unchanged())
    );
}

#[test]
fn changed_text_is_sent_again() {
    // Verifies a skip needs the same hash, not just the same place.
    let mut ledger = ReadLedger::new();
    ledger.deliver(&read_slice(PATH, "a\nb\n", 1, 2).unwrap(), false);
    let edited = read_slice(PATH, "a\nc\n", 1, 2).unwrap();
    assert!(matches!(ledger.deliver(&edited, false), Delivery::Text(_)));
}

#[test]
fn force_and_clear_always_send_the_text() {
    // Verifies the agent and the daemon can each undo a skip, so lost
    // context never leaves the agent without the text.
    let mut ledger = ReadLedger::new();
    let excerpt = read_slice(PATH, "a\n", 1, 1).unwrap();
    ledger.deliver(&excerpt, false);
    assert!(matches!(ledger.deliver(&excerpt, true), Delivery::Text(_)));
    ledger.clear();
    assert!(ledger.is_empty());
    assert!(matches!(ledger.deliver(&excerpt, false), Delivery::Text(_)));
    ledger.forget_path(PATH);
    assert!(matches!(ledger.deliver(&excerpt, false), Delivery::Text(_)));
}

#[test]
fn other_places_and_files_are_independent() {
    // Verifies the ledger keys on path and span, so a read elsewhere is
    // never answered from another place's hash.
    let mut ledger = ReadLedger::new();
    ledger.deliver(&read_slice(PATH, "a\na\n", 1, 1).unwrap(), false);
    let other_line = read_slice(PATH, "a\na\n", 2, 2).unwrap();
    let other_file = read_slice("src/main.rs", "a\na\n", 1, 1).unwrap();
    assert!(matches!(
        ledger.deliver(&other_line, false),
        Delivery::Text(_)
    ));
    assert!(matches!(
        ledger.deliver(&other_file, false),
        Delivery::Text(_)
    ));
}

#[test]
fn ledger_stays_bounded_and_forgets_the_oldest() {
    // Verifies memory per session is capped, and that eviction only costs a
    // full re-send of the oldest place.
    let mut ledger = ReadLedger::new();
    let text = "x\n".repeat(MAX_LEDGER_ENTRIES + 1);
    let first = read_slice(PATH, &text, 1, 1).unwrap();
    ledger.deliver(&first, false);
    for line in 2..=u32::try_from(MAX_LEDGER_ENTRIES + 1).unwrap() {
        ledger.deliver(&read_slice(PATH, &text, line, line).unwrap(), false);
    }
    assert_eq!(ledger.len(), MAX_LEDGER_ENTRIES);
    assert!(matches!(ledger.deliver(&first, false), Delivery::Text(_)));
}
