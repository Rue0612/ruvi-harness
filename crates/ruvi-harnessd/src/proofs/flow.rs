//! Proofs and gates as review map nodes (design §6, Rue 2026-12-21: shown
//! in the review map, added to the walkthrough with `ui/flow/update`).

use collective::cartography::arch_diff::SymbolKey;
use collective::cartography::symbol::LineSpan;
use serde_json::{Value, json};

use super::{Gate, GateResult, Proof, Unprovable};
use crate::walkthrough::{symbol_node_id, symbol_title};

/// Filter tag every proof and gate node carries.
pub const PROOFS_TAG: &str = "proofs";
/// Id of the node that holds the gate badges.
pub const GATES_NODE_ID: &str = "gates";
/// Filter tag of nodes the reviewer should look at first.
const RISK_TAG: &str = "risk";
/// Group of the proven tests' nodes: one box in the review map, with a
/// submap of one node per test (Rue, 2026-12-23).
pub const TESTS_GROUP: &str = "Tests";
/// Group of the tests that only failed before because they did not build:
/// a weaker proof, counted on its own so it never passes for a full one
/// (Rue, 2026-12-23).
pub const BUILD_ONLY_GROUP: &str = "Tests (build only)";
/// What Ruvi counts in each tests group: its nodes that are not a risk.
pub const TESTS_COUNT_LABEL: &str = "Red→Green";
/// Title of the gates node.
const GATES_TITLE: &str = "Checks";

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

/// The test's walkthrough node with its proof merged in (Rue, 2026-12-23:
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
    json!({
        "id": symbol_node_id(test.key),
        "title": format!("{} · {badge}", symbol_title(&test.key.qualname, test.lines)),
        "body": body,
        "kind": kind,
        "target": target,
        "group": group_of(proof),
        "tags": tags,
    })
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
                GateResult::Unfinished => "hit its time limit",
            };
            format!("{}: {word}.", gate.name)
        })
        .collect();
    let mut tags = vec![PROOFS_TAG];
    if failed {
        tags.push(RISK_TAG);
    }
    json!({
        "id": GATES_NODE_ID,
        "title": GATES_TITLE,
        "body": body.join(" "),
        "kind": if failed { "risk" } else { "tip" },
        "target": { "kind": "none" },
        "tags": tags,
    })
}
