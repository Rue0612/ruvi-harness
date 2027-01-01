//! Proofs and gates as review map nodes (design §6, decided 2026-12-21: shown
//! in the review map, added to the walkthrough with `ui/flow/update`).

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::symbol::LineSpan;
use serde_json::{Value, json};

use super::{Gate, GateResult, Proof, Unprovable};
use crate::walkthrough::{
    MAX_NODE_BODY_CHARS, MAX_NODE_TITLE_CHARS, Status, card, clip, symbol_node_id, symbol_title,
};

/// Filter tag every proof and gate node carries.
pub const PROOFS_TAG: &str = "proofs";
/// Id of the node that holds the gate badges.
pub const GATES_NODE_ID: &str = "gates";
/// Filter tag of nodes the reviewer should look at first.
const RISK_TAG: &str = "risk";
/// Group of the proven tests' nodes: one box in the review map, with a
/// submap of one node per test (2026-12-23).
pub const TESTS_GROUP: &str = "Tests";
/// Group of the tests that only failed before because they did not build:
/// a weaker proof, counted on its own so it never passes for a full one
/// (2026-12-23).
pub const BUILD_ONLY_GROUP: &str = "Tests (build only)";
/// What Ruvi counts in each tests group: its nodes that are not a risk.
pub const TESTS_COUNT_LABEL: &str = "Red→Green";
/// Title of the gates node.
const GATES_TITLE: &str = "Checks";
/// What the gates node says of a gate that fails with and without the change.
const ALREADY_FAILING: &str = "failed, and it also fails without this change";
/// What a gate says when a crate is not on this computer.
const MISSING_CRATE: &str =
    "did not run, because a crate is not downloaded (`cargo fetch` in the project downloads them)";
/// Title of the node in its place when nothing was tested.
const UNTESTED_TITLE: &str = "Not tested";
/// Start of that node's body.
const UNTESTED_BODY: &str = "This change could not be joined with your files, so no test ran.";

/// Badge and body sentence of a proof.
const fn wording(proof: Proof) -> (&'static str, &'static str) {
    match proof {
        Proof::RedGreen => (
            "Red→Green",
            "Fails on the code before this change and passes after it.",
        ),
        Proof::RedGreenCompile => (
            "Red→Green (build)",
            "Did not build against the code before this change, so it only \
             proves the test needs the new code. Passes after it.",
        ),
        Proof::NoProof => (
            "No proof",
            "Passes before and after this change, so it does not catch the change.",
        ),
        Proof::Failing => ("Failing", "Does not pass on the code after this change."),
        Proof::NotProvable(Unprovable::InSourceFile) => (
            "Not provable",
            "Lives in a file that also holds changed code, so it cannot run \
             against the old code alone.",
        ),
        Proof::NotProvable(Unprovable::NoCrate) => (
            "Not provable",
            "Its file is not under a crate's src or tests directory.",
        ),
        Proof::NotProvable(Unprovable::NotInOldCode) => (
            "Not provable",
            "The old code does not build its module, so there is nothing to fail.",
        ),
        Proof::NotProvable(Unprovable::MissingCrate) => (
            "Not provable",
            "It did not run, because a crate is not downloaded (`cargo fetch` in \
             the project downloads them).",
        ),
        Proof::Unfinished => (
            "Unfinished",
            "A run hit its time limit before the test reported.",
        ),
    }
}

/// The test a proof is about, as its walkthrough node shows it.
#[derive(Clone, Copy, Debug)]
pub struct TestNode<'a> {
    /// The test's symbol.
    pub key: &'a SymbolKey,
    /// Its lines in the head, when known.
    pub lines: Option<LineSpan>,
    /// Its walkthrough status filter tag (`added`, `changed`), when known.
    pub status: Option<&'static str>,
    /// Whether its file is in the review, so the node can point at it.
    pub in_review: bool,
}

/// The test's walkthrough node with its proof merged in (2026-12-23:
/// one node per test): same id, so it replaces the code node; the title
/// carries the badge and the node takes the proof's kind.
#[must_use]
pub fn proof_node(test: &TestNode<'_>, proof: Proof) -> Value {
    let (badge, body) = wording(proof);
    let kind = match proof {
        Proof::RedGreen | Proof::RedGreenCompile => "tip",
        _ if proof.is_risk() => "risk",
        _ => "explain",
    };
    let mut tags: Vec<&str> = test.status.into_iter().collect();
    tags.push(PROOFS_TAG);
    if proof.is_risk() {
        tags.push(RISK_TAG);
    }
    let target = if test.in_review {
        json!({ "kind": "review", "file": test.key.path })
    } else {
        json!({ "kind": "none" })
    };
    // A long name is cut, never the badge.
    let badge = format!(" · {badge}");
    let room = MAX_NODE_TITLE_CHARS - badge.chars().count();
    let name = clip(&symbol_title(&test.key.qualname, test.lines), room);
    json!({
        "id": symbol_node_id(test.key),
        "title": name + &badge,
        "body": body,
        "kind": kind,
        "card": test_card(test.status),
        "target": target,
        "group": group_of(proof),
        "tags": tags,
    })
}

