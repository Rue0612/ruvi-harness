//! Proofs and gates as review map nodes (design §6, Rue 2026-12-21: shown
//! in the review map, added to the walkthrough with `ui/flow/update`).

use collective::cartography::arch_diff::SymbolKey;
use serde_json::{Value, json};

use super::{Gate, GateResult, Proof, Unprovable};
use crate::walkthrough::Cohort;

/// Filter tag every proof and gate node carries.
pub const PROOFS_TAG: &str = "proofs";
/// Id of the node that holds the gate badges.
pub const GATES_NODE_ID: &str = "gates";
/// Filter tag of nodes the reviewer should look at first.
const RISK_TAG: &str = "risk";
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

/// The map node of `test`'s proof; `review_file` is true when the test's
/// file is in the review, so the node can point at it.
#[must_use]
pub fn proof_node(test: &SymbolKey, proof: Proof, review_file: bool) -> Value {
    let (badge, body) = wording(proof);
    let kind = match proof {
        Proof::RedGreen | Proof::RedGreenCompile => "tip",
        _ if proof.is_risk() => "risk",
        _ => "explain",
    };
    let mut tags = vec![PROOFS_TAG];
    if proof.is_risk() {
        tags.push(RISK_TAG);
    }
    let target = if review_file {
        json!({ "kind": "review", "file": test.path })
    } else {
        json!({ "kind": "none" })
    };
    json!({
        "id": format!("proof:{}:{}", test.path, test.qualname),
        "title": format!("{} · {badge}", test.qualname),
        "body": body,
        "kind": kind,
        "target": target,
        "group": Cohort::TestsDocs.label(),
        "tags": tags,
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
