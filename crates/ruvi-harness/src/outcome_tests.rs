//! Tests of how a review's end reaches its chat and its agent.

use std::path::PathBuf;

use serde_json::json;
use tokio::sync::mpsc;

use super::*;

fn target() -> Target {
    Target {
        id: "a-1".to_owned(),
        project_root: PathBuf::from("/project"),
        socket: PathBuf::from("/nowhere.sock"),
    }
}

/// A finished review writes one line per file with the user's reasons into
/// the chat that opened it, and the reasons go once, ahead of the user's
/// next message, so the agent learns what was rejected and why.
#[test]
fn resolved_review_reports_to_its_chat_and_hands_reasons_to_the_agent() {
    let outcomes = Outcomes::default();
    let (tx, mut rx) = mpsc::unbounded_channel();
    outcomes.wait_for(5, &target(), tx);
    outcomes.resolved(json!({
        "review": 5,
        "decision": "partial",
        "applied": [{
            "path": "/project/src/lib.rs",
            "acceptedHunks": 1,
            "rejectedHunks": 1,
            "rejectionReasons": [{ "baseLine": 3, "baseLines": 1, "reason": "keep the old doc" }],
        }],
    }));
    let note = rx.try_recv().unwrap();
    assert!(note.contains("review 5 ended: partial"), "{note}");
    assert!(
        note.contains("src/lib.rs: 1 accepted, 1 rejected"),
        "{note}"
    );
    assert!(note.contains("line 3: keep the old doc"), "{note}");
    let feedback = outcomes.take_feedback(&target()).unwrap();
    assert!(
        feedback.contains("- src/lib.rs, line 3: keep the old doc"),
        "{feedback}"
    );
    assert_eq!(outcomes.take_feedback(&target()), None);
}

/// A cancelled review says so and sends the agent nothing; a review no
/// chat waits for, or a malformed notification, is ignored.
#[test]
fn cancelled_and_unknown_reviews_send_nothing_to_the_agent() {
    let outcomes = Outcomes::default();
    let (tx, mut rx) = mpsc::unbounded_channel();
    outcomes.wait_for(7, &target(), tx);
    outcomes.resolved(json!({ "review": 8, "decision": "rejected" }));
    outcomes.resolved(json!({ "review": "seven" }));
    assert!(rx.try_recv().is_err());
    outcomes.resolved(json!({ "review": 7, "decision": "rejected", "applied": [] }));
    let note = rx.try_recv().unwrap();
    assert!(note.contains("review 7 closed, nothing applied"), "{note}");
    assert_eq!(outcomes.take_feedback(&target()), None);
}