/// What happened to a test in this change; the title says what it proves.
fn test_card(status: Option<&str>) -> Value {
    let is = |other: Status| status == Some(other.tag());
    if is(Status::Added) {
        card("+ new test", Status::Added.style())
    } else if is(Status::Changed) {
        card("~ changed test", Status::Changed.style())
    } else {
        card("test", "muted")
    }
}

/// The map group a test's node goes in.
#[must_use]
pub const fn group_of(proof: Proof) -> &'static str {
    match proof {
        Proof::RedGreenCompile => BUILD_ONLY_GROUP,
        _ => TESTS_GROUP,
    }
}

/// The `ui/flow` `groups` entries that have Ruvi count each tests group
/// that holds a node, in a fixed order.
#[must_use]
pub fn test_groups(proofs: impl IntoIterator<Item = Proof>) -> Vec<Value> {
    let used: Vec<&str> = proofs.into_iter().map(group_of).collect();
    [TESTS_GROUP, BUILD_ONLY_GROUP]
        .into_iter()
        .filter(|group| used.contains(group))
        .map(|group| json!({ "label": group, "countLabel": TESTS_COUNT_LABEL }))
        .collect()
}

/// A proof as structured data (test, lines, result, badge), for anything
/// that summarizes the review, such as a pull request text.
#[must_use]
pub fn proof_record(test: &TestNode<'_>, proof: Proof) -> Value {
    let (badge, _) = wording(proof);
    json!({
        "path": test.key.path,
        "qualname": test.key.qualname,
        "lines": test.lines.map(|l| json!({ "start": l.start, "end": l.end })),
        "result": proof.result_id(),
        "badge": badge,
    })
}

/// The node that says nothing was tested, because `held` could not be joined
/// with the user's files. It takes the place of the gates.
#[must_use]
pub fn untested_node(held: &[(String, String)]) -> Value {
    let files: Vec<String> = held
        .iter()
        .map(|(path, why)| format!("{path}: {why}."))
        .collect();
    json!({
        "id": GATES_NODE_ID,
        "title": UNTESTED_TITLE,
        "body": clip(&format!("{UNTESTED_BODY} {}", files.join(" ")), MAX_NODE_BODY_CHARS),
        "kind": "risk",
        "card": card("no test ran", "risk"),
        "target": { "kind": "none" },
        "tags": [PROOFS_TAG, RISK_TAG],
    })
}

/// That every gate of `results` passed, in a sentence.
fn all_passed(results: &[(Gate, GateResult)]) -> String {
    let names: Vec<_> = results.iter().map(|(gate, _)| gate.name).collect();
    match names.split_last() {
        Some((last, [])) => format!("The {last} passed."),
        Some((last, first)) => format!("The {} and {last} all passed.", first.join(", ")),
        None => String::new(),
    }
}

/// The node with one badge per gate, in [`super::GATES`] order.
#[must_use]
pub fn gate_node(results: &[(Gate, GateResult)]) -> Value {
    let failed = results.iter().any(|(_, r)| *r != GateResult::Passed);
    let body: Vec<String> = results
        .iter()
        .map(|(gate, result)| {
            let word = match result {
                GateResult::Passed => "passed",
                GateResult::Failed => "failed",
                GateResult::AlreadyFailing => ALREADY_FAILING,
                GateResult::MissingCrate => MISSING_CRATE,
                GateResult::Unfinished => "hit its time limit",
            };
            format!("{}: {word}.", gate.name)
        })
        .collect();
    let body = if failed {
        body.join(" ")
    } else {
        all_passed(results)
    };
    let mut tags = vec![PROOFS_TAG];
    if failed {
        tags.push(RISK_TAG);
    }
    json!({
        "id": GATES_NODE_ID,
        "title": GATES_TITLE,
        "body": body,
        "kind": if failed { "risk" } else { "tip" },
        "card": if failed {
            card("a check did not pass", "risk")
        } else {
            card("all passed", "ok")
        },
        "target": { "kind": "none" },
        "tags": tags,
    })
}
